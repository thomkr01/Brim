//! `/mydata show` and `/mydata delete` in a DM with the bot: a person asks to see or delete what
//! Brim stores about them (security review, owner decision 2026-11-17). The bot owner approves or
//! denies it on the dashboard, which queues a `data_request` job; the bot does it and DMs the person.
use anyhow::{Context, Result};
use brim_core::persondata::{self, PLACES};
use serde_json::{json, Map, Value};
use twilight_model::{
    application::{
        command::{Command, CommandType},
        interaction::{application_command::CommandData, Interaction, InteractionContextType},
    },
    http::attachment::Attachment,
    id::Id,
};
use twilight_util::builder::command::{CommandBuilder, SubCommandBuilder};

use crate::app::App;

pub const KIND: &str = "data_request";

pub fn definition() -> Command {
    CommandBuilder::new(
        "mydata",
        "Ask to see or delete what Brim stores about you",
        CommandType::ChatInput,
    )
    .contexts([InteractionContextType::BotDm])
    .option(SubCommandBuilder::new(
        "show",
        "Get a file with what Brim stores about you",
    ))
    .option(SubCommandBuilder::new(
        "delete",
        "Ask Brim to delete what it stores about you",
    ))
    .build()
}

/// Stores the request; at most one open request of each kind, and one new one a day.
pub async fn command(app: &App, i: &Interaction, data: &CommandData) -> Result<String> {
    if i.guild_id.is_some() {
        return Ok("Use this in a DM with Brim.".into());
    }
    let user = i.author().context("no user on the interaction")?;
    let kind = match data.options.first().map(|o| o.name.as_str()) {
        Some("show") => "show",
        Some("delete") => "delete",
        _ => return Ok("Pick show or delete.".into()),
    };
    use brim_core::datareq::{ask, owner_notice, Asked, ALREADY};
    if ask(&app.pool, user.id.get() as i64, &user.name, kind, None).await? == Asked::Already {
        return Ok(format!("{ALREADY} You get a DM when it is done."));
    }
    // A new request: the bot owner hears of it at once. It belongs to no server, so the DM is the
    // notice; the line goes to the bot's own log.
    tracing::info!(user = user.id.get(), kind, "data request received");
    if let Some(owner) = app.bot_owner {
        let who = brim_core::people::gone(&user.name, user.id);
        let text = owner_notice(&who, kind, "with /mydata");
        crate::reply::dm_msg(app, None, owner, "dm.security", &[("text", &text)], &[]).await;
    }
    Ok(match kind {
        "show" => "Brim DMs you a file with what it stores about you now.",
        _ => "Brim deletes what it stores about you as a member now, and DMs you what was deleted and what is kept.",
    }
    .into())
}

