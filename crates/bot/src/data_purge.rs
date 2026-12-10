//! Data deletion: servers the bot left, and the hourly prunes of old rows.
use anyhow::Result;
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
        // Given-up work shows on the Overview for 7 days.
        if let Err(e) =
            sqlx::query("DELETE FROM jobs_given_up WHERE at < now() - interval '7 days'")
                .execute(&app.pool)
                .await
        {
            tracing::warn!(?e, "pruning given-up jobs failed");
        }
        // The insert trigger only prunes servers whose Join Gate still acts.
        let old = sqlx::query(
            "DELETE FROM joingate_actions WHERE created_at < now() - interval '30 days'",
        )
        .execute(&app.pool)
        .await;
        if let Err(e) = old {
            tracing::warn!(?e, "pruning old join gate records failed");
        }
        // Giveaway entries keep 30 days after the end, the giveaway 90 days (giveaways plan).
        // In batches: one giveaway can hold 100,000 entries.
        let old = prune_batched(
            &app.pool,
            "DELETE FROM giveaway_entries WHERE ctid IN (SELECT e.ctid FROM giveaway_entries e
               JOIN giveaways g ON g.id = e.giveaway_id WHERE g.status <> 'running'
               AND g.ended_at < now() - interval '30 days' LIMIT 10000)",
        )
        .await;
        if let Err(e) = old {
            tracing::warn!(?e, "pruning old giveaway entries failed");
        }
        // Wrong entry codes only matter while a giveaway runs.
        let old = sqlx::query(
            "DELETE FROM giveaway_code_tries t USING giveaways g
             WHERE g.id = t.giveaway_id AND g.status <> 'running'",
        )
        .execute(&app.pool)
        .await;
        if let Err(e) = old {
            tracing::warn!(?e, "pruning old giveaway code tries failed");
        }
        let old = sqlx::query(
            "DELETE FROM giveaways WHERE status <> 'running' AND ended_at < now() - interval '90 days'",
        )
        .execute(&app.pool)
        .await;
        if let Err(e) = old {
            tracing::warn!(?e, "pruning old giveaways failed");
        }
        // Form drafts after their 30 minutes, and the response cap per form.
        if let Err(e) = brim_core::forms::prune(&app.pool).await {
            tracing::warn!(?e, "pruning form drafts and responses failed");
        }
        // Moderator stats keep one year (owner decision 2026-11-11).
        let old = prune_batched(
            &app.pool,
            "DELETE FROM mod_actions WHERE id IN (SELECT id FROM mod_actions
               WHERE created_at < now() - interval '365 days' LIMIT 10000)",
        )
        .await;
        if let Err(e) = old {
            tracing::warn!(?e, "pruning old mod stats failed");
        }
        // Counted anti-nuke actions keep 90 days (owner decision 2026-11-17).
        // Not Brim's own quarantine rows while the quarantine lasts: the rejoin check reads them.
        let old = prune_batched(
            &app.pool,
            "DELETE FROM action_log WHERE id IN (SELECT id FROM action_log
               WHERE created_at < now() - interval '90 days'
               AND NOT (action = 'quarantine' AND EXISTS (SELECT 1 FROM quarantines q
                 WHERE q.guild_id = action_log.guild_id AND q.user_id = action_log.target_id))
               LIMIT 10000)",
        )
        .await;
        if let Err(e) = old {
            tracing::warn!(?e, "pruning the old anti-nuke action log failed");
        }
        // Each server's own limits for cases, notes, reports, appeals, tickets, config history, and the 90 days of stored names.
        if let Err(e) = crate::deadroles::sweep(&app).await {
            tracing::warn!(?e, "dropping permit roles that were deleted failed");
        }
        if let Err(e) = crate::retention::sweep(&app.pool, None).await {
            tracing::warn!(?e, "the retention sweep failed");
        }
        if let Err(e) = brim_core::invites::prune(&app.pool).await {
            tracing::warn!(?e, "pruning the invite join journal failed");
        }
        // Only the detail rows: the counts are kept for good (owner decision 2026-11-25).
        if let Err(e) = brim_core::stats::prune(&app.pool).await {
            tracing::warn!(?e, "pruning old stats events failed");
        }
        if let Err(e) = brim_core::stats::fold(&app.pool).await {
            tracing::warn!(
                ?e,
                "adding the finished days to the stats of all servers failed"
            );
        }
        for q in [
            // Expired and idle logins still hold the Discord access token (idle: 24 hours).
            "DELETE FROM dash_session WHERE expires_at < now() OR last_seen_at < now() - interval '24 hours'",
            // Raid page links and their rows last 30 days (owner decision, security review).
            "DELETE FROM raid_log WHERE created_at < now() - interval '30 days'",
            // Also pruned on each web verification, but not when no server uses it. The alt check
            // reads one day back, so nothing older is kept (security review s04:trt-iphash).
            "DELETE FROM verify_ips WHERE at < now() - interval '1 day'",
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
            if let Err(e) = sqlx::query(q).execute(&app.pool).await {
                tracing::warn!(?e, q, "pruning old rows failed");
            }
        }
        if let Err(e) = prune_catch_hits(&app.pool).await {
            tracing::warn!(?e, "folding old golden channel hits into the total failed");
        }
        crate::raiders::sweep(&app).await;
        // Last: a very large server's member list takes many requests.
        if let Err(e) = crate::profile_log::sweep(&app, None).await {
            tracing::warn!(?e, "reading member lists for the name logs failed");
        }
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
/// return, counted as a join; otherwise Brim never left and the leave is taken back. A fresh
/// `joined_at` with no mark is a first join.
pub(crate) async fn clear_left(app: &App, g: i64, joined_at: Option<i64>) -> Result<()> {
    let mut tx = app.pool.begin().await?;
    let left: Option<f64> = sqlx::query_scalar(
        "DELETE FROM guild_left WHERE guild_id = $1 RETURNING extract(epoch FROM left_at)::float8",
    )
    .bind(g)
    .fetch_optional(&mut *tx)
    .await?;
    let fresh = joined_at.is_some_and(|t| t > crate::app::now_secs() - crate::welcome::FRESH_SECS);
    // In a savepoint: a failed count must not keep the left mark.
    let mut stat = sqlx::Connection::begin(&mut *tx).await?;
    let counted = match (left, joined_at) {
        // Discord's `joined_at` has whole seconds: a return in the same second as the leave counts.
        (Some(l), Some(j)) if j as f64 >= l.floor() => {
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
    Ok(())
}
