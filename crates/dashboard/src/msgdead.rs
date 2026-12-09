//! Buttons of saved messages whose target does not exist: a form, giveaway, repeating giveaway or
//! ticket type that is gone. Brim greys the button out on the newest copies (the Sent log keeps
//! at most 100 per message; only the last 30 days and the newest 30 are edited) and the Overview
//! names the message. A press on an older copy still gets the private line of its own kind.
use crate::{embeds::discord, ApiError, AppState};
use brim_antinuke::security::{Check, Severity};
use brim_core::msgvars::Ctx;
use reqwest::Method;
use serde_json::{json, Value};
use sqlx::PgPool;
use std::{collections::HashMap, sync::Mutex, time::Duration, time::Instant};

/// The actions that point at something that can be deleted.
const KINDS: &str = "^(form|giveaway|giveaway_plan|ticket):";
/// Copies edited for one dead target in one call (the runner calls again at once while more remain,
/// so other jobs of the runner are never held for long).
const BATCH: i64 = 60;
/// Newest copies of one message that are greyed out, and how far back they may reach.
const NEWEST: i64 = 30;
const DAYS: i32 = 30;
/// A pass runs at most this often.
const EVERY: Duration = Duration::from_secs(300);
/// Discord allows about 5 edits in 5 seconds in one channel; one edit every 200 ms in all.
const PACE: Duration = Duration::from_millis(200);

/// Whether the target of a button action does not exist (any more) in this server. A form that is
/// closed for now, or a ticket type that is turned off, still exists. `config` is the server's
/// config, read only for ticket types.
pub(crate) async fn dead(
    db: &PgPool,
    guild: i64,
    action: &str,
    config: &Value,
) -> sqlx::Result<bool> {
    let Some((kind, id)) = action.split_once(':') else {
        return Ok(false);
    };
    let sql = match kind {
        "form" => "select not exists(select 1 from forms where id = $1 and guild_id = $2)",
        "giveaway" => "select not exists(select 1 from giveaways where id = $1 and guild_id = $2 and status = 'running')",
        "giveaway_plan" => "select not exists(select 1 from giveaway_plans where id = $1 and guild_id = $2)",
        "ticket" => {
            return Ok(!config["tickets"]["panels"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|p| p["id"] == id))
        }
        _ => return Ok(false),
    };
    let Ok(id) = id.parse::<i64>() else {
        return Ok(true);
    };
    sqlx::query_scalar(sql)
        .bind(id)
        .bind(guild)
        .fetch_one(db)
        .await
}

/// Whether the Overview counts the button as dead. An ended giveaway is not (owner decision
/// 2026-12-09, question 44): its button gets greyed and a press gets a private answer, but
/// nothing is wrong with the message. A deleted giveaway still counts.
async fn counts(db: &PgPool, guild: i64, action: &str, config: &Value) -> sqlx::Result<bool> {
    match action.strip_prefix("giveaway:").map(str::parse::<i64>) {
        Some(Ok(id)) => {
            sqlx::query_scalar(
                "select not exists(select 1 from giveaways where id = $1 and guild_id = $2)",
            )
            .bind(id)
            .bind(guild)
            .fetch_one(db)
            .await
        }
        _ => dead(db, guild, action, config).await,
    }
}

/// What the dead target is, for a sentence.
fn what(action: &str) -> &'static str {
    match action.split_once(':').map_or("", |k| k.0) {
        "form" => "a form",
        "giveaway" => "a deleted giveaway",
        "giveaway_plan" => "a repeating giveaway",
        _ => "a ticket type",
    }
}

