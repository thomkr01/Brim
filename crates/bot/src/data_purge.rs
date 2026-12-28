//! Data deletion: servers the bot left, and the hourly prunes of old rows.
use anyhow::Result;
use brim_core::{job_words, jobs::Job};
use twilight_model::id::Id;

use crate::app::App;

/// Days a removed server's data is kept, in case the bot is added back (PRIVACY.md).
const KEEP_DAYS: i32 = 30;

/// Deletes the data of servers the bot left more than `KEEP_DAYS` ago. Discord is asked about every
/// marked server first: a wrong left mark (a READY that missed a server) must not delete a server
/// the bot is still in, nor keep it out of the sweeps that skip left servers. A server Discord
/// answers for loses the mark; one Discord cannot be asked about now waits for the next hour.
/// A failed step is logged and the next server still runs.
pub(crate) async fn purge_removed(app: &App) -> Result<()> {
    for (g, due) in brim_core::db::left_guilds(&app.pool, KEEP_DAYS).await? {
        match app.http.guild(Id::new(g as u64)).await {
            Ok(_) => {
                tracing::warn!(
                    guild = g,
                    "a server marked as left is still there: mark cleared"
                );
                if let Err(e) = clear_left(app, g, None).await {
                    tracing::warn!(?e, guild = g, "clearing a wrong left mark failed");
                }
            }
            Err(e) if crate::http_err::not_in_guild(&e) => {
                if due {
                    match brim_core::db::purge_guild(&app.pool, g).await {
                        Ok(()) => tracing::info!(guild = g, "purged data of a removed server"),
                        Err(e) => tracing::warn!(?e, guild = g, "purging a removed server failed"),
                    }
                }
            }
            Err(e) => tracing::warn!(
                ?e,
                guild = g,
                "could not check a removed server, kept for now"
            ),
        }
    }
    Ok(())
}

/// Hourly: [`purge_removed`] and the other prunes.
pub async fn purge_left(app: std::sync::Arc<App>) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(3600));
    loop {
        tick.tick().await;
        // First: the counts from before the stats, while the old rows are still there (done once).
        if let Err(e) = brim_core::stats::backfill(&app.pool).await {
            tracing::warn!(?e, "filling the stats from the old tables failed");
        }
        if let Err(e) = crate::sticky::sweep(&app).await {
            tracing::warn!(?e, "sticky roles sync and cleanup failed");
        }
        if let Err(e) = purge_removed(&app).await {
            tracing::warn!(?e, "purging removed servers failed");
        }
        if let Err(e) = crate::deadroles::sweep(&app).await {
            tracing::warn!(?e, "dropping permit roles that were deleted failed");
        }
        prune_rows(&app.pool).await;
        crate::raiders::sweep(&app).await;
        // Last: a very large server's member list takes many requests.
        if let Err(e) = crate::profile_log::sweep(&app, None).await {
            tracing::warn!(?e, "reading member lists for the name logs failed");
        }
    }
}

