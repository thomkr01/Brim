//! Message Builder phase 6: trigger rules ("Automation" tab, "When members write"). Owner, Extra
//! Owners and Trusted Admins make them. The bot finds a trigger in a member's message, queues an
//! answer (`message_runs`, with a NOTIFY) and sends it (`crates/bot/src/msgrun/trigger.rs`).
use crate::{
    access::Level,
    api::{self, Res},
    auth::Sess,
    embeds,
    lockdown::audit,
    msgrules::{self, MAX_RULES},
    ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use brim_core::msgtrig;
use chrono::{DateTime, Utc};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};

/// Patterns and words in all of a server's trigger rules (the bot matches every one per message).
const MAX_SERVER_PATTERNS: i64 = 30;
const MAX_SERVER_WORDS: i64 = 300;

pub fn routes() -> Router<AppState> {
    let r = "/api/guilds/{guild}/embeds/{id}/triggers";
    Router::new()
        .route(r, get(list).post(save))
        .route(&format!("{r}/try"), post(try_text))
        .route(&format!("{r}/{{rule}}/delete"), post(delete))
}

async fn list(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    #[allow(clippy::type_complexity)]
    let rows: Vec<(i64, bool, Value, Option<String>, Option<DateTime<Utc>>)> = sqlx::query_as(
        "select id, enabled, spec, issue, last_run from message_rules
         where embed_id = $1 and guild_id = $2 and kind = 'trigger' order by id",
    )
    .bind(id)
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(rid, on, spec, issue, last)| json!({
            "id": rid, "enabled": on, "spec": spec, "issue": issue,
            "last_run": last.map(|l| l.timestamp()),
        }))
        .collect::<Vec<_>>())))
}

#[derive(Deserialize)]
struct Try {
    spec: Value,
    text: String,
}

/// "Try a message": which word or pattern of a rule being edited a message would trigger.
async fn try_text(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, _)): Path<(i64, i64)>,
    Json(b): Json<Try>,
) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    let mut spec = b.spec;
    let Some(o) = spec.as_object_mut() else {
        return Err(ApiError::BadRequest("the rule must be an object".into()));
    };
    // A rule being edited may have no channel yet; it still shows what matches.
    if o.get("channels")
        .and_then(Value::as_array)
        .is_none_or(Vec::is_empty)
    {
        o.insert("channels".into(), json!(["0"]));
    }
    let p = msgtrig::parse(&spec).map_err(ApiError::BadRequest)?;
    Ok(Json(
        json!({"matched": p.find(&b.text).map(|t| t.text.clone())}),
    ))
}

#[derive(Deserialize)]
struct Save {
    #[serde(default)]
    rule: Option<i64>,
    spec: Value,
    enabled: bool,
    #[serde(default)]
    seen: Option<String>,
}