/// `data_request` {id, by}: runs only while `by` is still the bot owner (security review).
pub async fn run_job(app: &App, p: &Value) -> Result<()> {
    let id = p["id"].as_i64().context("job payload has no id")?;
    let by = p["by"].as_str().and_then(|b| b.parse::<u64>().ok());
    let row: Option<(i64, String, String)> = sqlx::query_as(
        "SELECT user_id, kind, status FROM data_requests WHERE id = $1 AND status IN ('approved', 'denied') AND done_at IS NULL",
    )
    .bind(id)
    .fetch_optional(&app.pool)
    .await?;
    let Some((user, kind, status)) = row else {
        return Ok(()); // done already (a retried job)
    };
    // A request is the person's own decision (`by` is the person). An older request answered on
    // the dashboard needs the bot owner: an unknown bot owner (the startup lookup failed) never becomes known in this run, and
    // an error would only retry until the job is dropped, so the request goes back to pending.
    let own = by == Some(user as u64);
    if !own && (by.is_none() || app.bot_owner.map(|o| o.get()) != by) {
        tracing::warn!(
            id,
            ?by,
            "dropped a data request job: its asker is not the bot owner, or the bot owner is unknown"
        );
        reopen(&app.pool, id).await?;
        return Ok(());
    }
    let uid = Id::new(user as u64);
    let what = if kind == "show" { "see" } else { "delete" };
    let (text, file, result) = match (status.as_str(), kind.as_str()) {
        ("denied", _) => (
            format!("The bot owner declined your request to {what} your data. You can ask again in a day with `/mydata`, or reach the bot owner through the bot's support link."),
            None,
            Value::Null,
        ),
        (_, "show") => {
            let data = collect(&app.pool, user).await?;
            let counts = counts_of(&data);
            let bytes = serde_json::to_vec_pretty(&data)?;
            let file = Attachment::from_bytes("brim-your-data.json".into(), bytes, 0);
            (
                "Here is what Brim stores about you, one list per table. Staff members' and reporters' ids, report reasons and the text of staff notes are left out. Log files are deleted after 24 hours, so they are not in it.".into(),
                Some(file),
                counts,
            )
        }
        _ => {
            let counts = erase(&app.pool, user).await?;
            // Their dashboard logins and 2FA go too, but not the 2FA of a bot owner who approved
            // it for someone else, and not the web page's login until it has shown the result.
            let keep = by.filter(|b| *b != user as u64).map(|b| b as i64);
            sqlx::query("SELECT forget_logins($1, $2, $3)")
                .bind(user)
                .bind(keep)
                .bind(p["sid"].as_str())
                .execute(&app.pool)
                .await?;
            (
                format!("{} {}", brim_core::datareq::DELETED, brim_core::datareq::STILL_A_MEMBER),
                None,
                counts,
            )
        }
    };
    // Recorded before the DM: a retry must not delete again or send a second file.
    sqlx::query("UPDATE data_requests SET status = CASE WHEN status = 'approved' THEN 'done' ELSE status END, done_at = now(), result = $2 WHERE id = $1")
        .bind(id)
        .bind(&result)
        .execute(&app.pool)
        .await?;
    let sent = async {
        let ch = app
            .http
            .create_private_channel(uid)
            .await?
            .model()
            .await?
            .id;
        let (above, embeds) = crate::reply::frame(app, "dm.data_request", &text).await;
        let msg = app.http.create_message(ch).content(&above).embeds(&embeds);
        match &file {
            Some(f) => msg.attachments(std::slice::from_ref(f)).await?,
            None => msg.await?,
        };
        anyhow::Ok(())
    };
    if let Err(e) = sent.await {
        tracing::info!(?e, user, "data request: DM not sent");
        if file.is_some() {
            sqlx::query("UPDATE data_requests SET status = 'failed' WHERE id = $1")
                .bind(id)
                .execute(&app.pool)
                .await?;
        }
    }
    Ok(())
}