/// The hourly prunes that need only the database. A failed step is logged and the next one still
/// runs. Returns what failed, so the role test can run them all as the bot's role.
pub(crate) async fn prune_rows(pool: &sqlx::PgPool) -> Vec<&'static str> {
    let mut failed = vec![];
    for (what, q) in [
        // Given-up work shows on the Overview for 7 days.
        (
            "pruning given-up jobs",
            "DELETE FROM jobs_given_up WHERE at < now() - interval '7 days'",
        ),
        // The insert trigger only prunes servers whose Join Gate still acts.
        (
            "pruning old join gate records",
            "DELETE FROM joingate_actions WHERE created_at < now() - interval '30 days'",
        ),
        (
            "pruning old verification records",
            "DELETE FROM verify_actions WHERE created_at < now() - interval '30 days'",
        ),
        (
            "pruning Discord's old waits",
            "DELETE FROM discord_waits WHERE until < now()",
        ),
        // Their leave ends the mark. This is for a leave that Brim did not see.
        (
            "pruning old marks of joiners who must verify",
            "DELETE FROM verify_waiting WHERE at < now() - interval '30 days'",
        ),
        // Wrong entry codes only matter while a giveaway runs.
        (
            "pruning old giveaway code tries",
            "DELETE FROM giveaway_code_tries t USING giveaways g
             WHERE g.id = t.giveaway_id AND g.status <> 'running'",
        ),
    ] {
        note(&mut failed, what, sqlx::query(q).execute(pool).await);
    }
    // Giveaway entries keep 30 days after the end, the giveaway 90 days (giveaways plan).
    // In batches: one giveaway can hold 100,000 entries.
    let old = prune_batched(
        pool,
        "DELETE FROM giveaway_entries WHERE ctid IN (SELECT e.ctid FROM giveaway_entries e
           JOIN giveaways g ON g.id = e.giveaway_id WHERE g.status <> 'running'
           AND g.ended_at < now() - interval '30 days' LIMIT 10000)",
    )
    .await;
    note(&mut failed, "pruning old giveaway entries", old);
    let old = sqlx::query(
        "DELETE FROM giveaways WHERE status <> 'running' AND ended_at < now() - interval '90 days'",
    )
    .execute(pool)
    .await;
    note(&mut failed, "pruning old giveaways", old);
    // Form drafts after their 30 minutes, and the response cap per form.
    let r = brim_core::forms::prune(pool).await;
    note(&mut failed, "pruning form drafts and responses", r);
    // Moderator stats keep one year (owner decision 2026-11-11).
    let old = prune_batched(
        pool,
        "DELETE FROM mod_actions WHERE id IN (SELECT id FROM mod_actions
           WHERE created_at < now() - interval '365 days' LIMIT 10000)",
    )
    .await;
    note(&mut failed, "pruning old mod stats", old);
    // Counted anti-nuke actions keep 90 days (owner decision 2026-11-17).
    // Not Brim's own quarantine rows while the quarantine lasts: the rejoin check reads them.
    let old = prune_batched(
        pool,
        "DELETE FROM action_log WHERE id IN (SELECT id FROM action_log
           WHERE created_at < now() - interval '90 days'
           AND NOT (action = 'quarantine' AND EXISTS (SELECT 1 FROM quarantines q
             WHERE q.guild_id = action_log.guild_id AND q.user_id = action_log.target_id))
           LIMIT 10000)",
    )
    .await;
    note(&mut failed, "pruning the old anti-nuke action log", old);
    // Each server's own limits for cases, notes, reports, appeals, tickets, config history, and the 90 days of stored names.
    let r = crate::retention::sweep(pool, None).await;
    note(&mut failed, "the retention sweep", r);
    let r = brim_core::invites::prune(pool).await;
    note(&mut failed, "pruning the invite join journal", r);
    // Only the detail rows: the counts are kept for good (owner decision 2026-11-25).
    let r = brim_core::stats::prune(pool).await;
    note(&mut failed, "pruning old stats events", r);
    let r = brim_core::stats::fold(pool).await;
    note(
        &mut failed,
        "adding the finished days to the stats of all servers",
        r,
    );
    for q in [
        // Raid page links and their rows last 30 days (owner decision, security review).
        "DELETE FROM raid_log WHERE created_at < now() - interval '30 days'",
        // A member who left (and was not banned) an hour ago: the hour lets a ban that follows the
        // leave arrive first (`verify::on_leave`, `on_ban`).
        "DELETE FROM verify_ips WHERE left_at < now() - interval '1 hour' AND NOT banned",
        // A server that turned the alt account finder off keeps none of its hashes. Unset is off,
        // the default of `VerifyCfg::alt_finder` (test `the_prune_reads_the_finder_default`).
        "DELETE FROM verify_ips v WHERE NOT EXISTS (SELECT 1 FROM guild_config c
           WHERE c.guild_id = v.guild_id
             AND c.config -> 'verification' ->> 'alt_finder' = 'true'
             AND c.version = (SELECT max(version) FROM guild_config m WHERE m.guild_id = v.guild_id))",
        // Also pruned on the next write for the same server, which a quiet server never makes.
        "DELETE FROM verify_timeouts WHERE at < now() - interval '1 day'",
        // Restart copies of the hour-long windows (N3).
        "DELETE FROM command_uses WHERE at < now() - interval '1 hour'",
        "DELETE FROM command_cooldowns WHERE until < now()",
        // A catch-up only reads past the saved id, which trails the handled entries by seconds.
        "DELETE FROM audit_handled WHERE at < now() - interval '1 day'",
        "DELETE FROM heat_panic WHERE until < extract(epoch FROM now())",
        // The longest panic window is a day (B6).
        "DELETE FROM panic_hits WHERE at < now() - interval '1 day'",
        // The History page's AI read log keeps 90 days (migration 4021).
        "DELETE FROM mcp_reads WHERE at < now() - interval '90 days'",
        // Dashboard change lines keep 90 days (migration 4031, owner decision 2026-11-18).
        "DELETE FROM dashboard_audit WHERE at < now() - interval '90 days'",
        // A record of each person's own data request, kept a year after it ended (PRIVACY.md).
        "DELETE FROM data_requests WHERE status NOT IN ('pending', 'approved') AND created_at < now() - interval '365 days'",
        // MCP change bodies, also when MCP is unused (`mcp::service` runs the same on each call).
        "UPDATE mcp_writes SET status = 'expired', body = NULL WHERE status = 'pending' AND expires_at < now()",
        "UPDATE mcp_writes SET status = 'unknown', body = NULL WHERE status = 'running' AND decided_at < now() - interval '15 minutes'",
    ] {
        note(&mut failed, q, sqlx::query(q).execute(pool).await);
    }
    let r = prune_catch_hits(pool).await;
    note(
        &mut failed,
        "folding old golden channel hits into the total",
        r,
    );
    failed
}

