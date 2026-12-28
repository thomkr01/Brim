//! The dashboard appeal link that goes into the DM of a member about to be banned or timed out.
use anyhow::Result;
use brim_core::sections::AppealsCfg;
use brim_logging::embed::{HANDLED, RED};
use twilight_model::{
    application::interaction::{Interaction, InteractionData},
    channel::message::{
        component::{ActionRow, Component, TextInput, TextInputStyle},
        embed::EmbedField,
        AllowedMentions, MessageFlags,
    },
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
    id::{
        marker::{GuildMarker, UserMarker},
        Id,
    },
};

use crate::app::App;

pub fn link(base: &str, guild: Id<GuildMarker>) -> String {
    format!("{}/#/appeal/{guild}", base.trim_end_matches('/'))
}

/// Line appended to a ban or timeout DM, so the member gets one message and not two.
pub fn note(cfg: &AppealsCfg, message: &str, guild: Id<GuildMarker>) -> Option<String> {
    let base = std::env::var("DASHBOARD_URL")
        .ok()
        .filter(|u| cfg.enabled && !u.is_empty())?;
    let message = if message.is_empty() {
        brim_core::sections::APPEAL_NOTE
    } else {
        message
    };
    Some(format!("{message} {}", link(&base, guild)))
}

const MODAL: &str = "appealm:";

/// Whether the timeout of an appeal can still be on. Its end is the pending renewal's, else that
/// of the newest case (the appealed timeout's, or a later untimeout), else 28 days after the appeal
/// (Discord's longest timeout without a renewal).
async fn timeout_may_run(app: &App, gid: Id<GuildMarker>, id: i64, user: i64) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT coalesce(
            (SELECT to_timestamp((payload->>'until_secs')::bigint) FROM scheduled_jobs
             WHERE guild_id = a.guild_id AND kind = 'timeout_renew' AND payload->>'user' = $3
             ORDER BY run_at DESC LIMIT 1),
            (SELECT CASE WHEN c.kind = 'timeout'
                    AND c.created_at + make_interval(secs => c.duration_s) >= a.created_at
                    THEN c.created_at + make_interval(secs => c.duration_s)
                    WHEN c.kind = 'untimeout' AND c.created_at >= a.created_at
                    THEN c.created_at END
             FROM cases c
             WHERE c.guild_id = a.guild_id AND c.user_id = a.user_id
               AND c.kind IN ('timeout', 'untimeout')
             ORDER BY c.case_no DESC LIMIT 1),
            a.created_at + interval '28 days') > now()
         FROM appeals a WHERE a.id = $1 AND a.guild_id = $2",
    )
    .bind(id)
    .bind(gid.get() as i64)
    .bind(user.to_string())
    .fetch_one(&app.pool)
    .await?)
}

