//! Stats: counts of what Brim and staff do, per server and UTC day (migration 4100).
//! The counts (`stat_daily`, `stat_daily_all`) are kept for good and hold no member data
//! (owner decision 2026-11-25). Only the detail rows (`stat_events`) are pruned, which never
//! changes a count. Staff and Brim actions in `mod_actions` count through its trigger; every
//! other event calls [`record`].
use sqlx::{PgConnection, PgPool};

mod backfill;
pub use backfill::backfill;

/// What the protection info of a server shows: accounts caught in raids, messages Auto Mod removed,
/// messages its link filters stopped and members who passed verification, over the last `days` days (`None`: all time).
pub async fn protection(pool: &PgPool, guild: i64, days: Option<i32>) -> sqlx::Result<[i64; 4]> {
    let (raids, spam, links, verified): (Option<i64>, Option<i64>, Option<i64>, Option<i64>) = sqlx::query_as(
        "SELECT sum(n) FILTER (WHERE kind = 'raid_caught'),
                sum(n) FILTER (WHERE kind = 'purged_messages' AND feature IN ('automod', 'automod_heat')),
                sum(n) FILTER (WHERE kind = 'link_blocked'),
                sum(n) FILTER (WHERE kind = 'verify_passed')
         FROM stat_daily
         WHERE guild_id = $1 AND ($2::int IS NULL OR day > (now() AT TIME ZONE 'UTC')::date - $2::int)",
    )
    .bind(guild)
    .bind(days)
    .fetch_one(pool)
    .await?;
    Ok([raids, spam, links, verified].map(|n| n.unwrap_or(0).max(0)))
}

/// Days the detail rows are kept (owner decision 2026-11-25).
pub const EVENT_DAYS: i32 = 90;

/// Adds one event and its count in one statement. `kind` and `feature` are short lower-case
/// names (`raid_caught`, `joingate`); `n` is how many (accounts caught, messages purged).
pub async fn record(
    c: &mut PgConnection,
    guild: i64,
    kind: &str,
    feature: &str,
    n: i64,
    case_no: Option<i32>,
) -> sqlx::Result<()> {
    sqlx::query("SELECT stat_add($1, $2, $3, $4, $5)")
        .bind(guild)
        .bind(kind)
        .bind(feature)
        .bind(n)
        .bind(case_no)
        .execute(c)
        .await
        .map(drop)
}

/// [`record`] in its own task, for a place that must not wait for the count or fail with it
/// (anti-nuke, panic, raids). Nothing to count (`n` 0) writes nothing; a failure is only logged.
pub fn spawn(
    pool: &PgPool,
    guild: i64,
    kind: &'static str,
    feature: impl Into<String>,
    n: i64,
    case_no: Option<i32>,
) {
    if n == 0 {
        return;
    }
    // At most a few counts write at once, so a raid or nuke burst never takes the pool from the
    // actions themselves; the rest wait in memory.
    static SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
    let (pool, feature) = (pool.clone(), feature.into());
    tokio::spawn(async move {
        let r = async {
            let _slot = SLOTS.acquire().await.expect("SLOTS is never closed");
            record(
                &mut *pool.acquire().await?,
                guild,
                kind,
                &feature,
                n,
                case_no,
            )
            .await
        };
        if let Err(e) = r.await {
            tracing::warn!(?e, kind, feature, "stats: not counted");
        }
    });
}

/// A short lower-case name for `feature` from a Rust name or a label: `ChannelDelete` and
/// "Channel delete" give `channel_delete`, "VPN or proxy" gives `vpn_or_proxy`.
pub fn slug(s: &str) -> String {
    let mut out = String::new();
    let mut lower = false;
    for c in s.chars() {
        if c.is_ascii_uppercase() && lower {
            out.push('_');
        }
        lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        match c {
            c if c.is_ascii_alphanumeric() => out.push(c.to_ascii_lowercase()),
            _ if !out.is_empty() && !out.ends_with('_') => out.push('_'),
            _ => {}
        }
    }
    out.truncate(40);
    match out.trim_end_matches('_') {
        // A name starts with a letter.
        s if s.starts_with(|c: char| c.is_ascii_lowercase()) => s.to_string(),
        _ => "other".into(),
    }
}