/// Logs a failed prune step and keeps its name.
fn note<T, E: std::fmt::Debug>(
    failed: &mut Vec<&'static str>,
    what: &'static str,
    r: Result<T, E>,
) {
    if let Err(e) = r {
        tracing::warn!(?e, step = what, "an hourly prune failed");
        failed.push(what);
    }
}

/// Golden channel hits older than 90 days are deleted; their number is added to the server's
/// total first (one statement), so the caught counter stays true. The stats keep their own
/// daily counts.
pub(crate) async fn prune_catch_hits(pool: &sqlx::PgPool) -> sqlx::Result<()> {
    sqlx::query(
        "WITH gone AS (
             DELETE FROM catch_hits WHERE at < now() - interval '90 days' RETURNING guild_id
         ), per AS (SELECT guild_id, count(*) AS n FROM gone GROUP BY guild_id)
         INSERT INTO catch_total (guild_id, n) SELECT guild_id, n FROM per
         ON CONFLICT (guild_id) DO UPDATE SET n = catch_total.n + EXCLUDED.n",
    )
    .execute(pool)
    .await?;
    Ok(())
}

/// Runs a `DELETE ... LIMIT n` until it deletes nothing, so a large backlog is many short
/// transactions, not one long one.
async fn prune_batched(pool: &sqlx::PgPool, q: &'static str) -> sqlx::Result<()> {
    while sqlx::query(q).execute(pool).await?.rows_affected() > 0 {}
    Ok(())
}

