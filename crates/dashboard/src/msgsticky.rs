//! Message Builder phase 7: sticky messages ("Sticky" tab). A sticky is always the last message in
//! its channel: the bot waits until the channel has been quiet for 3 seconds and queues a repost
//! (`sticky_runs`, with a NOTIFY on `message_runs`); the bot's runner (`crates/bot/src/msgrun/`)
//! posts a new copy and then deletes its old one, by the id it stored. Owner, Extra Owners and
//! Trusted Admins make them here.
use crate::{
    access::Level,
    api::{self, Res},
    auth::Sess,
    lockdown::audit,
    msgrules::{self, MAX_RULES},
    ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;

/// Stickies per channel (plan 2.6) and per server.
const PER_CHANNEL: i64 = 3;
const PER_SERVER: i64 = 50;

pub fn routes() -> Router<AppState> {
    let r = "/api/guilds/{guild}/embeds/{id}/stickies";
    Router::new()
        .route(r, get(list).post(save))
        .route(&format!("{r}/{{sticky}}/delete"), post(delete))
}

async fn list(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    #[allow(clippy::type_complexity)]
    let rows: Vec<(i64, String, i16, bool, bool, Option<String>, bool, Option<i64>)> = sqlx::query_as(
        "select k.id, k.channel_id::text, k.position, k.bots, k.enabled, k.issue, k.posted_id is not null,
                extract(epoch from m.hook_gone_at)::bigint
         from sticky_msgs k left join message_sends m on m.id = k.send_id and m.posted_id is not null
         where k.embed_id = $1 and k.guild_id = $2 order by k.channel_id, k.position",
    )
    .bind(id)
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        // The copy that is up now lost its webhook in Discord (as the Sent log shows for other
        // copies). The next repost uses a new webhook, so this clears then.
        .map(|(sid, ch, pos, bots, on, issue, posted, gone)| json!({
            "id": sid, "channel": ch, "position": pos, "bots": bots, "enabled": on,
            "issue": issue, "posted": posted, "hook_gone": gone.map(|g| json!({"at": g})),
        }))
        .collect::<Vec<_>>())))
}

#[derive(Deserialize)]
pub(crate) struct Save {
    #[serde(default)]
    sticky: Option<i64>,
    channel: String,
    position: i16,
    #[serde(default)]
    bots: bool,
    enabled: bool,
    #[serde(default)]
    seen: Option<String>,
}

/// Queues a repost of a channel's stickies, as the bot does after 3 quiet seconds.
async fn queue(st: &AppState, guild: i64, channel: i64) -> Result<(), ApiError> {
    sqlx::query(
        "with q as (insert into sticky_runs (channel_id, guild_id, bots_only) values ($1, $2, false)
                    on conflict (channel_id) do update set bots_only = false returning 1)
         select pg_notify('message_runs', '') from q",
    )
    .bind(channel)
    .bind(guild)
    .execute(&st.db)
    .await?;
    Ok(())
}

