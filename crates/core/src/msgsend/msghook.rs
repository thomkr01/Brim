//! Brim's webhook in a channel ("Brim messages"), made on first use; each saved message gives
//! its own name and picture per send. The token stays in `message_webhooks`.
use super::{Fail, Rest, Verb};
use serde_json::{json, Value};

/// The name of Brim's webhook in a channel; feeds use the same one.
pub const HOOK_NAME: &str = "Brim messages";

/// Discord's error code for "Unknown Webhook".
const UNKNOWN_WEBHOOK: u64 = 10015;

/// Brim's webhook in `channel`, made on first use: (webhook id, token). `stale`: a webhook
/// Discord says is gone, so a new one is made in its place. A per-channel lock stops two first
/// sends at the same time from making two webhooks.
async fn hook<R: Rest>(
    st: &R,
    guild: i64,
    channel: i64,
    stale: Option<i64>,
) -> Result<(i64, String), Fail> {
    let mut tx = st.db().begin().await?;
    sqlx::query("select pg_advisory_xact_lock(hashtext('message_webhook'), $1::int)")
        .bind((channel % i64::from(i32::MAX)) as i32)
        .execute(&mut *tx)
        .await?;
    let row: Option<(i64, String)> = sqlx::query_as(
        "select webhook_id, token from message_webhooks where channel_id = $1 and guild_id = $2",
    )
    .bind(channel)
    .bind(guild)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(r) = row.filter(|r| Some(r.0) != stale) {
        return Ok(r);
    }
    let (status, v) = st
        .call(
            Verb::Post,
            &format!("/channels/{channel}/webhooks"),
            Some(json!({"name": HOOK_NAME})),
        )
        .await?;
    match status {
        200..=299 => {}
        403 => {
            return Err(Fail::Refused(
                "Brim needs Manage Webhooks in that channel to send as a webhook".into(),
            ))
        }
        s => {
            return Err(Fail::Refused(format!(
                "Discord refused the webhook ({s}): {}",
                v["message"].as_str().unwrap_or("")
            )));
        }
    }
    let (Some(id), Some(token)) = (
        v["id"].as_str().and_then(|i| i.parse::<i64>().ok()),
        v["token"].as_str(),
    ) else {
        return Err(anyhow::anyhow!("Discord made a webhook without an id or token").into());
    };
    sqlx::query(
        "insert into message_webhooks (channel_id, guild_id, webhook_id, token) values ($1, $2, $3, $4)
         on conflict (channel_id) do update set guild_id = $2, webhook_id = $3, token = $4, last_used = now()",
    )
    .bind(channel)
    .bind(guild)
    .bind(id)
    .bind(token)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((id, token.to_string()))
}

/// The token of a webhook this server's copies went through.
async fn token<R: Rest>(st: &R, guild: i64, webhook: i64) -> Result<Option<String>, Fail> {
    Ok(sqlx::query_scalar(
        "select token from message_webhooks where webhook_id = $1 and guild_id = $2",
    )
    .bind(webhook)
    .bind(guild)
    .fetch_optional(st.db())
    .await?)
}

/// Discord's answer with readable errors; `None` for 404 (the webhook or the message is gone).
fn answer((status, v): (u16, Value)) -> Result<Option<Value>, Fail> {
    match status {
        200..=299 => Ok(Some(v)),
        404 => Ok(None),
        400 => Err(Fail::Refused(format!("Discord refused the message: {v}"))),
        _ => Err(anyhow::anyhow!("discord {status}: {}", v["message"]).into()),
    }
}

