//! Schedule rules: each due rule is claimed once (its next run is stored before the send), so a
//! second bot during an update, or a crash mid-send, never sends one run twice. "Every N
//! messages" is marked due by `msgrules.rs`.
use super::{check_channel, issue, messages_off, saver_may_run, trusted};
use crate::app::App;
use brim_core::{
    msgsched,
    msgsend::{self, Fail, Sender},
};
use chrono::{DateTime, Utc};
use serde_json::Value;

/// A run more than this late (Brim was down) is skipped, not sent (plan 3).
const LATE: i64 = 10 * 60;
/// A "once" run that waits out panic mode, a lockdown or a nuke case is still sent within this.
const ONCE_GRACE: i64 = 60 * 60;

/// A due rule claimed for one run.
struct Due {
    rule: i64,
    guild: i64,
    embed: i64,
    channel: Option<i64>,
    /// Why it runs, for the Sent log: the line that came due.
    why: String,
    /// Seconds late (0 for "every N messages").
    late: i64,
    once: bool,
}

/// Claims and runs one due rule; true when one ran (more may be due).
pub(super) async fn tick(app: &App) -> Result<bool, Fail> {
    let now = Utc::now();
    let mut tx = app.pool.begin().await?;
    #[allow(clippy::type_complexity)]
    let row: Option<(
        i64,
        i64,
        i64,
        Option<i64>,
        Value,
        Option<DateTime<Utc>>,
        bool,
        bool,
        Option<DateTime<Utc>>,
    )> = sqlx::query_as(
        "select id, guild_id, embed_id, channel_id, spec, next_at, due_messages, waiting_once, last_clock
         from message_rules
         where kind = 'schedule' and enabled and (next_at <= now() or due_messages)
           and guild_id not in (select guild_id from guild_left)
         order by next_at nulls first limit 1 for update skip locked",
    )
    .fetch_optional(&mut *tx)
    .await?;
    let Some((rule, guild, embed, channel, spec, at, by_messages, waiting, last_clock)) = row
    else {
        return Ok(false);
    };
    let parsed = msgsched::parse(&spec, now);
    // A clock run is due at `at`; it counts only when on time (or a "once" run waiting out a pause)
    // and at least 15 minutes after the last clock run. A waiting run was counted by its first claim.
    let clock_late = at.map_or(0, |a| (now - a).num_seconds());
    let clock_due = at.is_some_and(|a| a <= now);
    let too_soon = !waiting
        && last_clock.is_some_and(|l| (now - l).num_seconds() < msgsched::MIN_MINUTES * 60 - 30);
    let mut late = clock_late;
    let (next, line) = match &parsed {
        Ok(p) => {
            let line = if clock_due && waiting {
                // The "once" run that waited out panic mode, a lockdown or a nuke case.
                p.lines.iter().find(|l| match l {
                    msgsched::Line::Once(t) => {
                        let t = msgsched::resolve(p.tz, *t);
                        late = (now - t).num_seconds();
                        t <= now && late < ONCE_GRACE
                    }
                    _ => false,
                })
            } else if clock_due {
                let a = at.unwrap_or(now);
                p.lines.iter().find(|l| {
                    msgsched::line_next(p, l, a - chrono::Duration::seconds(1)) == Some(a)
                })
            } else {
                None
            };
            (msgsched::next(p, now), line)
        }
        Err(_) => (None, None),
    };
    let once = matches!(line, Some(msgsched::Line::Once(_)));
    let clock_ok = line.is_some() && !too_soon && (late <= LATE || (once && late <= ONCE_GRACE));
    // What runs: the clock run when it may, else the message count, else nothing (with the reason).
    let (why, skip) = match (&parsed, line) {
        (Err(_), _) => (String::new(), None),
        (Ok(_), Some(l)) if clock_ok => (msgsched::describe(l), None),
        (Ok(p), l) if by_messages => (
            format!("every {} messages", msgsched::messages(p).unwrap_or(0)),
            l.map(|l| skipped(l, too_soon)),
        ),
        (Ok(_), Some(l)) => (String::new(), Some(skipped(l, too_soon))),
        (Ok(_), None) if waiting => (
            String::new(),
            Some("Skipped a run: the pause lasted more than an hour".to_string()),
        ),
        (Ok(_), None) => (String::new(), None),
    };
    let sends = parsed.is_ok() && (clock_ok || by_messages);
    // A "once" run that waits out a pause keeps waiting when the message count comes first.
    let waits_on = parsed.is_ok() && waiting && !clock_due;
    let next = if waits_on { at } else { next };
    // The claim: the next run is stored before this one is sent.
    sqlx::query(
        "update message_rules set next_at = $2, due_messages = false, waiting_once = $4, last_run = now(),
             last_clock = case when $3 then now() else last_clock end
         where id = $1",
    )
    .bind(rule)
    .bind(next)
    .bind(clock_ok)
    .bind(waits_on)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if let Err(e) = parsed {
        return issue(app, guild, rule, &format!("this schedule cannot run: {e}"))
            .await
            .map(|_| true);
    }
    if let Some(text) = &skip {
        issue(app, guild, rule, text).await?;
    }
    if !sends {
        return Ok(true);
    }
    // The claim is stored, so the run is skipped, not kept for later.
    if messages_off(app, guild).await? {
        return issue(
            app,
            guild,
            rule,
            "Skipped a run: the Messages module is off",
        )
        .await
        .map(|_| true);
    }
    // The claim is stored, so an unread level skips this run with the reason; nothing is paused.
    match saver_may_run(app, guild, rule, "schedule").await {
        Ok(true) => {}
        Ok(false) => return Ok(true),
        Err(e) => {
            tracing::warn!(?e, rule, "reading the schedule saver's level failed");
            let text = "Skipped a run: Brim could not read whether the member who last saved this schedule is still an Owner, Extra Owner or Trusted Admin. It asks again at the next run; a one-time schedule needs saving again.";
            return issue(app, guild, rule, text).await.map(|_| true);
        }
    }
    let d = Due {
        rule,
        guild,
        embed,
        channel,
        why,
        once: once && clock_ok,
        late,
    };
    if let Err(e) = run(app, &d).await {
        let text = match &e {
            Fail::Refused(t) => t.clone(),
            _ if d.once && next.is_none() => {
                "the send failed: a one-time schedule needs saving again".into()
            }
            _ => "the send failed: Brim will try again at the next run".into(),
        };
        tracing::warn!(%e, rule, "message schedule send failed");
        issue(app, guild, rule, &text).await?;
    }
    Ok(true)
}

