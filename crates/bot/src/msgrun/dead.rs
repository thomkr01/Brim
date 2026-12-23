//! Buttons of saved messages whose target does not exist (`brim_core::msgsend::dead`): Brim greys
//! the button out on the newest copies (the Sent log keeps at most 100 per message; only the last
//! 30 days and the newest 30 are edited). A press on an older copy still gets the private line of
//! its own kind. The dashboard Overview names the message (`crates/dashboard/src/msgdead.rs`).
use crate::app::App;
use brim_core::{
    msgsend::{
        self,
        dead::{dead, KINDS},
        msghook, Fail, Verb,
    },
    msgvars::Ctx,
};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::{sync::Mutex, time::Duration, time::Instant};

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
             and s.guild_id not in (select guild_id from guild_left)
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
pub(super) async fn sweep_one(app: &App) -> Result<bool, Fail> {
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
    let pairs = pairs_after(&app.pool, &after).await?;
    let end = if pairs.len() < PAIRS as usize {
        (i64::MIN, String::new())
    } else {
        pairs.last().cloned().unwrap_or(after.clone())
    };
    let mut before = after;
    for (guild, action) in pairs {
        // No edits while Brim protects the server: the next pass looks again.
        if super::emergency(app, guild).await?.is_some() {
            before = (guild, action);
            continue;
        }
        let config = if action.starts_with("ticket:") {
            sqlx::query_scalar(
                "select config from guild_config where guild_id = $1 order by version desc limit 1",
            )
            .bind(guild)
            .fetch_optional(&app.pool)
            .await?
            .unwrap_or_else(|| json!({}))
        } else {
            json!({})
        };
        if dead(&app.pool, guild, &action, &config).await?
            && grey_copies(app, guild, &action).await?
        {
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
async fn grey_copies(app: &App, guild: i64, action: &str) -> Result<bool, Fail> {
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
    .fetch_all(&app.pool)
    .await?;
    let mut edited = false;
    let mut failed = false;
    for (send, embed, channel, posted, hook, _) in rows {
        // The row lock orders this with a person's edit of the same copy (`embeds::edit_sent`):
        // the copy is read again under it, so neither write undoes the other.
        let mut tx = app.pool.begin().await?;
        let body: Option<Value> = sqlx::query_scalar(
            "select body from message_sends where id = $1 and posted_id is not null for update",
        )
        .bind(send)
        .fetch_optional(&mut *tx)
        .await?;
        let Some(next) = body.and_then(|b| grey(&b, action)) else {
            continue;
        };
        let comps = msgsend::discord_body(&next, &format!("{embed}:{send}"), &Ctx::now())
            ["components"]
            .clone();
        let patch = json!({"components": comps});
        let r = match hook {
            Some(h) => msghook::edit(app, guild, h, posted, patch).await,
            None => {
                msgsend::discord(
                    app,
                    Verb::Patch,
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
    use crate::test_support::T;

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
        let Some(t) = T::new(619).await else { return };
        let g = t.g(1).get() as i64;
        let body = json!({"components": [{"type": 1, "components": [
            {"type": 2, "style": 1, "label": "A", "action": "form:9100001"},
            {"type": 2, "style": 1, "label": "B", "action": "form:9100002"},
            {"type": 2, "style": 1, "label": "C", "action": "form:9100003"}]}]});
        let e: i64 = sqlx::query_scalar(
            "insert into embeds (guild_id, name, message, updated_by) values ($1, 'Pass', $2, 7) returning id",
        )
        .bind(g)
        .bind(&body)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        sqlx::query(
            "insert into message_sends (embed_id, guild_id, channel_id, posted_id, body, sent_by, detail)
             values ($1, $2, 1, 1, $3, 7, '')",
        )
        .bind(e)
        .bind(g)
        .bind(&body)
        .execute(&t.app.pool)
        .await
        .unwrap();
        let mut after = (g - 1, String::new());
        let mut seen = vec![];
        loop {
            let page = pairs_after(&t.app.pool, &after).await.unwrap();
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
            .execute(&t.app.pool)
            .await
            .unwrap();
        t.cleanup().await;
        let mine: Vec<_> = seen.iter().filter(|a| a.starts_with("form:91")).collect();
        assert_eq!(mine, ["form:9100001", "form:9100002", "form:9100003"]);
    }
}