/// Overview: saved messages with a button for something that does not exist. Fix opens the
/// message (the row links to it); nothing changes by itself.
pub(crate) async fn overview_check(
    st: &AppState,
    guild: i64,
    config: &Value,
) -> Result<Vec<Check>, ApiError> {
    let rows: Vec<(i64, String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select e.id, e.name, a #>> '{{}}' from embeds e,
           jsonb_path_query(e.message, '$.components[*].components[*].action ? (@ like_regex \"{KINDS}\")') a
         where e.guild_id = $1 order by e.name, e.id limit 500"
    )))
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    let mut known: HashMap<String, bool> = HashMap::new();
    let mut out: Vec<(i64, String, Vec<&'static str>)> = vec![];
    for (id, name, action) in rows {
        let gone = match known.get(&action) {
            Some(g) => *g,
            None => {
                let g = counts(&st.db, guild, &action, config).await?;
                known.insert(action.clone(), g);
                g
            }
        };
        if !gone {
            continue;
        }
        match out.last_mut().filter(|o| o.0 == id) {
            Some(o) => o.2.push(what(&action)),
            None => out.push((id, name, vec![what(&action)])),
        }
    }
    Ok(out
        .into_iter()
        .take(10)
        .map(|(id, name, mut gone)| {
            gone.dedup();
            Check {
                id: format!("message_dead_button_{id}"),
                severity: Severity::Warn,
                title: "A message has a button for something that does not exist",
                detail: format!(
                    "“{name}” has a button for {}. Brim greys the button out on copies sent in the last 30 days, and a press on an older copy gets a short answer.",
                    gone.join(" and ")
                ),
                fix: None,
                steps: brim_antinuke::security::steps("message_dead_button"),
            }
        })
        .collect())
}

/// The body of a copy with every button whose action is in `gone` disabled. `None` when no button
/// changes.
fn grey(body: &Value, gone: &str) -> Option<Value> {
    let mut b = body.clone();
    let mut changed = false;
    for row in b["components"].as_array_mut()? {
        for c in row["components"].as_array_mut()? {
            if c["action"] == gone && c["disabled"] != true {
                c["disabled"] = json!(true);
                changed = true;
            }
        }
    }
    changed.then_some(b)
}

/// Up to `PAIRS` (server, action) pairs of live copies, in order, after `after`.
async fn pairs_after(db: &PgPool, after: &(i64, String)) -> sqlx::Result<Vec<(i64, String)>> {
    sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select guild_id, action from (
           select distinct s.guild_id, a #>> '{{}}' as action from message_sends s,
             jsonb_path_query(s.body, '$.components[*].components[*] ? (@.action like_regex \"{KINDS}\" && !(@.disabled == true)).action') a
           where s.sent_at > now() - make_interval(days => {DAYS}) and s.posted_id is not null
             and s.dm_user is null and s.hook_gone_at is null
         ) t where (guild_id, action) > ($1, $2)
         order by guild_id, action limit {PAIRS}"
    )))
    .bind(after.0)
    .bind(&after.1)
    .fetch_all(db)
    .await
}

static LAST: Mutex<Option<Instant>> = Mutex::new(None);
/// Pairs one pass reads.
const PAIRS: i64 = if cfg!(test) { 2 } else { 1000 };
/// The last pair a pass looked at: the next pass starts after it, and starts over after the end.
static AFTER: Mutex<(i64, String)> = Mutex::new((i64::MIN, String::new()));

/// One pass over the actions of recent copies: every dead target gets its newest copies greyed
/// out, one target and at most `BATCH` copies for each call. A pass starts at most every 5 minutes;
/// while a call still edited copies it returns true so the runner calls again at once.
pub(crate) async fn sweep_one(st: &AppState) -> Result<bool, ApiError> {
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|t| t.elapsed() < EVERY) {
            return Ok(false);
        }
        *last = Some(Instant::now());
    }
    // Pairs come in order and a pass goes on after the last pair of the one before, so a server
    // with more than `PAIRS` live pairs gets all of them checked over several passes.
    let after = AFTER.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let pairs = pairs_after(&st.db, &after).await?;
    let end = if pairs.len() < PAIRS as usize {
        (i64::MIN, String::new())
    } else {
        pairs.last().cloned().unwrap_or(after.clone())
    };
    let mut before = after;
    for (guild, action) in pairs {
        let config = if action.starts_with("ticket:") {
            crate::store::current(&st.db, guild).await?.1
        } else {
            json!({})
        };
        if dead(&st.db, guild, &action, &config).await? && grey_copies(st, guild, &action).await? {
            // The next call looks at this pair again: more copies may remain.
            *AFTER.lock().unwrap_or_else(|e| e.into_inner()) = before;
            *LAST.lock().unwrap_or_else(|e| e.into_inner()) = None;
            return Ok(true);
        }
        before = (guild, action);
    }
    *AFTER.lock().unwrap_or_else(|e| e.into_inner()) = end;
    Ok(false)
}