/// Clears a server's left mark and fixes the stats: a mark counted a leave (trigger
/// `stat_server_left`). `joined_at` (unix seconds, from GuildCreate) after the mark is a real
/// return, counted as a join, and old work is dropped ([`drop_stale`]); otherwise Brim never left,
/// the leave is taken back and the work goes on. A fresh `joined_at` with no mark is a first join.
pub(crate) async fn clear_left(app: &App, g: i64, joined_at: Option<i64>) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let left: Option<f64> = sqlx::query_scalar(
        "DELETE FROM guild_left WHERE guild_id = $1 RETURNING extract(epoch FROM left_at)::float8",
    )
    .bind(g)
    .fetch_optional(&mut *tx)
    .await?;
    let fresh = joined_at.is_some_and(|t| t > crate::app::now_secs() - crate::welcome::FRESH_SECS);
    // Discord's `joined_at` has whole seconds: a return in the same second as the leave counts.
    let back = matches!((left, joined_at), (Some(l), Some(j)) if j as f64 >= l.floor());
    let dropped = match back {
        true => drop_stale(&mut tx, g).await?,
        false => vec![],
    };
    // In a savepoint: a failed count must not keep the left mark.
    let mut stat = sqlx::Connection::begin(&mut *tx).await?;
    let counted = match (left, joined_at) {
        (Some(_), _) if back => {
            brim_core::stats::record(&mut stat, g, "server_join", "bot", 1, None).await
        }
        (Some(_), _) => {
            brim_core::stats::record(&mut stat, g, "server_leave", "bot", -1, None).await
        }
        (None, _) if fresh => brim_core::stats::server_joined(&mut stat, g).await,
        // shortcut: a kick and re-add while Brim is offline leaves no mark and no fresh join, so
        // that leave and join are not counted (the server total stays right).
        (None, _) => Ok(()),
    };
    match counted {
        Ok(()) => stat.commit().await?,
        Err(e) => {
            tracing::warn!(?e, guild = g, "counting a server join or leave failed");
            stat.rollback().await?;
        }
    }
    tx.commit().await?;
    for job in dropped {
        tracing::info!(
            guild = g,
            kind = job.kind,
            "dropped old work: Brim had left the server"
        );
        const WHY: &str = "Brim had left the server";
        // These two show a run that goes on, which no other run may join.
        if job.kind == crate::channel_push::KIND {
            crate::channel_push::dropped(app, Id::new(g as u64), &job, WHY).await;
        } else if job.kind == brim_core::give_all::KIND {
            let at = job.payload["at"].as_i64();
            if let Err(e) = brim_core::give_all::end(&app.pool, g, at, Some(WHY)).await {
                tracing::warn!(?e, guild = g, "ending the role run failed");
            }
        }
    }
    Ok(())
}

/// Brim is back in a server it had left: what came due meanwhile and nobody expects any more goes,
/// jobs ([`job_words::DROPPED_ON_RETURN`]) and posts. What ends a punishment or a lock still runs.
async fn drop_stale(tx: &mut sqlx::PgConnection, g: i64) -> sqlx::Result<Vec<Job>> {
    for q in [
        // A lock that was cut off is not finished now. Its unlock puts back what it did lock.
        "UPDATE lock_snapshots SET state = 'locked' WHERE guild_id = $1 AND state = 'locking'",
        // As a new feed: the first check notes what is there and posts nothing.
        "UPDATE feeds SET primed = primed AND secret IS NOT NULL, asked = NULL WHERE guild_id = $1",
        "UPDATE feed_events e SET done = true FROM feeds f
         WHERE f.id = e.feed_id AND f.guild_id = $1 AND NOT e.done",
        // A late clock run is skipped by the schedule itself.
        "UPDATE message_rules SET due_messages = false WHERE guild_id = $1 AND due_messages",
    ] {
        sqlx::query(q).bind(g).execute(&mut *tx).await?;
    }
    brim_core::giveaway_plans::skip_due(tx, g).await?;
    let jobs: Vec<(i64, String, serde_json::Value, i32)> = sqlx::query_as(
        "DELETE FROM scheduled_jobs WHERE guild_id = $1 AND run_at <= now() AND kind = ANY($2)
         RETURNING id, kind, payload, attempts",
    )
    .bind(g)
    .bind(job_words::DROPPED_ON_RETURN)
    .fetch_all(&mut *tx)
    .await?;
    let job = |(id, kind, payload, attempts)| Job {
        id,
        guild_id: g,
        kind,
        payload,
        attempts,
    };
    Ok(jobs.into_iter().map(job).collect())
}