/// Applies a decision from the buttons on an appeal log or the dashboard (job `appeal_accept`).
/// `Err` is the refusal text.
async fn decide(
    app: &App,
    (gid, actor_id): (Id<GuildMarker>, Id<UserMarker>),
    id: i64,
    act: &str,
    reply: &str,
) -> Result<std::result::Result<(String, u32), String>> {
    let owner = app.guild_info(gid).await?.owner;
    let actor = app.level(gid, owner, actor_id).await?;
    type Row = (i64, String, String, Option<i64>, Option<String>, bool);
    // The row stays locked until the decision is written: a second reviewer (here or on the
    // dashboard) waits, then sees it handled, so a ban is never lifted for a denied appeal.
    let mut tx = app.pool.begin().await?;
    let row: Option<Row> = sqlx::query_as(
        "SELECT user_id, kind, status, decided_by, reply, verdict_sent_at IS NOT NULL FROM appeals
         WHERE id=$1 AND guild_id=$2 FOR UPDATE",
    )
    .bind(id)
    .bind(gid.get() as i64)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((user, kind, was, by, stored_reply, sent)) = row else {
        return Ok(Err("This appeal was already handled".into()));
    };
    // A retry of this same accept after its writes committed (R-h3 4): only the DM and the log
    // answer are left to do.
    let resumed = act == "accept" && was == "accepted" && by == Some(actor_id.get() as i64);
    if was != "open" && !resumed {
        return Ok(Err("This appeal was already handled".into()));
    }
    if !actor.has("appeals") || (act == "accept" && !actor.has(&kind)) {
        let no = crate::reply::say_line(app, gid, "reply.appeal.no_permit", &[]).await;
        return Ok(Err(no));
    }
    // Accepting lifts a ban or a timeout: the `unban` or `untimeout` command settings count, as
    // when staff type the command (a command narrowed to Trusted Admins, or turned off).
    if act == "accept" {
        let cmd = if kind == "ban" { "unban" } else { "untimeout" };
        let cfg = app.cfg(gid.get()).await?;
        if let Some(c) = brim_core::cmdcfg::of(&cfg.commands, cmd) {
            if (!c.prefix && !c.slash) || !c.only.allows(&actor) {
                return Ok(Err(format!(
                    "Accepting this appeal runs `{cmd}`, and this server's command settings do not let you use it"
                )));
            }
        }
    }
    let action = if act == "accept" {
        kind.as_str()
    } else {
        "appeals"
    };
    if let Some(why) = crate::commands::gated(app, gid, actor_id, &actor, action).await? {
        return Ok(Err(why));
    }
    let user_id = Id::new(user as u64);
    // What the lift can be undone with, as in the dashboard's action log.
    let mut inverse = None;
    if act == "accept" && !resumed {
        // The real end, so a revert gives the same punishment back: a temp ban's pending
        // unban, a long timeout's renewal target (Discord shows at most 28 days).
        let end = |sql: &'static str| {
            sqlx::query_scalar::<_, i64>(sql)
                .bind(gid.get() as i64)
                .bind(user.to_string())
                .fetch_optional(&app.pool)
        };
        if kind == "ban" {
            let until = end(
                "SELECT EXTRACT(EPOCH FROM run_at)::BIGINT FROM scheduled_jobs
                WHERE guild_id = $1 AND kind = 'unban' AND payload->>'user' = $2
                ORDER BY run_at DESC LIMIT 1",
            )
            .await?;
            inverse = Some(serde_json::json!({"op": "ban", "user": user, "until": until}));
        } else {
            let mut until = end("SELECT (payload->>'until_secs')::BIGINT FROM scheduled_jobs
                WHERE guild_id = $1 AND kind = 'timeout_renew' AND payload->>'user' = $2
                ORDER BY run_at DESC LIMIT 1")
            .await?;
            if until.is_none() {
                // An outage is an error (retried), not "no timeout": the undo would be lost.
                until = crate::http_err::member(&app.http, gid, user_id)
                    .await?
                    .and_then(|m| m.communication_disabled_until)
                    .map(|t| t.as_secs());
            }
            inverse = until
                .map(|until| serde_json::json!({"op": "timeout", "user": user, "until": until}));
        }
        let lifted = if kind == "ban" {
            app.http.delete_ban(gid, user_id).await.map(drop)
        } else {
            app.http
                .update_guild_member(gid, user_id)
                .communication_disabled_until(None)
                .await
                .map(drop)
        };
        if kind != "ban" && lifted.is_ok() {
            brim_automod::store::clear_strikes(&app.pool, gid.get(), user as u64).await?;
        }
        // A 404 means it was already lifted by hand; an outage is retried (job) or reported. A
        // member who left is a 404 too, and Discord keeps their timeout for when they are back.
        if let Err(e) = lifted.map_err(anyhow::Error::new) {
            if kind != "ban"
                && crate::http_err::gone_any(&e)
                && timeout_may_run(app, gid, id, user).await?
            {
                return Ok(Err(
                    "Could not lift the punishment: the member is not in the server \
                    and their timeout may still be on when they are back. Accept the appeal when \
                    they are back"
                        .into(),
                ));
            }
            if crate::http_err::refused(&e) && !crate::http_err::gone_any(&e) {
                tracing::warn!(?e, "lifting the punishment was refused");
                let why = crate::http_err::why(&e);
                return Ok(Err(format!("Could not lift the punishment: {why}")));
            }
            if !crate::http_err::gone_any(&e) {
                return Err(e);
            }
        }
    }
    let status = match act {
        "accept" => "accepted",
        "dismiss" => "dismissed",
        _ => "denied",
    };
    let reply = match resumed {
        true => stored_reply.unwrap_or_default(),
        false => reply.trim().chars().take(1000).collect::<String>(),
    };
    if !resumed {
        // One transaction: a crash between them would drop the jobs that hold the real end, so a
        // retry would record a permanent ban as the undo (R-h3 4).
        let done = sqlx::query(
            "UPDATE appeals SET status=$2, decided_by=$3, reply=nullif($4,''), decided_at=now() WHERE id=$1 AND status='open'",
        )
        .bind(id)
        .bind(status)
        .bind(actor_id.get() as i64)
        .bind(&reply)
        .execute(&mut *tx)
        .await?
        .rows_affected();
        if done == 0 {
            return Ok(Err("This appeal was already handled".into()));
        }
        if act == "accept" {
            // A ban's `lifted` below drops a pending raid punishment retry; a timeout has none.
            let jobs: &[&str] = if kind == "ban" {
                &["unban"]
            } else {
                &["timeout_renew", "raid_punish"]
            };
            brim_core::jobs::cancel_user(&mut *tx, gid.get() as i64, jobs, user as u64, None)
                .await?;
            sqlx::query("INSERT INTO action_log (guild_id, actor_id, action, target_id, inverse) VALUES ($1,$2,$3,$4,$5)")
                .bind(gid.get() as i64)
                .bind(actor_id.get() as i64)
                .bind(if kind == "ban" { "unban" } else { "untimeout" })
                .bind(user)
                .bind(inverse)
                .execute(&mut *tx)
                .await?;
        }
        // In the transaction too, so a crash after the commit never loses the Raider List allow
        // of an accepted ban appeal (R-h3 round 2): a listed user is let back in for good.
        if act == "accept" && kind == "ban" {
            brim_core::raiders::allow(&mut *tx, gid.get() as i64, user, actor_id.get() as i64)
                .await?;
        }
        if act == "blacklist" {
            sqlx::query("INSERT INTO appeal_blacklist (guild_id, user_id, added_by) VALUES ($1,$2,$3) ON CONFLICT DO NOTHING")
                .bind(gid.get() as i64)
                .bind(user)
                .bind(actor_id.get() as i64)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
    } else {
        drop(tx);
    }
    if act == "accept" {
        let until = crate::app::now_secs() + WATCH_SECS;
        let mut all = ACCEPTED.lock().unwrap_or_else(|e| e.into_inner());
        all.insert((gid.get(), user as u64), until);
    }
    if act == "accept" && !resumed {
        // The appeal is already decided; a lost stats row must not report it as failed.
        let stat = async {
            brim_core::cases::record(
                &mut *app.pool.acquire().await?,
                brim_core::cases::ModAction {
                    guild_id: gid.get() as i64,
                    mod_id: actor_id.get() as i64,
                    kind: if kind == "ban" { "unban" } else { "untimeout" },
                    source: "appeal",
                    target_id: Some(user),
                    case_no: None,
                    audit_id: None,
                    ai_client: None,
                    feature: Some("appeal"),
                },
            )
            .await
        }
        .await;
        if let Err(e) = stat {
            tracing::warn!(?e, "recording the appeal for mod stats failed");
        }
    }
    if act != "dismiss" && !sent {
        let verdict = if act == "accept" {
            "approved"
        } else {
            "denied"
        };
        let id_s = id.to_string();
        let vars = [
            ("kind", kind.as_str()),
            ("id", id_s.as_str()),
            ("verdict", verdict),
            ("reply", reply.as_str()),
        ];
        match crate::reply::dm_msg(
            app,
            Some(gid),
            user_id,
            if act == "accept" {
                "dm.appeal_approved"
            } else {
                "dm.appeal_denied"
            },
            &vars,
            &[],
        )
        .await
        {
            true => {
                sqlx::query("UPDATE appeals SET verdict_sent_at = now() WHERE id = $1")
                    .bind(id)
                    .execute(&app.pool)
                    .await?;
            }
            false => tracing::warn!("appeal verdict DM failed"),
        }
    }
    let (word, color) = match act {
        "accept" => ("Approved", HANDLED),
        "dismiss" => ("Dismissed", RED),
        "blacklist" => ("Denied and blacklisted", RED),
        _ => ("Denied", RED),
    };
    let mut line = format!("{word} by {}", brim_core::people::person(actor_id));
    if !reply.is_empty() {
        line.push_str(&format!("\n{reply}"));
    }
    Ok(Ok((line, color)))
}

/// Handles the appeal log buttons and the reply modal; `false` when the interaction is not one of them.
pub async fn handle(app: &App, i: &Interaction) -> Result<bool> {
    let client = app.http.interaction(Id::new(app.me.get()));
    let (custom_id, reply) = match &i.data {
        Some(InteractionData::MessageComponent(c)) => (c.custom_id.as_str(), String::new()),
        Some(InteractionData::ModalSubmit(m)) => (
            m.custom_id.as_str(),
            m.components
                .iter()
                .find_map(crate::verify::typed_text)
                .unwrap_or_default(),
        ),
        _ => return Ok(false),
    };
    let modal = custom_id.starts_with(MODAL);
    let parsed = custom_id
        .strip_prefix(MODAL)
        .or_else(|| custom_id.strip_prefix("appeal:"))
        .and_then(|r| r.split_once(':'))
        .and_then(|(id, a)| Some((id.parse::<i64>().ok()?, a)));
    let Some((id, act)) = parsed else {
        return Ok(false);
    };
    if !modal && act != "dismiss" {
        let input = Component::TextInput(TextInput {
            id: None,
            custom_id: "reply".into(),
            #[allow(deprecated)]
            label: Some("Reply (optional, sent to the member)".into()),
            max_length: Some(1000),
            min_length: None,
            placeholder: None,
            required: Some(false),
            style: TextInputStyle::Paragraph,
            value: None,
        });
        let resp = InteractionResponse {
            kind: InteractionResponseType::Modal,
            data: Some(InteractionResponseData {
                custom_id: Some(format!("{MODAL}{id}:{act}")),
                title: Some("Appeal reply".into()),
                components: Some(vec![Component::ActionRow(ActionRow {
                    id: None,
                    components: vec![input],
                })]),
                ..Default::default()
            }),
        };
        client.create_response(i.id, &i.token, &resp).await?;
        return Ok(true);
    }
    let (Some(gid), Some(actor_id)) = (i.guild_id, i.author_id()) else {
        return Ok(false);
    };
    // The lift and the DM can take longer than Discord's 3 s.
    let defer = InteractionResponse {
        kind: InteractionResponseType::DeferredUpdateMessage,
        data: None,
    };
    client.create_response(i.id, &i.token, &defer).await?;
    let no = match decide(app, (gid, actor_id), id, act, &reply).await {
        Ok(Ok((line, color))) => {
            let mut edit = client.update_response(&i.token).components(Some(&[]));
            let embed = i.message.as_ref().and_then(|m| m.embeds.first().cloned());
            let embed = embed.map(|mut e| {
                e.color = Some(color);
                // Over 1024 or a 26th field, Discord refuses the update and the buttons stay.
                if e.fields.len() < 25 {
                    e.fields.push(EmbedField {
                        inline: false,
                        name: "Decision".into(),
                        value: line.chars().take(1024).collect(),
                    });
                }
                [e]
            });
            if let Some(e) = &embed {
                edit = edit.embeds(Some(e));
            }
            edit.await?;
            return Ok(true);
        }
        Ok(Err(m)) => m,
        Err(e) => {
            tracing::warn!(?e, "appeal decision failed");
            format!("Something went wrong: {}", crate::http_err::why(&e))
        }
    };
    client
        .create_followup(&i.token)
        .content(&no)
        .flags(MessageFlags::EPHEMERAL)
        .allowed_mentions(Some(&AllowedMentions::default()))
        .await?;
    Ok(true)
}

/// Per server and member: until when an accepted appeal makes their messages count as from a
/// suspicious account (a little more automod heat for 7 days, owner decision 2026-11-22).
static ACCEPTED: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<(u64, u64), i64>>> =
    std::sync::LazyLock::new(Default::default);
const WATCH_SECS: i64 = 7 * 86_400;

pub fn recently_accepted(gid: Id<GuildMarker>, user: Id<UserMarker>) -> bool {
    let now = crate::app::now_secs();
    let mut all = ACCEPTED.lock().unwrap_or_else(|e| e.into_inner());
    all.retain(|_, until| *until > now);
    all.contains_key(&(gid.get(), user.get()))
}

/// The accepts of the last 7 days, read once at start.
pub async fn load_accepted(pool: &sqlx::PgPool) {
    let rows: Result<Vec<(i64, i64, i64)>, _> = sqlx::query_as(
        "SELECT guild_id, user_id, EXTRACT(EPOCH FROM decided_at)::BIGINT FROM appeals
         WHERE status = 'accepted' AND decided_at > now() - interval '7 days'",
    )
    .fetch_all(pool)
    .await;
    match rows {
        Ok(rows) => {
            let mut all = ACCEPTED.lock().unwrap_or_else(|e| e.into_inner());
            for (g, u, at) in rows {
                all.insert((g as u64, u as u64), at + WATCH_SECS);
            }
        }
        Err(e) => tracing::warn!(?e, "reading the recently accepted appeals failed"),
    }
}

/// Job `appeal_accept`: a dashboard accept runs here, so it goes through the same permit, panic
/// lock and command rate limit as the log button. A refusal is posted in the appeal log.
pub async fn accept_job(app: &App, gid: Id<GuildMarker>, p: &serde_json::Value) -> Result<()> {
    use anyhow::Context;
    let id = p["id"].as_i64().context("job payload has no id")?;
    let by = p["by"]
        .as_u64()
        .filter(|b| *b > 0)
        .context("job payload has no by")?;
    let reply = p["reply"].as_str().unwrap_or_default();
    match decide(app, (gid, Id::new(by)), id, "accept", reply).await? {
        Ok((line, color)) => close_log(app, gid, id, &line, color).await,
        Err(why) => {
            let log = not_accepted_log(id, by, &why);
            crate::events::send_log(app, gid.get(), brim_logging::LogKind::Appeal, log).await?;
        }
    }
    Ok(())
}

pub(crate) fn not_accepted_log(id: i64, by: u64, why: &str) -> brim_logging::Log {
    let staff = brim_core::people::person(by);
    brim_logging::Log::new("Appeal Not Accepted", RED)
        .line("Appeal", &format!("#{id}"))
        .line("Staff", &staff)
        .text(why)
        .var("appeal", &id.to_string())
        .var("by", &staff)
        .var("error", why)
}

/// What the log button's answer does for a decision made elsewhere: Decision field, colour, no buttons.
async fn close_log(app: &App, gid: Id<GuildMarker>, id: i64, line: &str, color: u32) {
    if let Err(e) = edit_log(app, gid, id, "Decision", line, true, Some(color)).await {
        tracing::warn!(?e, "closing the appeal log failed");
    }
}

/// Job `appeal_log`: an edit of an appeal's log post the dashboard asked for.
pub async fn log_job(app: &App, gid: Id<GuildMarker>, p: &serde_json::Value) -> Result<()> {
    let id = p["id"].as_i64().unwrap_or(0);
    let color = p["color"].as_u64().map(|c| c as u32);
    let (name, value) = (
        p["name"].as_str().unwrap_or("Note"),
        p["value"].as_str().unwrap_or(""),
    );
    edit_log(app, gid, id, name, value, p["close"] == true, color).await
}

/// Adds the field `name` to the appeal's log post (`brim_core::appeal_log::add_field`); `close`
/// also takes its buttons off. An addition to an appeal that is no longer open is left out. One
/// edit of an appeal at a time: each reads the post and writes all of it back.
async fn edit_log(
    app: &App,
    gid: Id<GuildMarker>,
    id: i64,
    name: &str,
    value: &str,
    close: bool,
    color: Option<u32>,
) -> Result<()> {
    static ONE: std::sync::LazyLock<brim_core::keyed::Keyed<i64>> =
        std::sync::LazyLock::new(Default::default);
    let gate = ONE.of(id);
    let _one = gate.lock().await;
    let row: Option<(Option<i64>, Option<i64>, String)> = sqlx::query_as(
        "SELECT log_channel, log_message, status FROM appeals WHERE id = $1 AND guild_id = $2",
    )
    .bind(id)
    .bind(gid.get() as i64)
    .fetch_optional(&app.pool)
    .await?;
    let Some((Some(ch), Some(msg), status)) = row else {
        return Ok(());
    };
    if !close && status != "open" {
        return Ok(());
    }
    let (ch, msg) = (Id::new(ch as u64), Id::new(msg as u64));
    let m = match app.http.message(ch, msg).await {
        Ok(r) => r.model().await?,
        Err(e) if crate::http_err::gone(&e) => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    let mut embeds = serde_json::to_value(&m.embeds)?;
    if let (Some(c), Some(e)) = (color, embeds.get_mut(0).and_then(|e| e.as_object_mut())) {
        e.insert("color".into(), c.into());
    }
    brim_core::appeal_log::add_field(&mut embeds, name, value, close);
    let mut embeds: Vec<twilight_model::channel::message::Embed> = serde_json::from_value(embeds)?;
    embeds.truncate(1);
    let edit = app.http.update_message(ch, msg).embeds(Some(&embeds));
    if close {
        edit.components(Some(&[])).await?;
    } else {
        edit.await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    /// D24: a dashboard accept runs through the bot's checks, and a revert gives the temp ban
    /// back with its old end.
    #[tokio::test]
    async fn a_queued_accept_is_checked_and_a_revert_keeps_the_temp_ban_temp() {
        use crate::test_support::T;
        use serde_json::json;
        let Some(t) = T::new(201).await else { return };
        let (g, user) = (t.g(0), t.base + 5);
        t.server_config(0, t.owner(), json!({})).await;
        t.exec("DELETE FROM appeals WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.ban(0, user, "spam");
        let end = crate::app::now_secs() + 3_600;
        let job = json!({ "user": user });
        brim_core::jobs::enqueue(&t.app.pool, g.get() as i64, "unban", job, end)
            .await
            .unwrap();
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO appeals (guild_id, user_id, username, kind, answers) VALUES ($1, $2, 'u', 'ban', '[]') RETURNING id",
        )
        .bind(g.get() as i64)
        .bind(user as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        let status = || {
            sqlx::query_scalar::<_, String>("SELECT status FROM appeals WHERE id = $1")
                .bind(id)
                .fetch_one(&t.app.pool)
        };
        // No permit: refused, nothing lifted.
        let p = json!({"id": id, "by": t.base + 6, "reply": ""});
        super::accept_job(&t.app, g, &p).await.unwrap();
        assert_eq!(status().await.unwrap(), "open");
        assert!(t.banned(0, user).is_some());
        // The Raider List had banned them: the accept lets them back in, in the same transaction.
        sqlx::query(
            "INSERT INTO raider_actions (guild_id, user_id, action) VALUES ($1, $2, 'ban')",
        )
        .bind(g.get() as i64)
        .bind(user as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
        // The owner: lifted, and the undo remembers the temp ban's end.
        let p = json!({"id": id, "by": t.owner(), "reply": ""});
        super::accept_job(&t.app, g, &p).await.unwrap();
        assert_eq!(status().await.unwrap(), "accepted");
        assert!(t.banned(0, user).is_none());
        let allowed: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM raider_allow WHERE guild_id = $1 AND user_id = $2",
        )
        .bind(g.get() as i64)
        .bind(user as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        assert_eq!(
            allowed, 1,
            "the Raider List allow is saved with the decision"
        );
        // R-h3 4: a retry after the writes committed but before the DM sends the DM, once, and
        // writes nothing twice.
        let dms = || t.calls("POST /users/@me/channels");
        let before = dms();
        sqlx::query("UPDATE appeals SET verdict_sent_at = NULL WHERE id = $1")
            .bind(id)
            .execute(&t.app.pool)
            .await
            .unwrap();
        super::accept_job(&t.app, g, &p).await.unwrap();
        super::accept_job(&t.app, g, &p).await.unwrap();
        assert_eq!(dms(), before + 1, "the missed DM is sent once");
        let logs: i64 = sqlx::query_scalar("SELECT count(*) FROM action_log WHERE guild_id = $1")
            .bind(g.get() as i64)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
        assert_eq!(logs, 1);
        let inv: serde_json::Value = sqlx::query_scalar(
            "SELECT inverse FROM action_log WHERE guild_id = $1 AND action = 'unban'",
        )
        .bind(g.get() as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        assert_eq!(inv["until"], json!(end));
        assert!(
            t.take("unban").await.is_empty(),
            "the lift drops the old unban"
        );
        let inv = serde_json::from_value(inv).unwrap();
        crate::antinuke::run_inverse(&t.app, g, &inv).await.unwrap();
        assert!(t.banned(0, user).is_some());
        let unbans = t.take("unban").await;
        assert_eq!(unbans.len(), 1);
        assert!((unbans[0].2 - 3_600).abs() < 30, "{unbans:?}");
        // R-h3 3: a revert whose ban fails leaves no unban job that could lift a later ban.
        t.set(|m| {
            m.bans.clear();
            m.fail_put_5xx = true;
        });
        assert!(crate::antinuke::run_inverse(&t.app, g, &inv).await.is_err());
        assert!(
            t.take("unban").await.is_empty(),
            "the failed revert's job is dropped"
        );
        t.set(|m| m.fail_put_5xx = false);
        t.exec("DELETE FROM appeals WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
    }

    /// The press is answered before the lift and the DM, which can take longer than Discord's 3 s.
    #[tokio::test]
    async fn the_reply_form_answers_before_the_slow_calls() {
        use crate::test_support::T;
        use serde_json::json;
        let Some(t) = T::new(34).await else { return };
        let (g, user) = (t.g(0), t.base + 5);
        t.server_config(0, t.owner(), json!({})).await;
        t.exec("DELETE FROM appeals WHERE guild_id = $1").await;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO appeals (guild_id, user_id, username, kind, answers) VALUES ($1, $2, 'u', 'ban', '[]') RETURNING id",
        )
        .bind(g.get() as i64)
        .bind(user as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        let form = |by: u64| -> twilight_model::application::interaction::Interaction {
            serde_json::from_value(json!({
                "id": "5", "application_id": "1", "type": 5, "token": "tok", "version": 1,
                "guild_id": g.to_string(), "channel_id": "1",
                "data": {"custom_id": format!("appealm:{id}:deny"), "components": []},
                "member": {"user": {"id": by.to_string(), "username": "o", "discriminator": "0", "avatar": null},
                    "roles": [], "joined_at": "2020-01-01T00:00:00.000000+00:00",
                    "deaf": false, "mute": false, "flags": 0, "permissions": "0"},
                "entitlements": [], "authorizing_integration_owners": {}, "attachment_size_limit": 8388608
            }))
            .unwrap()
        };
        let at = |what: &str| {
            let m = t.mock.lock().unwrap();
            m.log.iter().position(|l| l.contains(what))
        };
        assert!(super::handle(&t.app, &form(t.owner())).await.unwrap());
        let (answer, dm) = (at("/callback"), at("POST /users/@me/channels"));
        assert!(dm.is_some() && answer < dm, "{answer:?} {dm:?}");
        assert_eq!(t.calls("@original"), 1, "the log post gets the decision");
        // A refusal stays private to the presser.
        assert!(super::handle(&t.app, &form(t.owner())).await.unwrap());
        assert_eq!(t.calls("already handled"), 1);
        t.exec("DELETE FROM appeals WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    /// Brim lifted the timeout itself, so the member who then left is not told it may still be on.
    #[tokio::test]
    async fn an_untimeout_after_the_appeal_ends_the_timeout() {
        use crate::test_support::T;
        let Some(t) = T::new(35).await else { return };
        let (g, user) = (t.g(0), t.base + 5);
        t.exec("DELETE FROM appeals WHERE guild_id = $1").await;
        t.exec("DELETE FROM cases WHERE guild_id = $1").await;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO appeals (guild_id, user_id, username, kind, answers) VALUES ($1, $2, 'u', 'timeout', '[]') RETURNING id",
        )
        .bind(g.get() as i64)
        .bind(user as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        let may_run = || super::timeout_may_run(&t.app, g, id, user as i64);
        let untimeout = |no: i32, at: &'static str| {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "INSERT INTO cases (guild_id, case_no, kind, user_id, mod_id, created_at) VALUES ($1, $2, 'untimeout', $3, 1, {at})"
            )))
            .bind(g.get() as i64)
            .bind(no)
            .bind(user as i64)
            .execute(&t.app.pool)
        };
        untimeout(1, "now() - interval '1 day'").await.unwrap();
        assert!(may_run().await.unwrap(), "an older untimeout says nothing");
        untimeout(2, "now()").await.unwrap();
        assert!(!may_run().await.unwrap());
        t.exec("DELETE FROM appeals WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    #[test]
    fn link_has_no_double_slash() {
        let g = twilight_model::id::Id::new(5);
        assert_eq!(super::link("https://x.io/", g), "https://x.io/#/appeal/5");
    }
}