/// Adds or changes a trigger rule (Owner, Extra Owners, Trusted Admins).
async fn save(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
    Json(b): Json<Save>,
) -> Res {
    let level = api::require(&st, &s, guild, Level::Admin, false).await?;
    let spec = msgtrig::parse(&b.spec).map_err(ApiError::BadRequest)?;
    // A rule that is off answers nothing: staff can switch it off when its channel or role is gone.
    if b.enabled {
        for c in &spec.channels {
            msgrules::check_channel(&st, guild, *c as i64).await?;
        }
        if !spec.roles.is_empty() {
            let roles = embeds::discord(&st, Method::GET, &format!("/guilds/{guild}/roles"), None)
                .await?
                .and_then(|v| v.as_array().cloned())
                .unwrap_or_default();
            let here = |r: &u64| {
                roles
                    .iter()
                    .any(|x| x["id"].as_str() == Some(&r.to_string()))
            };
            if let Some(bad) = spec.roles.iter().find(|r| !here(r)) {
                return Err(ApiError::BadRequest(format!(
                    "the role with id {bad} is not in this server"
                )));
            }
        }
    }
    let stored = spec.to_json();
    let mut tx = st.db.begin().await?;
    // The message first, then the server's lock: the order of a schedule save, or two saves at
    // once deadlock.
    let version =
        msgrules::lock_message(&mut tx, guild, id, b.enabled, b.seen.as_deref(), true).await?;
    // A whole server's patterns and words, so one server cannot load the bot with regex work.
    sqlx::query("select pg_advisory_xact_lock(hashtext('message_rules'), $1::int)")
        .bind((guild % i64::from(i32::MAX)) as i32)
        .execute(&mut *tx)
        .await?;
    let (patterns, words): (i64, i64) = sqlx::query_as(
        "select coalesce(sum(jsonb_array_length(spec->'patterns')), 0)::bigint,
                coalesce(sum(jsonb_array_length(spec->'words')), 0)::bigint
         from message_rules where guild_id = $1 and kind = 'trigger' and id <> coalesce($2, 0)",
    )
    .bind(guild)
    .bind(b.rule)
    .fetch_one(&mut *tx)
    .await?;
    let n = |k: &str| stored[k].as_array().map_or(0, Vec::len) as i64;
    if patterns + n("patterns") > MAX_SERVER_PATTERNS || words + n("words") > MAX_SERVER_WORDS {
        return Err(ApiError::BadRequest(format!(
            "a server has at most {MAX_SERVER_PATTERNS} patterns and {MAX_SERVER_WORDS} words in all its triggers"
        )));
    }
    let rid: i64 = match b.rule {
        Some(rid) => sqlx::query_scalar(
            "update message_rules set spec = $3, enabled = $4, issue = null, updated_by = $5, updated_at = now()
             where id = $1 and embed_id = $2 and guild_id = $6 and kind = 'trigger' returning id",
        )
        .bind(rid)
        .bind(id)
        .bind(&stored)
        .bind(b.enabled)
        .bind(s.user_id)
        .bind(guild)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or(ApiError::NotFound)?,
        None => {
            let n: i64 = sqlx::query_scalar(
                "select count(*) from message_rules where embed_id = $1 and kind = 'trigger' and guild_id = $2",
            )
            .bind(id)
            .bind(guild)
            .fetch_one(&mut *tx)
            .await?;
            if n >= MAX_RULES {
                return Err(ApiError::BadRequest(format!(
                    "a message has at most {MAX_RULES} triggers"
                )));
            }
            msgrules::server_room(&mut tx, guild).await?;
            sqlx::query_scalar(
                "insert into message_rules (embed_id, guild_id, kind, enabled, spec, created_by, updated_by)
                 values ($1, $2, 'trigger', $3, $4, $5, $5) returning id",
            )
            .bind(id)
            .bind(guild)
            .bind(b.enabled)
            .bind(&stored)
            .bind(s.user_id)
            .fetch_one(&mut *tx)
            .await?
        }
    };
    let version = if b.enabled {
        msgrules::vouch(&mut tx, guild, id, level).await?
    } else {
        version
    };
    tx.commit().await?;
    let words: Vec<&str> = spec.triggers.iter().map(|t| t.text.as_str()).collect();
    let chans: Vec<String> = spec.channels.iter().map(|c| format!("<#{c}>")).collect();
    audit(
        &st,
        &s,
        guild,
        format!(
            "{} the trigger “{}” in {} of message #{id} (answer {})",
            if b.rule.is_some() { "changed" } else { "added" },
            words.join("”, “"),
            chans.join(", "),
            if spec.dm { "by DM" } else { "in the channel" }
        ),
    )
    .await?;
    Ok(Json(json!({"id": rid, "version": version})))
}