/// Edits the newest copies of every message that holds `action`: the buttons only, so the text and
/// pictures of a copy stay as they were posted.
/// Returns true when it edited copies and no edit failed, so more may remain.
async fn grey_copies(st: &AppState, guild: i64, action: &str) -> Result<bool, ApiError> {
    #[allow(clippy::type_complexity)]
    let rows: Vec<(i64, i64, i64, i64, Option<i64>, Value)> = sqlx::query_as(
        "select id, embed_id, channel_id, posted_id, webhook_id, body from (
           select s.id, s.embed_id, s.channel_id, s.posted_id, s.webhook_id, s.body,
                  row_number() over (partition by s.embed_id order by s.sent_at desc, s.id desc) rn
           from message_sends s
           where s.guild_id = $1 and s.sent_at > now() - make_interval(days => $4) and s.posted_id is not null
             and s.dm_user is null and s.hook_gone_at is null
         ) t where rn <= $3
           and jsonb_path_exists(body, '$.components[*].components[*] ? (@.action == $a && !(@.disabled == true))', jsonb_build_object('a', $2::text))
         limit $5",
    )
    .bind(guild)
    .bind(action)
    .bind(NEWEST)
    .bind(DAYS)
    .bind(BATCH)
    .fetch_all(&st.db)
    .await?;
    let mut edited = false;
    let mut failed = false;
    for (send, embed, channel, posted, hook, _) in rows {
        // The row lock orders this with a person's edit of the same copy (`embeds::edit_sent`):
        // the copy is read again under it, so neither write undoes the other.
        let mut tx = st.db.begin().await?;
        let body: Option<Value> = sqlx::query_scalar(
            "select body from message_sends where id = $1 and posted_id is not null for update",
        )
        .bind(send)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(next) = body.and_then(|b| grey(&b, action)) else {
            continue;
        };
        let comps = crate::embeds::discord_body(&next, &format!("{embed}:{send}"), &Ctx::now())
            ["components"]
            .clone();
        let patch = json!({"components": comps});
        let r = match hook {
            Some(h) => crate::msghooks::edit(st, guild, h, posted, patch).await,
            None => {
                discord(
                    st,
                    Method::PATCH,
                    &format!("/channels/{channel}/messages/{posted}"),
                    Some(patch),
                )
                .await
            }
        };
        // A copy Brim cannot edit for good (the post is gone) is marked and not tried again. A
        // failed edit (limit, Discord down) leaves the copy as it is, so a later pass tries again.
        match r {
            Ok(Some(_)) => edited = true,
            Ok(None) => {
                sqlx::query("update message_sends set posted_id = null where id = $1")
                    .bind(send)
                    .execute(&mut *tx)
                    .await?;
            }
            Err(e) => {
                tracing::warn!(?e, send, "greying out a dead button failed");
                failed = true;
                continue;
            }
        }
        sqlx::query("update message_sends set body = $1 where id = $2")
            .bind(&next)
            .bind(send)
            .execute(&mut *tx)
            .await?;
        tx.commit().await?;
        tokio::time::sleep(PACE).await;
    }
    Ok(edited && !failed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn greys_only_the_dead_button() {
        let b = json!({"components": [{"type": 1, "components": [
            {"type": 2, "action": "form:5", "label": "A"},
            {"type": 2, "action": "form:6", "label": "B"},
            {"type": 2, "action": "form:5", "label": "C", "disabled": true}]}]});
        let g = grey(&b, "form:5").unwrap();
        let c = &g["components"][0]["components"];
        assert_eq!(c[0]["disabled"], true);
        assert!(c[1]["disabled"].is_null());
        assert!(grey(&g, "form:5").is_none(), "nothing left to grey");
        assert!(grey(&json!({"content": "x"}), "form:5").is_none());
    }

    /// More live pairs than one pass reads: the next pass goes on after the last one, so none starves.
    #[tokio::test]
    async fn a_pass_goes_on_after_the_last_pair() {
        let Some((st, _, g)) = crate::api::g3_handler_tests::setup(9_411_000).await else {
            return;
        };
        let body = json!({"components": [{"type": 1, "components": [
            {"type": 2, "style": 1, "label": "A", "action": "form:9100001"},
            {"type": 2, "style": 1, "label": "B", "action": "form:9100002"},
            {"type": 2, "style": 1, "label": "C", "action": "form:9100003"}]}]});
        let e: i64 = sqlx::query_scalar(
            "insert into embeds (guild_id, name, message, updated_by) values ($1, 'Pass', $2, 7) returning id",
        )
        .bind(g)
        .bind(&body)
        .fetch_one(&st.db)
        .await
        .unwrap();
        sqlx::query(
            "insert into message_sends (embed_id, guild_id, channel_id, posted_id, body, sent_by, detail)
             values ($1, $2, 1, 1, $3, 7, '')",
        )
        .bind(e)
        .bind(g)
        .bind(&body)
        .execute(&st.db)
        .await
        .unwrap();
        let mut after = (g - 1, String::new());
        let mut seen = vec![];
        loop {
            let page = pairs_after(&st.db, &after).await.unwrap();
            seen.extend(page.iter().map(|p| p.1.clone()));
            match page.last() {
                Some(l) if page.len() == PAIRS as usize => after = l.clone(),
                _ => break,
            }
            if seen.len() > 10 {
                break;
            }
        }
        sqlx::query("delete from embeds where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        let mine: Vec<_> = seen.iter().filter(|a| a.starts_with("form:91")).collect();
        assert_eq!(mine, ["form:9100001", "form:9100002", "form:9100003"]);
    }

    #[test]
    fn says_what_is_missing() {
        assert_eq!(what("form:1"), "a form");
        assert_eq!(what("ticket:help"), "a ticket type");
    }

    /// A button for a form that is gone shows in Overview; a form that exists, a closed form and
    /// a ticket type that is off do not.
    #[tokio::test]
    async fn the_overview_names_a_message_with_a_dead_button() {
        let Some((st, _, g)) = crate::api::g3_handler_tests::setup(9_410_000).await else {
            return;
        };
        let body = json!({"components": [{"type": 1, "components": [
            {"type": 2, "style": 1, "label": "A", "action": "form:9000001"},
            {"type": 2, "style": 1, "label": "B", "action": "giveaway:9000002"},
            {"type": 2, "style": 1, "label": "C", "action": "answer"}]}]});
        let e: i64 = sqlx::query_scalar(
            "insert into embeds (guild_id, name, message, updated_by) values ($1, 'Join', $2, 7) returning id",
        )
        .bind(g)
        .bind(&body)
        .fetch_one(&st.db)
        .await
        .unwrap();
        let config = json!({"tickets": {"panels": [{"id": "help"}]}});
        let rows = overview_check(&st, g, &config).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, format!("message_dead_button_{e}"));
        assert!(rows[0].detail.contains("“Join”") && rows[0].detail.contains("a form"));
        assert!(dead(&st.db, g, "ticket:gone", &config).await.unwrap());
        assert!(!dead(&st.db, g, "ticket:help", &config).await.unwrap());
        assert!(!dead(&st.db, g, "rules", &config).await.unwrap());
        sqlx::query("delete from embeds where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
    }
}