/// The reason a clock run was not sent.
fn skipped(l: &msgsched::Line, too_soon: bool) -> String {
    if too_soon {
        format!(
            "Skipped a run ({}): less than {} minutes after the last run",
            msgsched::describe(l),
            msgsched::MIN_MINUTES
        )
    } else {
        format!(
            "Skipped a run ({}): Brim was offline at that time",
            msgsched::describe(l)
        )
    }
}

/// One run: skipped (with the reason on the rule) when paused or not allowed; else one copy.
async fn run(app: &App, d: &Due) -> Result<(), Fail> {
    if let Some(ch) = d.channel {
        // The channel may have become a log, ticket, verification or appeal channel since the save.
        check_channel(app, d.guild, ch).await?;
    }
    if let Some(why) = super::emergency(app, d.guild).await? {
        // A "once" run waits out the pause for up to an hour; other runs go at their next time.
        if d.once && d.late < ONCE_GRACE {
            sqlx::query(
                "update message_rules set next_at = least(coalesce(next_at, 'infinity'), now() + interval '1 minute'),
                     waiting_once = true where id = $1",
            )
                .bind(d.rule)
                .execute(&app.pool)
                .await?;
            return issue(app, d.guild, d.rule, &format!("Waiting: {why}")).await;
        }
        return issue(
            app,
            d.guild,
            d.rule,
            &format!("Skipped a run ({}): {why}", d.why),
        )
        .await;
    }
    // An older image's save (after a rollback) changed the text without the rights check.
    if !trusted(app, d.guild, d.embed).await? {
        return issue(
            app,
            d.guild,
            d.rule,
            "Skipped a run: the message was changed by an older Brim version. An Owner, Extra Owner or Trusted Admin must save it again",
        )
        .await;
    }
    let r = msgsend::ready(app, d.guild, d.embed, d.channel, false).await?;
    let by = Sender {
        user: 0,
        who: format!("Sent by the schedule “{}”", d.why),
        rule: Some(d.rule),
        answer: None,
        sticky: false,
    };
    match msgsend::send_copy(app, d.guild, d.embed, r, by).await? {
        None => {
            issue(
                app,
                d.guild,
                d.rule,
                &format!(
                    "Skipped a run ({}): more than {} scheduled sends in one minute in this server",
                    d.why,
                    msgsend::SCHEDULE_CAP
                ),
            )
            .await
        }
        Some((_, warning)) => {
            sqlx::query("update message_rules set issue = $2 where id = $1 and guild_id = $3")
                .bind(d.rule)
                .bind(warning)
                .bind(d.guild)
                .execute(&app.pool)
                .await?;
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::T;
    use serde_json::json;

    /// `tick` takes any due rule in the database, not only the caller's. A test that ticks holds this
    /// lock from its first insert to its last check, so no other test's tick claims its rule and
    /// sends it through the wrong mock.
    static TICKING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    async fn rule(t: &T, spec: Value, next: &str, saver: i64) -> (i64, i64, i64) {
        t.server_config(1, t.owner(), json!({})).await;
        let g = t.g(1).get() as i64;
        let ch = g + 4;
        t.set(|m| {
            m.text_channels.insert(ch as u64, (g as u64, false));
        });
        let e: i64 = sqlx::query_scalar(
            "insert into embeds (guild_id, name, message, updated_by, saved_level, saved_at, updated_at)
             values ($1, 'Daily', '{\"content\": \"hi\"}', $2, 4, now(), now()) returning id",
        )
        .bind(g)
        .bind(saver)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        let rid: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "insert into message_rules (embed_id, guild_id, kind, channel_id, spec, next_at, created_by, updated_by)
             values ($1, $2, 'schedule', $3, $4, {next}, $5, $5) returning id"
        )))
        .bind(e)
        .bind(g)
        .bind(ch)
        .bind(&spec)
        .bind(saver)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        (g, ch, rid)
    }

    /// The buttons of a copy work only once its row holds the message id: not after the pauses
    /// for its pictures.
    #[tokio::test]
    async fn a_copy_has_its_message_id_while_its_pictures_load() {
        let Some(t) = T::new(668).await else { return };
        let (g, ch, rid) = rule(&t, json!({}), "now() + interval '1 day'", 7).await;
        let e: i64 = sqlx::query_scalar("select embed_id from message_rules where id = $1")
            .bind(rid)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
        t.set(|m| {
            m.posted_embeds = Some(json!([{"type": "rich", "image": {"url": "https://x/a.png"}}]));
            m.hang = Some("/messages/1".into());
        });
        let ready = msgsend::Ready {
            name: "Daily".into(),
            msg: json!({"content": "hi"}),
            channel: ch,
            ch: json!({"id": ch.to_string(), "type": 0, "guild_id": g.to_string()}),
            pings: json!({"parse": []}),
            webhook: None,
        };
        let by = msgsend::Sender {
            user: 7,
            who: "Sent by a".into(),
            rule: None,
            answer: None,
            sticky: false,
        };
        let read_back = async {
            for _ in 0..1000 {
                if !t.mock.lock().unwrap().hung.is_empty() {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            sqlx::query_scalar::<_, Option<i64>>(
                "select posted_id from message_sends where guild_id = $1",
            )
            .bind(g)
            .fetch_one(&t.app.pool)
            .await
            .unwrap()
        };
        let sent = tokio::select! {
            _ = msgsend::send_copy(&*t.app, g, e, ready, by) => panic!("the read back waits"),
            id = read_back => id,
        };
        assert_eq!(sent, Some(1));
        t.cleanup().await;
    }

    /// Runs `tick` until rule `rid` has moved to a later run (other tests' rules may be due too).
    async fn run_until_moved(t: &T, rid: i64) {
        for _ in 0..50 {
            let next: Option<DateTime<Utc>> =
                sqlx::query_scalar("select next_at from message_rules where id = $1")
                    .bind(rid)
                    .fetch_one(&t.app.pool)
                    .await
                    .unwrap();
            if next.is_some_and(|n| n > Utc::now()) {
                return;
            }
            tick(&t.app).await.unwrap();
        }
    }

    async fn sends(t: &T, rid: i64) -> i64 {
        sqlx::query_scalar("select count(*) from message_sends where rule_id = $1")
            .bind(rid)
            .fetch_one(&t.app.pool)
            .await
            .unwrap()
    }

    /// The runner claims a due rule once, moves it to its next run before it sends, and skips a
    /// run that is too late.
    #[tokio::test]
    async fn a_due_rule_is_claimed_once_and_a_late_run_is_skipped() {
        let _one = TICKING.lock().await;
        let Some(t) = T::new(615).await else { return };
        let spec = json!({"tz": "UTC", "start": 0, "lines": [{"kind": "every", "minutes": 60}]});
        let (_, _, rid) = rule(
            &t,
            spec,
            "date_trunc('hour', now()) - interval '1 hour'",
            t.owner() as i64,
        )
        .await;
        run_until_moved(&t, rid).await;
        let issue: Option<String> =
            sqlx::query_scalar("select issue from message_rules where id = $1")
                .bind(rid)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert!(issue.unwrap_or_default().contains("offline"));
        assert_eq!(sends(&t, rid).await, 0);
        t.cleanup().await;
    }

    /// A run that is due now goes out once, and the next run moves on (the e2e run's schedule
    /// check).
    #[tokio::test]
    async fn a_due_run_sends_one_copy_and_moves_on() {
        let _one = TICKING.lock().await;
        let Some(t) = T::new(616).await else { return };
        let minute = Utc::now().timestamp() / 60 * 60;
        let spec = json!({"tz": "UTC", "start": minute - 900, "lines": [{"kind": "every", "minutes": 15}]});
        let (_, ch, rid) = rule(
            &t,
            spec,
            &format!("to_timestamp({minute})"),
            t.owner() as i64,
        )
        .await;
        run_until_moved(&t, rid).await;
        assert_eq!(sends(&t, rid).await, 1);
        let next: DateTime<Utc> =
            sqlx::query_scalar("select next_at from message_rules where id = $1")
                .bind(rid)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert!(next > Utc::now() + chrono::Duration::minutes(10));
        assert_eq!(t.calls(&format!("POST /channels/{ch}/messages")), 1);
        t.cleanup().await;
    }

    /// security review: a rule whose last saver lost the level is paused once, with the reason; a
    /// save by an Owner turns it on again.
    #[tokio::test]
    async fn a_rule_of_a_removed_saver_is_paused_until_saved_again() {
        let Some(t) = T::new(617).await else { return };
        let (g, _, rid) = rule(&t, json!({}), "null", 9).await;
        assert!(!super::super::saver_may_run(&t.app, g, rid, "trigger")
            .await
            .unwrap());
        let (on, issue): (bool, Option<String>) =
            sqlx::query_as("select enabled, issue from message_rules where id = $1")
                .bind(rid)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert!(!on);
        assert!(issue
            .unwrap()
            .starts_with("Paused: the member who last saved this trigger (user id 9)"));
        // Confirmed by the owner: it runs.
        sqlx::query(
            "update message_rules set enabled = true, issue = null, updated_by = $2 where id = $1",
        )
        .bind(rid)
        .bind(t.owner() as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
        assert!(super::super::saver_may_run(&t.app, g, rid, "trigger")
            .await
            .unwrap());
        t.cleanup().await;
    }

    /// A "once" run that waited out a pause goes out, though the claim that made it wait was less
    /// than 15 minutes ago.
    #[tokio::test]
    async fn a_waiting_once_run_is_sent_after_a_short_pause() {
        let _one = TICKING.lock().await;
        let Some(t) = T::new(521).await else { return };
        let at = Utc::now() - chrono::Duration::minutes(2);
        let (date, time) = (
            at.format("%Y-%m-%d").to_string(),
            at.format("%H:%M").to_string(),
        );
        let line = json!({"kind": "once", "date": date, "time": time});
        let spec = json!({"tz": "UTC", "start": 0, "lines": [line]});
        let (_, _, rid) = rule(&t, spec, "now()", t.owner() as i64).await;
        sqlx::query(
            "update message_rules set waiting_once = true, last_clock = now() - interval '1 minute' where id = $1",
        )
        .bind(rid)
        .execute(&t.app.pool)
        .await
        .unwrap();
        for _ in 0..50 {
            if !tick(&t.app).await.unwrap() {
                break;
            }
        }
        assert_eq!(sends(&t, rid).await, 1);
        t.cleanup().await;
    }

    /// The message count fills while a "once" run waits out a pause: it goes on waiting.
    #[tokio::test]
    async fn a_message_run_keeps_a_waiting_once_run() {
        let _one = TICKING.lock().await;
        let Some(t) = T::new(814).await else { return };
        let at = Utc::now() - chrono::Duration::minutes(2);
        let (date, time) = (
            at.format("%Y-%m-%d").to_string(),
            at.format("%H:%M").to_string(),
        );
        let lines = json!([{"kind": "once", "date": date, "time": time},
            {"kind": "messages", "n": 50}]);
        let spec = json!({"tz": "UTC", "start": 0, "lines": lines});
        let soon = "now() + interval '1 minute'";
        let (_, _, rid) = rule(&t, spec, soon, t.owner() as i64).await;
        sqlx::query(
            "update message_rules set waiting_once = true, due_messages = true where id = $1",
        )
        .bind(rid)
        .execute(&t.app.pool)
        .await
        .unwrap();
        for _ in 0..50 {
            if !tick(&t.app).await.unwrap() {
                break;
            }
        }
        assert_eq!(sends(&t, rid).await, 1, "the message run");
        let waits: bool = sqlx::query_scalar(
            "select waiting_once and next_at > now() and not due_messages from message_rules where id = $1",
        )
        .bind(rid)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        assert!(waits);
        t.cleanup().await;
    }

    /// A one-time run that failed has no next run, so the card does not promise one.
    #[tokio::test]
    async fn a_failed_one_time_run_asks_for_a_new_save() {
        let _one = TICKING.lock().await;
        let Some(t) = T::new(38).await else { return };
        let minute = Utc::now().timestamp() / 60 * 60;
        let at = DateTime::from_timestamp(minute, 0).unwrap();
        let (date, time) = (
            at.format("%Y-%m-%d").to_string(),
            at.format("%H:%M").to_string(),
        );
        let line = json!({"kind": "once", "date": date, "time": time});
        let spec = json!({"tz": "UTC", "start": 0, "lines": [line]});
        let next = format!("to_timestamp({minute})");
        let (_, ch, rid) = rule(&t, spec, &next, t.owner() as i64).await;
        t.set(|m| m.fail_at = Some(format!("POST /channels/{ch}/messages")));
        for _ in 0..50 {
            if !tick(&t.app).await.unwrap() {
                break;
            }
        }
        let issue: Option<String> =
            sqlx::query_scalar("select issue from message_rules where id = $1")
                .bind(rid)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert_eq!(
            issue.as_deref(),
            Some("the send failed: a one-time schedule needs saving again")
        );
        t.cleanup().await;
    }
}
