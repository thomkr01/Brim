//! Message Builder phase 5: schedule rules ("Automate" tab). Owner, Extra Owners and Trusted Admins
//! make them here; the bot runs them (`crates/bot/src/msgrun/schedule.rs`) and marks "every N
//! messages" as due.
use crate::{
    access::Level,
    api::{self, Res},
    auth::Sess,
    embeds,
    lockdown::audit,
    ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use brim_core::msgsched::{self, Spec};
use chrono::{DateTime, Utc};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};

/// Schedule rules per message (plan 6: the reference's 7).
pub(crate) const MAX_RULES: i64 = 7;

pub fn routes() -> Router<AppState> {
    let r = "/api/guilds/{guild}/embeds/{id}/rules";
    Router::new()
        .route(r, get(list).post(save))
        .route(&format!("{r}/preview"), post(preview))
        .route(&format!("{r}/{{rule}}/delete"), post(delete))
}

/// Each line with its next three runs (unix seconds), for the list under it.
pub(crate) fn lines_view(s: &Spec, now: DateTime<Utc>) -> Vec<Value> {
    s.lines
        .iter()
        .map(|l| {
            json!({
                "text": msgsched::describe(l),
                "next": msgsched::upcoming(s, l, now, 3).iter().map(DateTime::timestamp).collect::<Vec<_>>(),
            })
        })
        .collect()
}

async fn list(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    #[allow(clippy::type_complexity)]
    let rows: Vec<(i64, bool, Option<i64>, Value, Option<DateTime<Utc>>, Option<String>, Option<DateTime<Utc>>, i64)> =
        sqlx::query_as(
            "select id, enabled, channel_id, spec, next_at, issue, last_run, created_by from message_rules
             where embed_id = $1 and guild_id = $2 and kind = 'schedule' order by id",
        )
        .bind(id)
        .bind(guild)
        .fetch_all(&st.db)
        .await?;
    let now = Utc::now();
    Ok(Json(json!(rows
        .into_iter()
        .map(|(rid, on, ch, spec, next, issue, last, by)| {
            let lines = msgsched::parse(&spec, now)
                .map(|p| lines_view(&p, now))
                .unwrap_or_default();
            json!({
                "id": rid, "enabled": on, "channel": ch.map(|c| c.to_string()), "spec": spec,
                "next": next.map(|n| n.timestamp()), "issue": issue, "last_run": last.map(|l| l.timestamp()),
                "created_by": by.to_string(), "lines": lines,
            })
        })
        .collect::<Vec<_>>())))
}

#[derive(Deserialize)]
struct Preview {
    spec: Value,
}

/// The next runs of a rule being edited, before it is saved.
async fn preview(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, _)): Path<(i64, i64)>,
    Json(b): Json<Preview>,
) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    let now = Utc::now();
    let spec = msgsched::parse(&b.spec, now).map_err(ApiError::BadRequest)?;
    Ok(Json(json!({"lines": lines_view(&spec, now)})))
}

#[derive(Deserialize)]
struct Save {
    #[serde(default)]
    rule: Option<i64>,
    channel: Option<String>,
    spec: Value,
    enabled: bool,
    /// The message version the page showed (see [`embeds::VERSION`]).
    #[serde(default)]
    seen: Option<String>,
}

/// Rules in a whole server (plan 6: bounds the trigger path).
pub(crate) const MAX_SERVER_RULES: i64 = 50;

/// Refuses a new rule past [`MAX_SERVER_RULES`]; counted under a per-server lock so two saves
/// cannot both pass.
pub(crate) async fn server_room(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    guild: i64,
) -> Result<(), ApiError> {
    sqlx::query("select pg_advisory_xact_lock(hashtext('message_rules'), $1::int)")
        .bind((guild % i64::from(i32::MAX)) as i32)
        .execute(&mut **tx)
        .await?;
    let n: i64 = sqlx::query_scalar("select count(*) from message_rules where guild_id = $1")
        .bind(guild)
        .fetch_one(&mut **tx)
        .await?;
    if n >= MAX_SERVER_RULES {
        return Err(ApiError::BadRequest(format!(
            "a server has at most {MAX_SERVER_RULES} schedules and triggers: delete one first"
        )));
    }
    Ok(())
}