/// Posts `body` in `channel` through Brim's webhook there, as `who`. Returns (message id,
/// webhook id, Discord's answer). A webhook someone deleted is made again once.
pub async fn post<R: Rest>(
    st: &R,
    guild: i64,
    channel: i64,
    who: &Value,
    mut body: Value,
) -> Result<(i64, i64, Value), Fail> {
    body["username"] = who["name"].clone();
    if let Some(a) = who["avatar"].as_str() {
        body["avatar_url"] = json!(a);
    }
    let mut stale = None;
    for _ in 0..2 {
        let (id, tok) = hook(st, guild, channel, stale).await?;
        stale = Some(id);
        // with_components: without it Discord drops the message's buttons.
        let r = st
            .call(
                Verb::Post,
                &format!("/webhooks/{id}/{tok}?wait=true&with_components=true"),
                Some(body.clone()),
            )
            .await?;
        if r.0 == 404 {
            if r.1["code"].as_u64() != Some(UNKNOWN_WEBHOOK) {
                break;
            }
            // Deleted in Discord (the bot notices it from the audit log too): make it again.
            mark_gone(st, guild, id).await?;
            continue;
        }
        if let Some(v) = answer(r)? {
            sqlx::query(
                "update message_webhooks set last_used = now() where webhook_id = $1 and guild_id = $2",
            )
            .bind(id)
            .bind(guild)
            .execute(st.db())
            .await?;
            let m = v["id"]
                .as_str()
                .and_then(|m| m.parse().ok())
                .ok_or_else(|| Fail::from(anyhow::anyhow!("Discord gave no message id")))?;
            return Ok((m, id, v));
        }
    }
    Err(Fail::Refused("that channel no longer exists".into()))
}

/// A webhook found gone (deleted in Discord): its copies still up are marked, so the Sent log and
/// Overview say they can no longer be edited, and its row goes so the next send makes a new one.
/// The bot marks them too, with who deleted it, when the audit log entry comes first.
pub async fn mark_gone<R: Rest>(st: &R, guild: i64, webhook: i64) -> Result<(), Fail> {
    let mut tx = st.db().begin().await?;
    sqlx::query(
        "update message_sends set hook_gone_at = now() where webhook_id = $1 and guild_id = $2
         and posted_id is not null and hook_gone_at is null",
    )
    .bind(webhook)
    .bind(guild)
    .execute(&mut *tx)
    .await?;
    sqlx::query("delete from message_webhooks where webhook_id = $1 and guild_id = $2")
        .bind(webhook)
        .bind(guild)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Edits a copy a webhook posted, with Discord's answer. `None`: the copy is gone. Only its webhook
/// can edit it, so a webhook that is gone (deleted in Discord) is an error and the copy stays in the
/// log.
pub async fn edit<R: Rest>(
    st: &R,
    guild: i64,
    webhook: i64,
    message: i64,
    body: Value,
) -> Result<Option<Value>, Fail> {
    let gone = || {
        Fail::Refused(
            "Brim's webhook for that copy was deleted in Discord, so the copy cannot be edited: send a new one and delete the old copy in Discord".into(),
        )
    };
    let Some(tok) = token(st, guild, webhook).await? else {
        mark_gone(st, guild, webhook).await?;
        return Err(gone());
    };
    let r = st
        .call(
            Verb::Patch,
            &format!("/webhooks/{webhook}/{tok}/messages/{message}?with_components=true"),
            Some(body),
        )
        .await?;
    if r.0 == 404 {
        return match r.1["code"].as_u64() {
            Some(UNKNOWN_WEBHOOK) => {
                mark_gone(st, guild, webhook).await?;
                Err(gone())
            }
            _ => Ok(None),
        };
    }
    answer(r)
}

/// Deletes a copy a webhook posted; a copy already gone counts as done. When the webhook itself
/// is gone, Brim deletes the copy as a bot instead (this needs Manage Messages there).
pub async fn delete<R: Rest>(
    st: &R,
    guild: i64,
    webhook: i64,
    channel: i64,
    message: i64,
) -> Result<(), Fail> {
    if let Some(tok) = token(st, guild, webhook).await? {
        let (status, v) = st
            .call(
                Verb::Delete,
                &format!("/webhooks/{webhook}/{tok}/messages/{message}"),
                None,
            )
            .await?;
        match status {
            200..=299 => return Ok(()),
            404 if v["code"].as_u64() != Some(UNKNOWN_WEBHOOK) => return Ok(()),
            404 => {}
            s => return Err(anyhow::anyhow!("discord {s} deleting a webhook copy").into()),
        }
    }
    let (status, _) = st
        .call(
            Verb::Delete,
            &format!("/channels/{channel}/messages/{message}"),
            None,
        )
        .await?;
    match status {
        200..=299 | 404 => Ok(()),
        s => Err(anyhow::anyhow!("discord {s} deleting a webhook copy as the bot").into()),
    }
}