#[cfg(test)]
mod tests {
    /// The prune's SQL reads an unset switch as off: that must stay the bot's default.
    #[test]
    fn the_prune_reads_the_finder_default() {
        assert!(!brim_automod::join::VerifyCfg::default().alt_finder);
    }

    /// The bot logs in as `brim_bot`, which has fewer rights than the owner the other DB tests use.
    /// The hourly prunes and a person's data delete run here as that role, so a statement on a
    /// table the role may not change fails this test, not the server. The prunes cover every
    /// server, so they run in a database of their own and never touch another test's rows.
    #[tokio::test]
    async fn the_prunes_and_a_data_delete_run_as_the_bot_role() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let admin = brim_core::db::connect(&url).await.unwrap();
        let name = format!("brim_role_{}_test", std::process::id());
        let create = format!("DROP DATABASE IF EXISTS {name}; CREATE DATABASE {name}");
        for q in create.split("; ") {
            sqlx::raw_sql(sqlx::AssertSqlSafe(q.to_string()))
                .execute(&admin)
                .await
                .expect("the DB tests need a login that may create a database");
        }
        let (base, _) = url.split('?').next().unwrap().rsplit_once('/').unwrap();
        let owner = crate::test_support::connect_alone(&format!("{base}/{name}")).await;
        // The password of the role test in brim-core; cargo runs the test binaries one at a time.
        brim_core::db::set_bot_role(&owner, "bottest1")
            .await
            .unwrap();
        let (_, host) = base.split_once('@').expect("the test URL names a user");
        let bot = brim_core::db::connect(&format!(
            "postgres://{}:bottest1@{host}/{name}",
            brim_core::db::BOT_ROLE
        ))
        .await
        .unwrap();
        // Server 1 has the alt account finder on, server 2 turned it off: only 1 keeps its hashes.
        sqlx::raw_sql(
            "INSERT INTO guild_config (guild_id, version, config) VALUES
               (1, 1, '{\"verification\": {\"alt_finder\": true}}'), (2, 1, '{\"verification\": {\"alt_finder\": true}}'),
               (2, 2, '{\"verification\": {\"alt_finder\": false}}');
             INSERT INTO verify_ips (guild_id, ip_hash, user_id, left_at, banned) VALUES
               (1, '\\x01', 5, NULL, false), (2, '\\x01', 5, NULL, false),
               (1, '\\x02', 6, now() - interval '2 hours', false),
               (1, '\\x03', 7, now() - interval '2 hours', true),
               (1, '\\x04', 8, now() - interval '1 minute', false)",
        )
        .execute(&owner)
        .await
        .unwrap();
        let failed = super::prune_rows(&bot).await;
        assert!(failed.is_empty(), "refused for the bot's role: {failed:?}");
        let kept: Vec<(i64, i64)> =
            sqlx::query_as("SELECT guild_id, user_id FROM verify_ips ORDER BY user_id")
                .fetch_all(&owner)
                .await
                .unwrap();
        assert_eq!(
            kept,
            [(1, 5), (1, 7), (1, 8)],
            "finder off or left over an hour ago without a ban: gone"
        );
        let user = 9_246_000_001_i64;
        sqlx::query("INSERT INTO cases (guild_id, case_no, kind, user_id, mod_id, reason) VALUES (1, 1, 'warn', $1, 1, 'r'), (1, 2, 'warn', 1, 1, 'r')")
            .bind(user)
            .execute(&owner)
            .await
            .unwrap();
        sqlx::query("INSERT INTO dash_session (id, user_id, username, access_token, csrf, expires_at) VALUES ('s', $1, 'm', 'x', 'x', now() + interval '1 day')")
            .bind(user)
            .execute(&owner)
            .await
            .unwrap();
        crate::datareq::erase(&bot, user).await.unwrap();
        bot.close().await;
        owner.close().await;
        sqlx::raw_sql(sqlx::AssertSqlSafe(format!(
            "DROP DATABASE {name} WITH (FORCE)"
        )))
        .execute(&admin)
        .await
        .unwrap();
    }
}