/// A new giveaway: `giveaway_started`, and `giveaway_option` once per option it uses, so the
/// pages show how often each option is used.
pub fn giveaway_started(pool: &PgPool, g: &crate::giveaways::Giveaway) {
    spawn(pool, g.guild_id, "giveaway_started", "giveaway", 1, None);
    for o in giveaway_options(g) {
        spawn(pool, g.guild_id, "giveaway_option", o, 1, None);
    }
}

/// The options a giveaway uses, by name.
pub fn giveaway_options(g: &crate::giveaways::Giveaway) -> Vec<&'static str> {
    let (r, x) = (&g.req.0, &g.extras.0);
    [
        ("required_roles", !r.required.is_empty()),
        ("required_all", r.required_all && !r.required.is_empty()),
        ("blocked_roles", !r.blocked.is_empty()),
        ("bypass_roles", !r.bypass.is_empty()),
        ("extra_entries", !r.extra.is_empty()),
        ("min_account_age", r.min_age_days > 0),
        ("min_member_time", r.min_member_hours > 0),
        ("block_raid_joiners", r.block_raid_joiners),
        ("winner_role", x.winner_role.is_some()),
        ("winner_thread", x.thread),
        ("reaction_entry", x.reaction),
        ("entry_code", g.has_code),
        ("host", g.host_id.is_some()),
        ("sponsor", g.sponsor_id.is_some()),
        ("several_winners", g.winners > 1),
    ]
    .into_iter()
    .filter_map(|(name, on)| on.then_some(name))
    .collect()
}

/// Counts Brim joining a server once: a second GuildCreate for the same join (a reconnect within
/// minutes) adds nothing.
pub async fn server_joined(c: &mut PgConnection, guild: i64) -> sqlx::Result<()> {
    sqlx::query(
        "SELECT stat_add($1, 'server_join', 'bot', 1, NULL) WHERE NOT EXISTS (
           SELECT 1 FROM stat_events WHERE guild_id = $1 AND kind = 'server_join'
             AND at > now() - interval '10 minutes')",
    )
    .bind(guild)
    .execute(c)
    .await
    .map(drop)
}

/// Sets a server's member count from Discord's (GuildCreate).
pub async fn members_set(pool: &PgPool, guild: i64, n: i64) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO stat_members (guild_id, n) VALUES ($1, $2)
         ON CONFLICT (guild_id) DO UPDATE SET n = EXCLUDED.n",
    )
    .bind(guild)
    .bind(n)
    .execute(pool)
    .await
    .map(drop)
}

/// A member joined (`joined`) or left: counts `member_join` or `member_leave` and moves the
/// server's member count by one, in one transaction.
pub async fn member_moved(pool: &PgPool, guild: i64, joined: bool) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    let kind = if joined {
        "member_join"
    } else {
        "member_leave"
    };
    record(&mut tx, guild, kind, "discord", 1, None).await?;
    sqlx::query("UPDATE stat_members SET n = greatest(n + $2, 0) WHERE guild_id = $1")
        .bind(guild)
        .bind(if joined { 1_i64 } else { -1 })
        .execute(&mut *tx)
        .await?;
    tx.commit().await
}

/// Deletes detail rows older than [`EVENT_DAYS`], in batches. The counts stay as they are.
pub async fn prune(pool: &PgPool) -> sqlx::Result<()> {
    while sqlx::query(
        "DELETE FROM stat_events WHERE id IN (SELECT id FROM stat_events
           WHERE at < now() - make_interval(days => $1) LIMIT 10000)",
    )
    .bind(EVENT_DAYS)
    .execute(pool)
    .await?
    .rows_affected()
        > 0
    {}
    Ok(())
}