/// Adds or changes a sticky (Owner, Extra Owners, Trusted Admins).
pub(crate) async fn save(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
    Json(b): Json<Save>,
) -> Res {
    let level = api::require(&st, &s, guild, Level::Admin, false).await?;
    let channel: i64 = b
        .channel
        .parse()
        .map_err(|_| ApiError::BadRequest("choose a channel".into()))?;
    if !(1..=PER_CHANNEL as i16).contains(&b.position) {
        return Err(ApiError::BadRequest(format!(
            "the order is 1 to {PER_CHANNEL}"
        )));
    }
    // A sticky that is off posts nothing: staff can switch it off when its channel is gone.
    if b.enabled {
        msgrules::check_channel(&st, guild, channel).await?;
    }
    let mut tx = st.db.begin().await?;
    sqlx::query("select pg_advisory_xact_lock(hashtext('sticky_msgs'), $1::int)")
        .bind((guild % i64::from(i32::MAX)) as i32)
        .execute(&mut *tx)
        .await?;
    let version =
        msgrules::lock_message(&mut tx, guild, id, b.enabled, b.seen.as_deref(), false).await?;
    let (others, same, taken, mine, server): (i64, bool, bool, i64, i64) = sqlx::query_as(
        "select count(*) filter (where channel_id = $3),
                coalesce(bool_or(channel_id = $3 and embed_id = $2), false),
                coalesce(bool_or(channel_id = $3 and position = $4), false),
                count(*) filter (where embed_id = $2),
                count(*)
         from sticky_msgs where guild_id = $1 and id <> coalesce($5, 0)",
    )
    .bind(guild)
    .bind(id)
    .bind(channel)
    .bind(b.position)
    .bind(b.sticky)
    .fetch_one(&mut *tx)
    .await?;
    if same {
        return Err(ApiError::BadRequest(
            "this message is already sticky in that channel".into(),
        ));
    }
    if others >= PER_CHANNEL {
        return Err(ApiError::BadRequest(format!(
            "a channel has at most {PER_CHANNEL} sticky messages"
        )));
    }
    if taken {
        return Err(ApiError::BadRequest(format!(
            "another sticky message in that channel has order {}: pick another number",
            b.position
        )));
    }
    if mine >= MAX_RULES {
        return Err(ApiError::BadRequest(format!(
            "a message is sticky in at most {MAX_RULES} channels"
        )));
    }
    if server >= PER_SERVER {
        return Err(ApiError::BadRequest(format!(
            "a server has at most {PER_SERVER} sticky messages: delete one first"
        )));
    }
    // The copy to take down: the old one when the sticky moves to another channel or is switched off.
    let old: Option<(i64, Option<i64>, Option<i64>)> = match b.sticky {
        Some(sid) => {
            let row: Option<(i64, Option<i64>, Option<i64>)> = sqlx::query_as(
                "select channel_id, posted_id, send_id from sticky_msgs
                 where id = $1 and embed_id = $2 and guild_id = $3 for update",
            )
            .bind(sid)
            .bind(id)
            .bind(guild)
            .fetch_optional(&mut *tx)
            .await?;
            let row = row.ok_or(ApiError::NotFound)?;
            let moved = row.0 != channel || !b.enabled;
            sqlx::query(
                "update sticky_msgs set channel_id = $2, position = $3, bots = $4, enabled = $5, issue = null,
                     bot_streak = 0, updated_by = $6, updated_at = now(),
                     posted_id = case when $7 then null else posted_id end,
                     send_id = case when $7 then null else send_id end
                 where id = $1",
            )
            .bind(sid)
            .bind(channel)
            .bind(b.position)
            .bind(b.bots)
            .bind(b.enabled)
            .bind(s.user_id)
            .bind(moved)
            .execute(&mut *tx)
            .await?;
            moved.then_some(row)
        }
        None => {
            sqlx::query(
                "insert into sticky_msgs (embed_id, guild_id, channel_id, position, bots, enabled, created_by, updated_by)
                 values ($1, $2, $3, $4, $5, $6, $7, $7)",
            )
            .bind(id)
            .bind(guild)
            .bind(channel)
            .bind(b.position)
            .bind(b.bots)
            .bind(b.enabled)
            .bind(s.user_id)
            .execute(&mut *tx)
            .await?;
            None
        }
    };
    let version = if b.enabled {
        msgrules::vouch(&mut tx, guild, id, level).await?
    } else {
        version
    };
    tx.commit().await?;
    if let Some((ch, Some(posted), send)) = old {
        if !brim_core::msgsend::remove_sticky_copy(&st, guild, ch, posted, send).await {
            if let Some(sid) = b.sticky {
                issue(
                    &st,
                    guild,
                    &[sid],
                    &format!("Brim could not delete its old copy in <#{ch}>: delete it by hand"),
                )
                .await?;
            }
        }
    }
    if b.enabled {
        // Posted at once, and every sticky of the channel moves down in its order.
        queue(&st, guild, channel).await?;
    }
    audit(
        &st,
        &s,
        guild,
        format!(
            "{} message #{id} as sticky in <#{channel}> (order {}, {}{})",
            if b.sticky.is_some() {
                "changed"
            } else {
                "made"
            },
            b.position,
            if b.bots {
                "also after other bots"
            } else {
                "after members"
            },
            if b.enabled { "" } else { ", off" }
        ),
    )
    .await?;
    Ok(Json(json!({"version": version})))
}

async fn delete(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id, sticky)): Path<(i64, i64, i64)>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    let gone: Option<(i64, Option<i64>, Option<i64>)> = sqlx::query_as(
        "delete from sticky_msgs where id = $1 and embed_id = $2 and guild_id = $3
         returning channel_id, posted_id, send_id",
    )
    .bind(sticky)
    .bind(id)
    .bind(guild)
    .fetch_optional(&st.db)
    .await?;
    let (channel, posted, send) = gone.ok_or(ApiError::NotFound)?;
    // The sticky row is gone: a copy that could not be deleted is named in the answer.
    let left = match posted {
        Some(p) => !brim_core::msgsend::remove_sticky_copy(&st, guild, channel, p, send).await,
        None => false,
    };
    audit(
        &st,
        &s,
        guild,
        format!("removed message #{id} as sticky in <#{channel}>"),
    )
    .await?;
    if left {
        return Err(ApiError::BadRequest(
            "the sticky is removed, but Brim could not delete its last copy: delete it by hand"
                .into(),
        ));
    }
    Ok(Json(json!({"ok": true})))
}

async fn issue(st: &AppState, guild: i64, ids: &[i64], text: &str) -> Result<(), ApiError> {
    sqlx::query(
        "update sticky_msgs set issue = $2 where id = any($1) and issue is distinct from $2 and guild_id = $3",
    )
    .bind(ids)
    .bind(text)
    .bind(guild)
    .execute(&st.db)
    .await?;
    Ok(())
}