/// Locks the message row (a save of the message, `embeds::save`, checks for rules under the same
/// lock) and returns its version. A rule that is turned on vouches for the message, so then the
/// message must be ready (`answer`: for a trigger answer, where member variables work), be the
/// version the page showed, and not be a save by an older Brim (after a rollback).
pub(crate) async fn lock_message(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    guild: i64,
    id: i64,
    enabled: bool,
    seen: Option<&str>,
    answer: bool,
) -> Result<String, ApiError> {
    let msg: Option<(Value, String, bool)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select {}, {}, saved_at = updated_at from embeds where id = $1 and guild_id = $2 for update",
        embeds::MSG,
        embeds::VERSION
    )))
    .bind(id)
    .bind(guild)
    .fetch_optional(&mut **tx)
    .await?;
    let (msg, version, current) = msg.ok_or(ApiError::NotFound)?;
    if enabled {
        if let Some(why) = embeds::missing_in(&msg, answer) {
            return Err(ApiError::BadRequest(format!(
                "the message is not ready, so the rule cannot be on: {why}"
            )));
        }
        if seen != Some(version.as_str()) {
            return Err(ApiError::BadRequest(
                "the message changed since you opened it: reload the page and check it first"
                    .into(),
            ));
        }
        if !current {
            return Err(ApiError::BadRequest(
                "an older Brim version saved this message: save it again on the Message tab first"
                    .into(),
            ));
        }
    }
    Ok(version)
}

/// A rule that is on sends the message as this Trusted Admin saw it ([`lock_message`] checked
/// that), so turning it on vouches for that version, as a save of the message would.
pub(crate) async fn vouch(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    guild: i64,
    id: i64,
    level: Level,
) -> Result<String, ApiError> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "update embeds set saved_level = greatest(saved_level, $3), saved_at = now(), updated_at = now()
         where id = $1 and guild_id = $2 returning {}",
        embeds::VERSION
    )))
    .bind(id)
    .bind(guild)
    .bind(if level >= Level::Owner { 4i16 } else { 3 })
    .fetch_one(&mut **tx)
    .await?)
}

/// Checks a rule's channel with the one "may Brim post here" rule.
pub(crate) async fn check_channel(st: &AppState, guild: i64, channel: i64) -> Result<(), ApiError> {
    let ch = embeds::discord(st, Method::GET, &format!("/channels/{channel}"), None)
        .await?
        .unwrap_or_default();
    embeds::may_post(st, guild, &ch, true, true).await
}