/// An approved or denied request without a job blocks a new `/mydata`. The person's own request
/// ends as failed, so they can ask again at once; an older one the bot owner answered goes back
/// to pending, so the bot owner can answer it again.
async fn reopen(pool: &sqlx::PgPool, id: i64) -> Result<()> {
    sqlx::query("UPDATE data_requests SET status = CASE WHEN decided_by = user_id THEN 'failed' ELSE 'pending' END,
                    done_at = CASE WHEN decided_by = user_id THEN now() END,
                    decided_by = CASE WHEN decided_by = user_id THEN decided_by END,
                    decided_at = CASE WHEN decided_by = user_id THEN decided_at END
                  WHERE id = $1 AND status IN ('approved', 'denied') AND done_at IS NULL")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// The scheduler gave up on a `data_request` job (it failed every try).
pub async fn gave_up(app: &App, job: &brim_core::jobs::Job) {
    let Some(id) = job.payload["id"].as_i64() else {
        return;
    };
    if let Err(e) = reopen(&app.pool, id).await {
        tracing::warn!(
            ?e,
            id,
            "data request: could not reopen after the job gave up"
        );
    }
}

use brim_core::datareq::{collect, counts_of};

/// Deletes in one transaction and returns {table.column: rows deleted}.
pub(crate) async fn erase(pool: &sqlx::PgPool, user: i64) -> Result<Value> {
    let mut tx = pool.begin().await?;
    let mut out = Map::new();
    for p in PLACES {
        let Some(sql) = persondata::delete_sql(p) else {
            continue;
        };
        let n = sqlx::query(sqlx::AssertSqlSafe(sql))
            .bind(user)
            .execute(&mut *tx)
            .await?
            .rows_affected();
        if n > 0 {
            out.insert(format!("{}.{}", p.table, p.col), json!(n));
        }
    }
    // The staff roles of the lists the person left come off them now, not at their next update.
    let left: Vec<i64> = sqlx::query_scalar("SELECT guild_id FROM permit_strip WHERE user_id = $1")
        .bind(user)
        .fetch_all(&mut *tx)
        .await?;
    let now = crate::app::now_secs();
    for guild in left {
        brim_core::jobs::enqueue_once(&mut *tx, guild, "permit_sync", now).await?;
    }
    for q in persondata::ANONYMIZE {
        sqlx::query(*q).bind(user).execute(&mut *tx).await?;
    }
    // What blocks them stays, under a stand-in instead of their ID.
    let n = persondata::hash_person(&mut tx, user).await?;
    if n > 0 {
        out.insert("kept as a code (blocks)".into(), json!(n));
    }
    let n = sqlx::query(persondata::SCRUB_CONFIG_HISTORY)
        .bind(format!("\"{user}\""))
        .execute(&mut *tx)
        .await?
        .rows_affected();
    if n > 0 {
        out.insert("guild_config (older versions)".into(), json!(n));
    }
    tx.commit().await?;
    Ok(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `sweep_kept` covers every server, so two tests sweeping at once lock each other's rows
    /// (deadlock in CI); the tests that sweep take turns.
    static SWEEP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// The staff role of a deleted person comes off them at once.
    #[tokio::test]
    async fn a_delete_of_a_staff_member_queues_the_permit_sync() {
        let Some(t) = crate::test_support::T::new(755).await else {
            return;
        };
        let (g, user) = (t.g(0).get() as i64, t.base as i64 + 5);
        t.exec("DELETE FROM scheduled_jobs WHERE guild_id = $1")
            .await;
        sqlx::query("INSERT INTO trusted_admins (guild_id, user_id) VALUES ($1, $2)")
            .bind(g)
            .bind(user)
            .execute(&t.app.pool)
            .await
            .unwrap();
        erase(&t.app.pool, user).await.unwrap();
        assert_eq!(t.take("permit_sync").await.len(), 1);
        t.cleanup().await;
    }

    /// Every listed table and column exists, and a delete leaves the kept places and others' rows.
    #[tokio::test]
    async fn show_and_erase_cover_the_list() {
        let Some(t) = crate::test_support::T::new(108).await else {
            return;
        };
        let (g, pool) = (t.g(0).get() as i64, &t.app.pool);
        let (me, other) = (t.base as i64 + 5, t.base as i64 + 6);
        for (u, case) in [(me, 1), (other, 2)] {
            sqlx::query("INSERT INTO cases (guild_id, case_no, kind, user_id, mod_id, reason) VALUES ($1, $2, 'warn', $3, $4, 'r')")
                .bind(g)
                .bind(case)
                .bind(u)
                .bind(other)
                .execute(pool)
                .await
                .unwrap();
        }
        sqlx::query(
            "INSERT INTO report_blacklist (guild_id, user_id, added_by) VALUES ($1, $2, $3)",
        )
        .bind(g)
        .bind(me)
        .bind(other)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO guild_config (guild_id, version, config) VALUES ($1, 1, $2), ($1, 2, '{}')")
            .bind(g)
            .bind(json!({"tickets": {"blocked": [me.to_string()]}}))
            .execute(pool)
            .await
            .unwrap();
        // The person's newest case stays without their name: its proofs (their message) and its
        // history (old reasons) go. Another member's proof stays.
        sqlx::query("INSERT INTO cases (guild_id, case_no, kind, user_id, mod_id, reason) VALUES ($1, 3, 'ban', $2, $3, 'r')")
            .bind(g)
            .bind(me)
            .bind(other)
            .execute(pool)
            .await
            .unwrap();
        sqlx::query(
            "WITH p AS (INSERT INTO case_proofs (guild_id, case_no, kind, body, added_by, verified)
                        VALUES ($1, 1, 'text', 'mine', 1, true), ($1, 3, 'text', 'mine', 1, true), ($1, 2, 'text', 'theirs', 1, true))
             INSERT INTO case_edits (guild_id, case_no, field, old_value, new_value, editor_id)
             VALUES ($1, 3, 'reason', 'said by me', 'r', 1), ($1, 2, 'reason', 'x', 'r', 1)",
        )
        .bind(g)
        .execute(pool)
        .await
        .unwrap();
        // The stored name and avatar (avatar and name change logs): shown, then deleted.
        sqlx::query(
            "INSERT INTO profile_snapshot (guild_id, user_id, username, avatar_hash) VALUES ($1, $2, 'me', 'h'), ($1, $3, 'other', NULL)
             ON CONFLICT DO NOTHING",
        )
        .bind(g)
        .bind(me)
        .bind(other)
        .execute(pool)
        .await
        .unwrap();
        // A message they posted with /tag, one of staff, and a nuke that quarantined them.
        sqlx::query(
            "WITH e AS (INSERT INTO embeds (guild_id, name, updated_by, message) VALUES ($1, 'Rules', 1, '{}') RETURNING id)
             INSERT INTO message_sends (embed_id, guild_id, channel_id, body, sent_by, detail)
             SELECT id, $1, 1, '{}'::jsonb, x.u, x.d FROM e, (VALUES
                 ($2::bigint, 'Sent by me with /tag rules'), ($3::bigint, 'Sent by other with /tag rules')) x (u, d)",
        )
        .bind(g)
        .bind(me)
        .bind(other)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO nuke_incidents (guild_id, case_id, data) VALUES ($1, 'c', $2)")
            .bind(g)
            .bind(json!({"quarantined": [me, other], "fragments": {me.to_string(): 2}}))
            .execute(pool)
            .await
            .unwrap();
        let data = collect(pool, me).await.unwrap();
        assert_eq!(data["profile_snapshot.user_id"][0]["username"], "me");
        let case = &data["cases.user_id"][0];
        assert_eq!(case["reason"], "r");
        assert!(case.get("mod_id").is_none(), "staff ids are left out");
        assert!(data["report_blacklist.user_id"][0]
            .get("added_by")
            .is_none());
        let done = erase(pool, me).await.unwrap();
        assert_eq!(done["cases.user_id"], 1);
        assert_eq!(done["profile_snapshot.user_id"], 1);
        let names: Vec<String> =
            sqlx::query_scalar("SELECT username FROM profile_snapshot WHERE guild_id = $1")
                .bind(g)
                .fetch_all(pool)
                .await
                .unwrap();
        assert_eq!(names, ["other"], "another member's stored name stays");
        assert_eq!(done["guild_config (older versions)"], 1);
        let left: Vec<i64> =
            sqlx::query_scalar("SELECT user_id FROM cases WHERE guild_id = $1 ORDER BY case_no")
                .bind(g)
                .fetch_all(pool)
                .await
                .unwrap();
        assert_eq!(left, [other, 0]);
        let proofs: Vec<(i32, String)> = sqlx::query_as(
            "SELECT case_no, body FROM case_proofs WHERE guild_id = $1
             UNION ALL SELECT case_no, old_value FROM case_edits WHERE guild_id = $1 ORDER BY 2",
        )
        .bind(g)
        .fetch_all(pool)
        .await
        .unwrap();
        assert_eq!(proofs, [(2, "theirs".into()), (2, "x".into())]);
        let kept: i64 =
            sqlx::query_scalar("SELECT count(*) FROM report_blacklist WHERE guild_id = $1")
                .bind(g)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(kept, 1, "blacklists are kept");
        let old: Value = sqlx::query_scalar(
            "SELECT config FROM guild_config WHERE guild_id = $1 AND version = 1",
        )
        .bind(g)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(old["tickets"]["blocked"][0], "0");
        let sent: Vec<(i64, String)> = sqlx::query_as(
            "SELECT sent_by, detail FROM message_sends WHERE guild_id = $1 ORDER BY sent_by",
        )
        .bind(g)
        .fetch_all(pool)
        .await
        .unwrap();
        assert_eq!(
            sent,
            [
                (0, "Sent with /tag rules".to_string()),
                (other, "Sent by other with /tag rules".to_string())
            ]
        );
        let nuke: Value = sqlx::query_scalar("SELECT data FROM nuke_incidents WHERE guild_id = $1")
            .bind(g)
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(
            nuke,
            json!({"quarantined": [0, other], "fragments": {"0": 2}})
        );
        for q in [
            "DELETE FROM embeds WHERE guild_id = $1",
            "DELETE FROM nuke_incidents WHERE guild_id = $1",
            "DELETE FROM cases WHERE guild_id = $1",
            "DELETE FROM report_blacklist WHERE guild_id = $1",
            "DELETE FROM guild_config WHERE guild_id = $1",
            "DELETE FROM profile_snapshot WHERE guild_id = $1",
        ] {
            sqlx::query(q).bind(g).execute(pool).await.unwrap();
        }
    }

    /// A warn that still counts stays the member's through a delete, and goes once it has ended.
    #[tokio::test]
    async fn a_delete_keeps_a_warn_that_counts_until_it_ends() {
        let _turn = SWEEP.lock().await;
        let Some(t) = crate::test_support::T::new(978).await else {
            return;
        };
        let (g, pool) = (t.g(0).get() as i64, &t.app.pool);
        let (me, other) = (t.base as i64 + 5, t.base as i64 + 6);
        let run = |sql: &'static str| sqlx::query(sql).bind(g).bind(me).bind(other).execute(pool);
        // An ended warn (1), a warn that counts (3), and a newer case after it.
        run("INSERT INTO cases (guild_id, case_no, kind, user_id, mod_id, points, expires_at) VALUES ($1, 1, 'warn', $2, $3, 1, NULL), ($1, 2, 'kick', $3, $3, 0, NULL), ($1, 3, 'warn', $2, $3, 2, now() + interval '1 day'), ($1, 4, 'kick', $3, $3, 0, NULL)").await.unwrap();
        let cases = || async {
            let q = "SELECT case_no, user_id FROM cases WHERE guild_id = $1 ORDER BY case_no";
            let r: Vec<(i32, i64)> = sqlx::query_as(q).bind(g).fetch_all(pool).await.unwrap();
            r
        };
        let points = || brim_core::cases::warn_points(pool, g, me);
        let sweep = || brim_core::persondata::sweep_kept(pool);
        erase(pool, me).await.unwrap();
        assert_eq!(cases().await, [(2, other), (3, me), (4, other)]);
        assert_eq!(points().await.unwrap(), 2);
        // The request is done: the warn stays while it counts; a case made later is new data.
        run("INSERT INTO data_requests (user_id, username, kind, status, done_at) VALUES ($2, 'm', 'delete', 'done', now())").await.unwrap();
        sweep().await.unwrap();
        assert_eq!(points().await.unwrap(), 2);
        run("INSERT INTO cases (guild_id, case_no, kind, user_id, mod_id) VALUES ($1, 5, 'kick', $2, $3)").await.unwrap();
        run("UPDATE cases SET expires_at = now() - interval '1 second' WHERE guild_id = $1 AND case_no = 3").await.unwrap();
        sweep().await.unwrap();
        assert_eq!(cases().await, [(2, other), (4, other), (5, me)]);
        run("DELETE FROM cases WHERE guild_id = $1").await.unwrap();
        run("DELETE FROM data_requests WHERE user_id = $2")
            .await
            .unwrap();
    }

    /// A delete takes open reports and appeals at once and takes the member out of an open
    /// ticket; a report made after the request is new data and stays.
    #[tokio::test]
    async fn a_delete_takes_open_items_at_once() {
        let _turn = SWEEP.lock().await;
        let Some(t) = crate::test_support::T::new(979).await else {
            return;
        };
        let (g, pool) = (t.g(0).get() as i64, &t.app.pool);
        let (me, other) = (t.base as i64 + 5, t.base as i64 + 6);
        let run = |sql: &'static str| sqlx::query(sql).bind(g).bind(me).bind(other).execute(pool);
        let count = || async {
            let q = "SELECT (SELECT count(*) FROM reports WHERE guild_id = $1),
                            (SELECT count(*) FROM appeals WHERE guild_id = $1),
                            (SELECT count(*) FROM tickets WHERE guild_id = $1 AND user_id = $2),
                            (SELECT count(*) FROM tickets WHERE guild_id = $1 AND user_id = 0)";
            let r: (i64, i64, i64, i64) = sqlx::query_as(q)
                .bind(g)
                .bind(me)
                .fetch_one(pool)
                .await
                .unwrap();
            r
        };
        for sql in [
            // Open: a report about them (message 1), one by them (2), an appeal, a ticket.
            "INSERT INTO reports (guild_id, reporter_id, target_id, channel_id, message_id, content) VALUES ($1, $3, $2, 1, 1, 'x'), ($1, $2, $3, 1, 2, 'x')",
            "INSERT INTO appeals (guild_id, user_id, username, kind, answers) VALUES ($1, $2, 'u', 'ban', '[]')",
            "INSERT INTO tickets (guild_id, number, user_id, channel_id) VALUES ($1, 1, $2, $1 + 1), ($1, 2, $3, $1 + 2)",
        ] {
            run(sql).await.unwrap();
        }
        erase(pool, me).await.unwrap();
        assert_eq!(count().await, (0, 0, 0, 1), "open items go at once");
        run("INSERT INTO data_requests (user_id, username, kind, status, done_at) VALUES ($2, 'm', 'delete', 'done', now())").await.unwrap();
        run("INSERT INTO reports (guild_id, reporter_id, target_id, channel_id, message_id, content, status) VALUES ($1, $3, $2, 1, 3, 'x', 'dismissed')").await.unwrap();
        brim_core::persondata::sweep_kept(pool).await.unwrap();
        assert_eq!(count().await, (1, 0, 0, 1), "a report made later stays");
        for sql in [
            "DELETE FROM reports WHERE guild_id = $1",
            "DELETE FROM tickets WHERE guild_id = $1",
            "DELETE FROM data_requests WHERE user_id = $2",
        ] {
            run(sql).await.unwrap();
        }
    }

    #[tokio::test]
    async fn a_second_member_with_an_open_ticket_can_delete_too() {
        let _turn = SWEEP.lock().await;
        let Some(t) = crate::test_support::T::new(667).await else {
            return;
        };
        let (g, pool) = (t.g(0).get() as i64, &t.app.pool);
        let (me, other) = (t.base as i64 + 5, t.base as i64 + 6);
        // A DM ticket and a panel ticket each.
        t.exec(
            "INSERT INTO tickets (guild_id, number, user_id, channel_id, source, panel) VALUES
            ($1, 1, $1 * 10 + 1, $1 + 1, 'dm', NULL), ($1, 2, $1 * 10 + 2, $1 + 2, 'dm', NULL),
            ($1, 3, $1 * 10 + 1, $1 + 3, 'panel', 'p'), ($1, 4, $1 * 10 + 2, $1 + 4, 'panel', 'p')",
        )
        .await;
        sqlx::query("UPDATE tickets SET user_id = CASE WHEN number IN (1, 3) THEN $2 ELSE $3 END WHERE guild_id = $1")
            .bind(g)
            .bind(me)
            .bind(other)
            .execute(pool)
            .await
            .unwrap();
        erase(pool, me).await.unwrap();
        erase(pool, other).await.unwrap();
        let gone = "SELECT count(*) FROM tickets WHERE guild_id = $1 AND user_id = 0";
        assert_eq!(t.count(gone).await, 4);
        t.exec("DELETE FROM tickets WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    /// The whole path of an approved delete: the bot owner's approved request runs as the job,
    /// the file lists every row first, and after the job none of the member's rows is left. What
    /// they did in their own ticket goes with them, also from the newest ticket, which stays.
    #[tokio::test]
    async fn an_approved_delete_leaves_nothing_of_the_member() {
        let _turn = SWEEP.lock().await;
        let Some(t) = crate::test_support::T::new(915).await else {
            return;
        };
        let (g, pool) = (t.g(0).get() as i64, &t.app.pool);
        let (me, other) = (t.base as i64 + 5, t.base as i64 + 6);
        let run = |sql: &'static str| sqlx::query(sql).bind(g).bind(me).bind(other).execute(pool);
        for sql in [
            "INSERT INTO verify_ips (guild_id, ip_hash, user_id) VALUES ($1, '\\x01', $2), ($1, '\\x01', $3)",
            "INSERT INTO verify_timeouts (guild_id, user_id) VALUES ($1, $2)",
            "INSERT INTO member_roles (guild_id, user_id, roles, joined_at) VALUES ($1, $2, '{1}', now())",
            "INSERT INTO automod_strikes (guild_id, user_id, strikes, last_strike_ms, last_cap_duration_ms, cap_end_ms) VALUES ($1, $2, 1, 1, 1, 1)",
            "INSERT INTO profile_snapshot (guild_id, user_id, username) VALUES ($1, $2, 'me')",
            // Ticket 1: the other member's, open, claimed by me as staff. Ticket 2: mine, closed, the newest.
            "INSERT INTO tickets (guild_id, number, user_id, channel_id) VALUES ($1, 1, $3, $1 + 1)",
            "INSERT INTO tickets (guild_id, number, user_id, channel_id, closed_at) VALUES ($1, 2, $2, $1 + 2, now())",
            "INSERT INTO ticket_events (guild_id, number, actor_id, action) VALUES ($1, 1, $2, 'claimed'), ($1, 2, $2, 'opened'), ($1, 2, $2, 'closed')",
        ] {
            run(sql).await.unwrap();
        }
        let file = collect(pool, me).await.unwrap();
        for key in [
            "verify_ips.user_id",
            "verify_timeouts.user_id",
            "member_roles.user_id",
            "automod_strikes.user_id",
            "profile_snapshot.user_id",
            "tickets.user_id",
        ] {
            assert_eq!(
                file[key].as_array().map(Vec::len),
                Some(1),
                "{key} in the file"
            );
        }
        assert_eq!(
            file["ticket_events.actor_id"].as_array().map(Vec::len),
            Some(2),
            "only the events of their own ticket are theirs"
        );
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO data_requests (user_id, username, kind, status, decided_by, decided_at)
             VALUES ($1, 'me', 'delete', 'approved', $2, now()) RETURNING id",
        )
        .bind(me)
        .bind(crate::test_support::BOT_OWNER as i64)
        .fetch_one(pool)
        .await
        .unwrap();
        let by = crate::test_support::BOT_OWNER.to_string();
        run_job(&t.app, &json!({"id": id, "by": by})).await.unwrap();
        let status: String = sqlx::query_scalar("SELECT status FROM data_requests WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(status, "done");
        assert_eq!(
            collect(pool, me).await.unwrap(),
            json!({}),
            "nothing of them is left"
        );
        let staff: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM ticket_events WHERE guild_id = $1 AND actor_id = $2",
        )
        .bind(g)
        .bind(me)
        .fetch_one(pool)
        .await
        .unwrap();
        assert_eq!(staff, 1, "their staff action in another ticket stays");
        let newest: i64 =
            sqlx::query_scalar("SELECT user_id FROM tickets WHERE guild_id = $1 AND number = 2")
                .bind(g)
                .fetch_one(pool)
                .await
                .unwrap();
        assert_eq!(newest, 0, "the newest ticket stays without them");
        // The rule also holds for a deletion that runs only the anonymize step (the done-request
        // sweep, or an older image): the trigger takes the member's events, not staff's.
        run("INSERT INTO tickets (guild_id, number, user_id, channel_id, closed_at) VALUES ($1, 3, $3, $1 + 3, now())").await.unwrap();
        run("INSERT INTO ticket_events (guild_id, number, actor_id, action) VALUES ($1, 3, $3, 'opened'), ($1, 3, $2, 'claimed')").await.unwrap();
        run("UPDATE tickets SET user_id = 0 WHERE guild_id = $1 AND number = 3")
            .await
            .unwrap();
        let left: Vec<i64> = sqlx::query_scalar(
            "SELECT actor_id FROM ticket_events WHERE guild_id = $1 AND number = 3",
        )
        .bind(g)
        .fetch_all(pool)
        .await
        .unwrap();
        assert_eq!(
            left,
            [me],
            "the ticket's member's own events go, staff's stay"
        );
        for sql in [
            "DELETE FROM tickets WHERE guild_id = $1",
            "DELETE FROM verify_ips WHERE guild_id = $1",
            "DELETE FROM data_requests WHERE user_id = $2",
        ] {
            run(sql).await.unwrap();
        }
    }

    /// A person's own requests run without the bot owner: the file, then the delete, which ends
    /// their logins and 2FA except the web page's login that asked. A job that names someone who
    /// is neither the person nor the bot owner is dropped, and the person can ask again at once.
    #[tokio::test]
    async fn own_requests_run_at_once() {
        let _turn = SWEEP.lock().await;
        let Some(t) = crate::test_support::T::new(7).await else {
            return;
        };
        let pool = &t.app.pool;
        let me = t.base as i64 + 5;
        let run = |sql: &'static str| sqlx::query(sql).bind(me).execute(pool);
        for sql in [
            "INSERT INTO dash_session (id, user_id, username, access_token, csrf, expires_at) VALUES ('own-page-' || $1::text, $1, 'm', 'x', 'x', now() + interval '1 hour'), ('own-other-' || $1::text, $1, 'm', 'x', 'x', now() + interval '1 day')",
            "INSERT INTO dash_totp (user_id, secret) VALUES ($1, 'S')",
        ] {
            run(sql).await.unwrap();
        }
        let page = format!("own-page-{me}");
        let ask = |kind| brim_core::datareq::ask(pool, me, "me", kind, Some(&page));
        let job = |kind: &'static str| async move {
            let p: Value = sqlx::query_scalar("SELECT j.payload FROM scheduled_jobs j JOIN data_requests r ON r.id = (j.payload ->> 'id')::bigint WHERE j.kind = 'data_request' AND r.user_id = $1 AND r.kind = $2")
                .bind(me)
                .bind(kind)
                .fetch_one(pool)
                .await
                .unwrap();
            p
        };
        let state = || async {
            sqlx::query_as::<_, (String, i64, i64)>(
                "SELECT (SELECT string_agg(status, ',' ORDER BY kind, id) FROM data_requests WHERE user_id = $1),
                        (SELECT count(*) FROM dash_session WHERE user_id = $1 AND id = 'own-page-' || $1::text),
                        (SELECT count(*) FROM dash_session WHERE user_id = $1) + (SELECT count(*) FROM dash_totp WHERE user_id = $1)",
            )
            .bind(me)
            .fetch_one(pool)
            .await
            .unwrap()
        };
        assert_eq!(ask("show").await.unwrap(), brim_core::datareq::Asked::New);
        run_job(&t.app, &job("show").await).await.unwrap();
        assert_eq!(
            state().await,
            ("done".into(), 1, 3),
            "the file changes nothing"
        );
        assert_eq!(ask("delete").await.unwrap(), brim_core::datareq::Asked::New);
        run_job(&t.app, &job("delete").await).await.unwrap();
        assert_eq!(
            state().await,
            ("done,done".into(), 1, 1),
            "only the page's login is left"
        );
        // Someone else's name on the job: dropped, and the person's own request ends as failed.
        run("DELETE FROM data_requests WHERE user_id = $1 AND kind = 'show'")
            .await
            .unwrap();
        assert_eq!(ask("show").await.unwrap(), brim_core::datareq::Asked::New);
        let mut p = job("show").await;
        p["by"] = json!("1");
        run_job(&t.app, &p).await.unwrap();
        assert_eq!(state().await.0, "done,failed");
        assert_eq!(
            ask("show").await.unwrap(),
            brim_core::datareq::Asked::New,
            "a failed one does not count"
        );
        for sql in [
            "DELETE FROM scheduled_jobs WHERE kind = 'data_request' AND payload ->> 'by' = $1::text",
            "DELETE FROM dash_session WHERE user_id = $1",
            "DELETE FROM data_requests WHERE user_id = $1",
        ] {
            run(sql).await.unwrap();
        }
    }

    /// A dropped job puts the request back to pending; a done one stays done.
    #[tokio::test]
    async fn gave_up_reopens() {
        let Some(t) = crate::test_support::T::new(109).await else {
            return;
        };
        let pool = &t.app.pool;
        let user = t.base as i64 + 7;
        let id: i64 = sqlx::query_scalar("INSERT INTO data_requests (user_id, username, kind, status, decided_by, decided_at) VALUES ($1, 'x', 'delete', 'approved', 1, now()) RETURNING id")
            .bind(user)
            .fetch_one(pool)
            .await
            .unwrap();
        let job = |id: i64| brim_core::jobs::Job {
            id: 0,
            guild_id: 0,
            kind: KIND.into(),
            payload: json!({"id": id, "by": "1"}),
            attempts: 5,
        };
        gave_up(&t.app, &job(id)).await;
        let st: String = sqlx::query_scalar("SELECT status FROM data_requests WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(st, "pending");
        sqlx::query("UPDATE data_requests SET status = 'done', done_at = now() WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
        gave_up(&t.app, &job(id)).await;
        let st: String = sqlx::query_scalar("SELECT status FROM data_requests WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(st, "done");
        sqlx::query("DELETE FROM data_requests WHERE user_id = $1")
            .bind(user)
            .execute(pool)
            .await
            .unwrap();
    }
}