async fn delete(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id, rule)): Path<(i64, i64, i64)>,
) -> Res {
    msgrules::delete_rule(&st, &s, (guild, id, rule), "trigger").await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A trigger save and a new schedule of one message take the two locks in the same order, so
    /// Postgres never has to stop one of them.
    #[tokio::test]
    async fn a_trigger_save_and_a_schedule_save_do_not_deadlock() {
        let base = 9_100_000_700_000;
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(base).await else {
            return;
        };
        let app = axum::Router::new().fallback(move |uri: axum::http::Uri| async move {
            let p = uri.path();
            axum::Json(match p.rsplit('/').next() {
                Some("500") => {
                    json!({"id": "500", "guild_id": g.to_string(), "type": 0, "permission_overwrites": []})
                }
                Some("roles") => json!([{"id": g.to_string(), "permissions": "8", "position": 0}]),
                Some("@me") => json!({"id": "1"}),
                _ if p.contains("/members/") => json!({"roles": []}),
                _ => json!({"id": g.to_string(), "owner_id": "7", "roles": []}),
            })
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        let id: i64 = sqlx::query_scalar(
            "insert into embeds (guild_id, name, message, updated_by, saved_at) values ($1, 'a', '{\"content\": \"hi\"}', 7, now()) returning id",
        )
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        // The two locks of a new schedule, in its order: the message first.
        let mut schedule = st.db.begin().await.unwrap();
        msgrules::lock_message(&mut schedule, g, id, false, None, false)
            .await
            .unwrap();
        let spec = json!({"channels": ["500"], "words": [{"text": "hello"}]});
        let b = serde_json::from_value(json!({"spec": spec, "enabled": false})).unwrap();
        let trigger = tokio::spawn(save(State(st.clone()), s, Path((g, id)), Json(b)));
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        msgrules::server_room(&mut schedule, g).await.unwrap();
        schedule.commit().await.unwrap();
        let _ = trigger.await.unwrap().unwrap();
        for t in ["message_rules", "embeds", "dashboard_audit"] {
            let q = sqlx::AssertSqlSafe(format!("delete from {t} where guild_id = $1"));
            sqlx::query(q).bind(g).execute(&st.db).await.unwrap();
        }
    }

    /// A rule can be switched off while Brim cannot use its channel or role, and not switched on.
    #[tokio::test]
    async fn a_rule_is_switched_off_without_its_channel() {
        // The setup's Discord address answers nothing, so no channel or role can be checked.
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(9_100_000_950_000).await else {
            return;
        };
        let id: i64 = sqlx::query_scalar(
            "insert into embeds (guild_id, name, message, updated_by, saved_at) values ($1, 'a', '{}', 7, now()) returning id",
        )
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        for enabled in [false, true] {
            let spec = json!({"channels": ["500"], "roles": ["9"], "words": [{"text": "hello"}]});
            let b = serde_json::from_value(json!({"spec": spec, "enabled": enabled})).unwrap();
            let r = save(State(st.clone()), s.clone(), Path((g, id)), Json(b)).await;
            assert_eq!(r.is_ok(), !enabled, "trigger");
            let spec = json!({"tz": "UTC", "lines": [{"kind": "daily", "time": "09:00"}]});
            let b = json!({"channel": "500", "spec": spec, "enabled": enabled});
            let b = serde_json::from_value(b).unwrap();
            let r = msgrules::save(State(st.clone()), s.clone(), Path((g, id)), Json(b)).await;
            assert_eq!(r.is_ok(), !enabled, "schedule");
            let channel = if enabled { "501" } else { "500" };
            let b = json!({"channel": channel, "position": 1, "enabled": enabled});
            let b = serde_json::from_value(b).unwrap();
            let r =
                crate::msgsticky::save(State(st.clone()), s.clone(), Path((g, id)), Json(b)).await;
            assert_eq!(r.is_ok(), !enabled, "sticky");
        }
        for t in ["message_rules", "sticky_msgs", "embeds", "dashboard_audit"] {
            let q = sqlx::AssertSqlSafe(format!("delete from {t} where guild_id = $1"));
            sqlx::query(q).bind(g).execute(&st.db).await.unwrap();
        }
    }

    /// A message saved before Brim kept the time of a save has none: a rule that is off saves, and
    /// one that is on asks for a save of the message.
    #[tokio::test]
    async fn a_rule_on_a_message_with_no_save_time_is_not_an_error() {
        let Some((st, _, g)) = crate::api::g3_handler_tests::setup(9_100_000_960_000).await else {
            return;
        };
        let id: i64 = sqlx::query_scalar(
            "insert into embeds (guild_id, name, message, updated_by) values ($1, 'a', '{\"content\": \"hi\"}', 7) returning id",
        )
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        let mut tx = st.db.begin().await.unwrap();
        let version = msgrules::lock_message(&mut tx, g, id, false, None, false)
            .await
            .unwrap();
        let on = msgrules::lock_message(&mut tx, g, id, true, Some(&version), false).await;
        assert!(
            matches!(on, Err(ApiError::BadRequest(ref m)) if m.contains("save it again")),
            "{on:?}"
        );
        tx.rollback().await.unwrap();
        sqlx::query("delete from embeds where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
    }

    /// Each delete route takes only rules of its own kind, and says which kind in the audit line.
    #[tokio::test]
    async fn a_delete_takes_only_its_own_kind_of_rule() {
        let base = 9_100_000_800_000;
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(base).await else {
            return;
        };
        let id: i64 = sqlx::query_scalar(
            "insert into embeds (guild_id, name, message, updated_by) values ($1, 'a', '{}', 7) returning id",
        )
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        let rule: i64 = sqlx::query_scalar(
            "insert into message_rules (embed_id, guild_id, kind, enabled, spec, created_by, updated_by)
             values ($1, $2, 'trigger', false, '{}', 7, 7) returning id",
        )
        .bind(id)
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        sqlx::query(
            "insert into message_rules (embed_id, guild_id, kind, enabled, spec, created_by, updated_by)
             values ($1, $2, 'schedule', false, '{}', 7, 7)",
        )
        .bind(id)
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
        // Viewers read both lists, and do not see which staff account made a rule.
        let triggers = list(State(st.clone()), s.clone(), Path((g, id))).await;
        let times = msgrules::list(State(st.clone()), s.clone(), Path((g, id))).await;
        for rows in [triggers.unwrap().0, times.unwrap().0] {
            assert_eq!(rows.as_array().unwrap().len(), 1);
            assert!(rows[0].get("created_by").is_none(), "{rows}");
        }
        let other = msgrules::delete_rule(&st, &s, (g, id, rule), "schedule").await;
        assert!(matches!(other, Err(ApiError::NotFound)), "{other:?}");
        let _ = delete(State(st.clone()), s, Path((g, id, rule)))
            .await
            .unwrap();
        let line: String =
            sqlx::query_scalar("select text from dashboard_audit where guild_id = $1")
                .bind(g)
                .fetch_one(&st.db)
                .await
                .unwrap();
        assert!(
            line.contains(&format!("deleted a trigger of message #{id}")),
            "{line}"
        );
        for t in ["embeds", "dashboard_audit"] {
            let q = sqlx::AssertSqlSafe(format!("delete from {t} where guild_id = $1"));
            sqlx::query(q).bind(g).execute(&st.db).await.unwrap();
        }
    }
}
