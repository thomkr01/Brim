//! The counts from before the stats (migration 4105): filled once from the old tables that still
//! hold rows. A row counts only when it is older than the start of its count (`step1`, `step2`),
//! so nothing counts twice. Days that the hourly fold already added go into `stat_daily_all` too.
use chrono::{DateTime, NaiveDate, Utc};
use sqlx::PgPool;

/// Servers per batch: one short transaction each, so the bot and the fold never wait long.
const BATCH: i64 = 50;

/// The `stat_backfill` row: `step1`, `step2`, `after_guild`, `forms_upto`, `responses_upto`.
type State = (DateTime<Utc>, DateTime<Utc>, i64, i64, i64);

/// The old rows of the servers in (`$1`, `$2`] as counts. `$3` is `step1`, `$4` `step2`;
/// `$5` to `$8` are the giveaway starts and their options, made in Rust by
/// [`super::giveaway_options`] (the one list of options); `$9` and `$10` the last form and
/// response ids from before the forms count.
const FILL: &str = "
WITH src (guild_id, day, kind, feature, n) AS (
    -- Step 1: every case and staff action, as the mod_actions trigger counts it.
    SELECT guild_id, (created_at AT TIME ZONE 'UTC')::date, kind, coalesce(feature, source), count(*)
    -- A name the trigger refused was not counted then, so it is not counted here.
    FROM mod_actions WHERE guild_id > $1 AND guild_id <= $2 AND created_at < $3
      AND kind ~ '^[a-z][a-z0-9_]{0,39}$' AND coalesce(feature, source) ~ '^[a-z][a-z0-9_]{0,39}$'
    GROUP BY 1, 2, 3, 4
  UNION ALL
    -- Join Gate and join raid actions that were done, as `joingate::count` counts them.
    SELECT guild_id, (created_at AT TIME ZONE 'UTC')::date, lower(substring(action FROM '^[A-Za-z]{1,40}')),
           CASE WHEN reason = 'join raid' THEN 'join_raid' ELSE 'joingate' END, count(*)
    FROM joingate_actions WHERE guild_id > $1 AND guild_id <= $2 AND created_at < $3 AND ok
      AND action ~ '^[A-Za-z]' AND action NOT LIKE 'Test mode%' AND lower(substring(action FROM '^[A-Za-z]{1,40}')) <> 'warn'
    GROUP BY 1, 2, 3, 4
  UNION ALL
    SELECT guild_id, (sent_at AT TIME ZONE 'UTC')::date, 'server_join', 'bot', 1
    FROM welcomed_guilds WHERE guild_id > $1 AND guild_id <= $2 AND sent_at < $3
  UNION ALL
    SELECT guild_id, (left_at AT TIME ZONE 'UTC')::date, 'server_leave', 'bot', 1
    FROM guild_left WHERE guild_id > $1 AND guild_id <= $2 AND left_at < $3
  UNION ALL
    -- Step 2: raids. One `raid` per raid, from its first caught account.
    SELECT guild_id, (created_at AT TIME ZONE 'UTC')::date, 'raid_caught', f, count(*)
    FROM (SELECT guild_id, created_at, CASE WHEN code LIKE 'voice-%' THEN 'voice_raid' ELSE 'join_raid' END AS f
          FROM raid_log WHERE guild_id > $1 AND guild_id <= $2 AND created_at < $4) r
    GROUP BY 1, 2, 3, 4
  UNION ALL
    SELECT guild_id, (min(created_at) AT TIME ZONE 'UTC')::date, 'raid', f, 1
    FROM (SELECT guild_id, raid_ms, created_at, CASE WHEN code LIKE 'voice-%' THEN 'voice_raid' ELSE 'join_raid' END AS f
          FROM raid_log WHERE guild_id > $1 AND guild_id <= $2) r
    GROUP BY guild_id, raid_ms, f HAVING min(created_at) < $4
  UNION ALL
    -- Nukes: the incident does not keep the limit that was hit, so the cause is `unknown`, and not
    -- whether every change was undone, so there is no `nuke_blocked`. Contained: someone quarantined.
    SELECT i.guild_id, (i.created_at AT TIME ZONE 'UTC')::date, v.k, 'unknown', v.n
    FROM nuke_incidents i, LATERAL (VALUES
        ('nuke', 1::bigint),
        ('containment', CASE WHEN jsonb_typeof(i.data->'quarantined') = 'array'
                              AND jsonb_array_length(i.data->'quarantined') > 0 THEN 1 ELSE 0 END::bigint),
        ('revert', CASE WHEN jsonb_typeof(i.data->'reverted') = 'array'
                        THEN jsonb_array_length(i.data->'reverted') ELSE 0 END::bigint)) v(k, n)
    WHERE i.guild_id > $1 AND i.guild_id <= $2 AND i.created_at < $4
  UNION ALL
    -- Giveaways: the end, its entrants and winners; cancels; claims.
    SELECT g.guild_id, (g.ended_at AT TIME ZONE 'UTC')::date, v.k, 'giveaway', v.n
    FROM giveaways g, LATERAL (VALUES
        ('giveaway_ended', 1::bigint),
        ('giveaway_entrants', (SELECT count(*) FROM giveaway_entries e WHERE e.giveaway_id = g.id)),
        ('giveaway_winners', cardinality(g.winner_ids)::bigint)) v(k, n)
    WHERE g.guild_id > $1 AND g.guild_id <= $2 AND g.status = 'ended' AND g.ended_at < $4
  UNION ALL
    SELECT guild_id, (ended_at AT TIME ZONE 'UTC')::date, 'giveaway_cancelled', 'giveaway', count(*)
    FROM giveaways WHERE guild_id > $1 AND guild_id <= $2 AND status = 'cancelled' AND ended_at < $4
    GROUP BY 1, 2
  UNION ALL
    SELECT g.guild_id, (c.claimed_at AT TIME ZONE 'UTC')::date, 'giveaway_claimed', 'giveaway', count(*)
    FROM giveaway_claims c JOIN giveaways g ON g.id = c.giveaway_id
    WHERE g.guild_id > $1 AND g.guild_id <= $2 AND c.claimed_at < $4 GROUP BY 1, 2
  UNION ALL
    SELECT g, d, k, f, count(*) FROM unnest($5::bigint[], $6::date[], $7::text[], $8::text[]) AS t(g, d, k, f)
    GROUP BY 1, 2, 3, 4
  UNION ALL
    -- Forms, by id: a form or answer changed later has a later time. A form keeps only its last
    -- change and an answer its last send, so those days stand for the day it was made or sent.
    SELECT guild_id, (updated_at AT TIME ZONE 'UTC')::date, 'form_created', kind, count(*)
    FROM forms WHERE guild_id > $1 AND guild_id <= $2 AND id <= $9 GROUP BY 1, 2, 3, 4
  UNION ALL
    SELECT f.guild_id, (r.submitted_at AT TIME ZONE 'UTC')::date, 'form_response', r.via, count(*)
    FROM form_responses r JOIN forms f ON f.id = r.form_id
    WHERE f.guild_id > $1 AND f.guild_id <= $2 AND r.id <= $10 GROUP BY 1, 2, 3, 4
  UNION ALL
    SELECT f.guild_id, (r.decided_at AT TIME ZONE 'UTC')::date, 'form_' || r.status, r.via, count(*)
    FROM form_responses r JOIN forms f ON f.id = r.form_id
    WHERE f.guild_id > $1 AND f.guild_id <= $2 AND r.decided_at < $4
      AND r.status IN ('accepted', 'denied', 'withdrawn')
    GROUP BY 1, 2, 3, 4
), agg AS (
    SELECT s.guild_id, s.day, s.kind, s.feature, sum(s.n)::bigint AS n,
           EXISTS (SELECT 1 FROM stat_daily d WHERE d.guild_id = s.guild_id AND d.day = s.day
                     AND d.kind = s.kind AND d.feature = s.feature) AS had
    FROM src s GROUP BY 1, 2, 3, 4 HAVING sum(s.n) <> 0
), daily AS (
    INSERT INTO stat_daily (guild_id, day, kind, feature, n)
    SELECT guild_id, day, kind, feature, n FROM agg
    ON CONFLICT (guild_id, day, kind, feature) DO UPDATE SET n = stat_daily.n + EXCLUDED.n
)
-- The days the fold already added: into the owner totals here (later days the fold adds).
INSERT INTO stat_daily_all (day, kind, feature, n, servers)
SELECT a.day, a.kind, a.feature, sum(a.n), count(*) FILTER (WHERE NOT a.had)
FROM agg a, stat_folded f WHERE a.day <= f.day GROUP BY 1, 2, 3
ON CONFLICT (day, kind, feature) DO UPDATE
  SET n = stat_daily_all.n + EXCLUDED.n, servers = stat_daily_all.servers + EXCLUDED.servers";