/// Hourly: adds every finished UTC day not yet added from `stat_daily` into `stat_daily_all`, and
/// sets today's `servers_total`, `servers_ever`, `servers_active_30d` and each server's `members_total`. A day is finished one hour after it ends, so an event written in
/// a transaction that started before midnight is in it. Each day is added once (`stat_folded`).
pub async fn fold(pool: &PgPool) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    // One fold at a time: a second one waits and then finds nothing left to add.
    // fetch_one: a missing row is an error, never a fold that silently stops.
    sqlx::query("SELECT day FROM stat_folded FOR UPDATE")
        .fetch_one(&mut *tx)
        .await?;
    sqlx::query(
        "WITH r AS (SELECT day AS last, ((now() - interval '1 hour') AT TIME ZONE 'UTC')::date - 1 AS upto
                    FROM stat_folded),
              add AS (INSERT INTO stat_daily_all (day, kind, feature, n, servers)
                      SELECT d.day, d.kind, d.feature, sum(d.n), count(*) FROM stat_daily d, r
                      WHERE d.day > r.last AND d.day <= r.upto GROUP BY d.day, d.kind, d.feature
                      ON CONFLICT (day, kind, feature) DO UPDATE
                        SET n = stat_daily_all.n + EXCLUDED.n,
                            servers = stat_daily_all.servers + EXCLUDED.servers)
         UPDATE stat_folded SET day = r.upto FROM r WHERE r.upto > r.last",
    )
    .execute(&mut *tx)
    .await?;
    // The servers Brim is in now: known owners, without the ones marked as left.
    sqlx::query(
        "INSERT INTO stat_daily_all (day, kind, feature, n, servers)
         SELECT (now() AT TIME ZONE 'UTC')::date, 'servers_total', 'bot', count(*), count(*)
         FROM guild_owners o WHERE NOT EXISTS (SELECT 1 FROM guild_left l WHERE l.guild_id = o.guild_id)
         ON CONFLICT (day, kind, feature) DO UPDATE SET n = EXCLUDED.n, servers = EXCLUDED.servers",
    )
    .execute(&mut *tx)
    .await?;
    // Members now, per server: today's `members_total` (set, not added). The fold adds each
    // finished day's last value into the owner totals; today the pages read `stat_daily`.
    sqlx::query(
        "INSERT INTO stat_daily (guild_id, day, kind, feature, n)
         SELECT guild_id, (now() AT TIME ZONE 'UTC')::date, 'members_total', 'discord', n FROM stat_members
         WHERE NOT EXISTS (SELECT 1 FROM guild_left l WHERE l.guild_id = stat_members.guild_id)
         ON CONFLICT (guild_id, day, kind, feature) DO UPDATE SET n = EXCLUDED.n
         WHERE stat_daily.n IS DISTINCT FROM EXCLUDED.n",
    )
    .execute(&mut *tx)
    .await?;
    // Servers ever: every server known now is added once (a hash, so the server purge keeps it).
    // Active: servers with any count in the last 30 days.
    sqlx::query(
        "WITH seen AS (INSERT INTO stat_servers_ever (key, first_day)
                       SELECT sha256(guild_id::text::bytea), (now() AT TIME ZONE 'UTC')::date FROM guild_owners
                       ON CONFLICT DO NOTHING RETURNING 1)
         INSERT INTO stat_daily_all (day, kind, feature, n, servers)
         SELECT (now() AT TIME ZONE 'UTC')::date, k, 'bot', n, n FROM (
             SELECT 'servers_ever' AS k, (SELECT count(*) FROM stat_servers_ever) + (SELECT count(*) FROM seen) AS n
             UNION ALL
             SELECT 'servers_active_30d', count(DISTINCT guild_id) FROM stat_daily
             WHERE day > (now() AT TIME ZONE 'UTC')::date - 30
               AND kind <> 'members_total'
         ) t
         ON CONFLICT (day, kind, feature) DO UPDATE SET n = EXCLUDED.n, servers = EXCLUDED.servers",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

#[cfg(test)]
#[path = "stats/tests.rs"]
mod tests;

/// Members the golden channel caught in a server: the rows still kept plus the total of the
/// pruned ones. The one count the dashboard's "Caught" and the channel's notice both show.
pub async fn caught_total<'e>(db: impl sqlx::PgExecutor<'e>, guild: i64) -> sqlx::Result<i64> {
    sqlx::query_scalar(
        "SELECT (SELECT count(*) FROM catch_hits WHERE guild_id = $1)
              + coalesce((SELECT n FROM catch_total WHERE guild_id = $1), 0)",
    )
    .bind(guild)
    .fetch_one(db)
    .await
}