/// Adds or changes a schedule rule (Owner, Extra Owners, Trusted Admins).
async fn save(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
    Json(b): Json<Save>,
) -> Res {
    let level = api::require(&st, &s, guild, Level::Admin, false).await?;
    let now = Utc::now();
    let channel: i64 = b
        .channel
        .as_deref()
        .and_then(|c| c.trim().parse().ok())
        .ok_or_else(|| ApiError::BadRequest("Choose a channel first.".into()))?;
    check_channel(&st, guild, channel).await?;
    let mut tx = st.db.begin().await?;
    let version = lock_message(&mut tx, guild, id, b.enabled, b.seen.as_deref(), false).await?;
    // A changed rule keeps its "every N minutes" anchor only when that is all that changed is not
    // worth tracking: every save starts the repeats again from now.
    let mut given = b.spec.clone();
    given.as_object_mut().map(|o| o.remove("start"));
    let spec = msgsched::parse(&given, now).map_err(ApiError::BadRequest)?;
    if msgsched::too_close(&spec, now) {
        return Err(ApiError::BadRequest(format!(
            "two times of this schedule come less than {} minutes apart: move one",
            msgsched::MIN_MINUTES
        )));
    }
    let next = msgsched::next(&spec, now);
    if b.enabled && next.is_none() && msgsched::messages(&spec).is_none() {
        return Err(ApiError::BadRequest(
            "every time of this schedule is in the past: add a time".into(),
        ));
    }
    let stored = msgsched::to_json(&spec);
    let rid: i64 = match b.rule {
        Some(rid) => sqlx::query_scalar(
            "update message_rules set channel_id = $3, spec = $4, enabled = $5, next_at = $6, due_messages = false,
                 waiting_once = false, issue = null, updated_by = $7, updated_at = now()
             where id = $1 and embed_id = $2 and guild_id = $8 and kind = 'schedule' returning id",
        )
        .bind(rid)
        .bind(id)
        .bind(channel)
        .bind(&stored)
        .bind(b.enabled)
        .bind(next)
        .bind(s.user_id)
        .bind(guild)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ApiError::NotFound)?,
        None => {
            let n: i64 = sqlx::query_scalar(
                "select count(*) from message_rules where embed_id = $1 and kind = 'schedule' and guild_id = $2",
            )
            .bind(id)
            .bind(guild)
            .fetch_one(&mut *tx)
            .await?;
            if n >= MAX_RULES {
                return Err(ApiError::BadRequest(format!(
                    "a message has at most {MAX_RULES} schedules"
                )));
            }
            server_room(&mut tx, guild).await?;
            sqlx::query_scalar(
                "insert into message_rules (embed_id, guild_id, kind, enabled, channel_id, spec, next_at, created_by, updated_by)
                 values ($1, $2, 'schedule', $3, $4, $5, $6, $7, $7) returning id",
            )
            .bind(id)
            .bind(guild)
            .bind(b.enabled)
            .bind(channel)
            .bind(&stored)
            .bind(next)
            .bind(s.user_id)
            .fetch_one(&mut *tx)
            .await?
        }
    };
    let version = if b.enabled {
        vouch(&mut tx, guild, id, level).await?
    } else {
        version
    };
    tx.commit().await?;
    let what: Vec<String> = spec.lines.iter().map(msgsched::describe).collect();
    audit(
        &st,
        &s,
        guild,
        format!(
            "{} the schedule “{}” → <#{channel}> of message #{id}",
            if b.rule.is_some() { "changed" } else { "added" },
            what.join(" · ")
        ),
    )
    .await?;
    Ok(Json(
        json!({"id": rid, "next": next.map(|n| n.timestamp()), "version": version}),
    ))
}

async fn delete(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id, rule)): Path<(i64, i64, i64)>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    let gone = sqlx::query(
        "delete from message_rules where id = $1 and embed_id = $2 and guild_id = $3 and kind = 'schedule'",
    )
    .bind(rule)
    .bind(id)
    .bind(guild)
    .execute(&st.db)
    .await?
    .rows_affected();
    if gone == 0 {
        return Err(ApiError::NotFound);
    }
    audit(
        &st,
        &s,
        guild,
        format!("deleted a schedule of message #{id}"),
    )
    .await?;
    Ok(Json(json!({"ok": true})))
}

/// Runs due schedules, forever: one claim per rule (the next run is stored before the send), so a
/// second dashboard during an update, or a crash mid-send, never sends one run twice.
pub(crate) async fn runner(st: AppState) {
    // The bot NOTIFYs `message_runs` when it queues a trigger answer, so answers go out at once;
    // schedules and timed deletes are checked at least every 10 s.
    let mut listen = match sqlx::postgres::PgListener::connect_with(&st.db).await {
        Ok(mut l) => l.listen("message_runs").await.ok().map(|_| l),
        Err(e) => {
            tracing::warn!(?e, "message rules: no LISTEN, answers wait up to 10 s");
            None
        }
    };
    loop {
        let mut more = false;
        for r in [
            crate::giveaway_plans::run_one(&st).await,
            crate::msgdead::sweep_one(&st).await,
        ] {
            match r {
                // More may be due: go on at once.
                Ok(m) => more |= m,
                Err(e) => tracing::warn!(?e, "message rules: a run failed"),
            }
        }
        if more {
            continue;
        }
        let wait = std::time::Duration::from_secs(10);
        match listen.as_mut() {
            Some(l) => {
                if let Ok(Err(e)) = tokio::time::timeout(wait, l.recv()).await {
                    tracing::warn!(?e, "message rules: LISTEN dropped");
                    tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                }
            }
            None => tokio::time::sleep(wait).await,
        }
    }
}