/// Fills the old counts, batch by batch, until no work is left. Each batch and its place in
/// `stat_backfill` commit together, so a stop halfway never counts a server twice; the last
/// batch deletes the row, so a later run adds nothing. Run hourly; it is done after the first.
pub async fn backfill(pool: &PgPool) -> sqlx::Result<()> {
    backfill_to(pool, i64::MAX, BATCH).await
}

/// [`backfill`] up to server `last`, `batch` servers at a time (a test takes its own range).
pub(crate) async fn backfill_to(pool: &PgPool, last: i64, batch: i64) -> sqlx::Result<()> {
    loop {
        let mut tx = pool.begin().await?;
        // The fold's lock: it must not add a day while this batch adds to the same day.
        sqlx::query("SELECT day FROM stat_folded FOR UPDATE")
            .fetch_one(&mut *tx)
            .await?;
        let Some((step1, step2, after, forms, responses)): Option<State> =
            sqlx::query_as("SELECT step1, step2, after_guild, forms_upto, responses_upto FROM stat_backfill FOR UPDATE")
                .fetch_optional(&mut *tx)
                .await?
        else {
            return Ok(());
        };
        let next: Vec<i64> = sqlx::query_scalar(
            "SELECT guild_id FROM guild_config WHERE guild_id > $1 AND guild_id <= $2
             GROUP BY guild_id ORDER BY guild_id LIMIT $3",
        )
        .bind(after)
        .bind(last)
        .bind(batch)
        .fetch_all(&mut *tx)
        .await?;
        // Servers with no config left are in the ranges between, so the last batch runs to `last`.
        let upto = match next.last() {
            Some(&g) if next.len() as i64 == batch => g,
            _ => last,
        };
        let starts: Vec<crate::giveaways::Giveaway> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "SELECT {} FROM giveaways WHERE guild_id > $1 AND guild_id <= $2 AND created_at < $3",
            crate::giveaways::COLS
        )))
        .bind(after)
        .bind(upto)
        .bind(step2)
        .fetch_all(&mut *tx)
        .await?;
        let (mut gs, mut days, mut kinds, mut features) = (vec![], vec![], vec![], vec![]);
        for g in &starts {
            let day: NaiveDate = g.created_at.date_naive();
            for (k, f) in std::iter::once(("giveaway_started", "giveaway")).chain(
                super::giveaway_options(g)
                    .into_iter()
                    .map(|o| ("giveaway_option", o)),
            ) {
                gs.push(g.guild_id);
                days.push(day);
                kinds.push(k);
                features.push(f);
            }
        }
        sqlx::query(FILL)
            .bind(after)
            .bind(upto)
            .bind(step1)
            .bind(step2)
            .bind(&gs)
            .bind(&days)
            .bind(&kinds)
            .bind(&features)
            .bind(forms)
            .bind(responses)
            .execute(&mut *tx)
            .await?;
        if upto >= last {
            sqlx::query("DELETE FROM stat_backfill")
                .execute(&mut *tx)
                .await?;
        } else {
            sqlx::query("UPDATE stat_backfill SET after_guild = $1")
                .bind(upto)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
    }
}
