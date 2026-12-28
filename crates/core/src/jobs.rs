//! Restart-safe timers on `scheduled_jobs`: one row per pending action, claimed by deleting it.
use anyhow::Result;
use serde_json::Value;
use sqlx::PgPool;
use std::{
    collections::BTreeSet,
    sync::{
        atomic::{AtomicBool, Ordering},
        Mutex, MutexGuard,
    },
};

#[derive(Debug, sqlx::FromRow)]
pub struct Job {
    pub id: i64,
    pub guild_id: i64,
    pub kind: String,
    pub payload: Value,
    pub attempts: i32,
}

/// Returns the job id, for [`finish`]. Takes a pool or a transaction, so a job can be written
/// together with the state it undoes.
pub async fn enqueue<'e>(
    db: impl sqlx::PgExecutor<'e>,
    guild: i64,
    kind: &str,
    payload: Value,
    run_at_secs: i64,
) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at)
         VALUES ($1, $2, $3, to_timestamp($4::float8)) RETURNING id",
    )
    .bind(guild)
    .bind(kind)
    .bind(payload)
    .bind(run_at_secs as f64)
    .fetch_one(db)
    .await?)
}

/// Queues a `kind` job (empty payload) unless one is already pending for the guild: one run
/// covers every change made before it starts. A job being run (leased) does not count, as it may
/// have read the old state. One that waits for its next try does: it becomes this ask, from its
/// first page, with all its tries, and at the earlier of the two times. So work that failed runs at
/// once after the person changed what was wrong, and never twice.
pub async fn enqueue_once<'e>(
    db: impl sqlx::PgExecutor<'e>,
    guild: i64,
    kind: &str,
    run_at_secs: i64,
) -> Result<()> {
    sqlx::query(
        "WITH pending AS (
           SELECT id, CASE WHEN waiting THEN locked_until ELSE run_at END AS due
           FROM scheduled_jobs WHERE guild_id = $1 AND kind = $2 AND NOT undone
             AND (waiting OR locked_until IS NULL OR locked_until < now())
           FOR UPDATE),
         joined AS (
           UPDATE scheduled_jobs j
           SET run_at = LEAST(p.due, to_timestamp($3::float8)), locked_until = NULL,
               waiting = false, attempts = 0, payload = '{}'
           FROM pending p WHERE j.id = p.id
           RETURNING j.run_at),
         woken AS (
           SELECT pg_notify('jobs', $2) FROM joined WHERE run_at <= now()),
         new AS (
           INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at)
           SELECT $1, $2, '{}', to_timestamp($3::float8) WHERE NOT EXISTS (SELECT 1 FROM pending))
         SELECT count(*) FROM woken",
    )
    .bind(guild)
    .bind(kind)
    .bind(run_at_secs as f64)
    .execute(db)
    .await?;
    Ok(())
}

/// Jobs that fail this many times are dropped by the scheduler.
pub const MAX_ATTEMPTS: i32 = 5;
/// Kinds that can run for minutes; a separate worker takes them so they never delay unbans or unlocks.
pub const HEAVY: [&str; 24] = [
    // Review posts, roles and tickets of form responses: Discord's rate limits slow them, so they
    // have their own worker and never hold back unbans or unlocks.
    "form_response",
    "form_roles",
    "form_ticket",
    // Takes the buttons off the review posts of a deleted form, up to 200 edits.
    "form_posts_gone",
    // Makes or removes a channel and a post; the heavy worker runs one server's jobs one at a time.
    "form_channel",
    "backup_load",
    // A draw checks each picked winner with Discord; 100 winners can take a minute.
    "giveaway_end",
    "raider_scan",
    // Startup catch-ups that page members or the audit log (D58).
    "requarantine_missed",
    "verify_catch_up",
    "permit_sync",
    // Pages every member to take the Staff role after it is turned off.
    "staff_role_off",
    // Pages every member to move the holders of old exempt roles to user ids.
    "exempt_roles_move",
    "verify_sweep",
    // The first verification grant, and roles added later: pages every member.
    "verify_grant_all",
    // Joins while Brim was offline: pages every member once after a start.
    "missed_joins",
    // A Channel Setup push: one per server, it waits as long as Discord asks.
    crate::push::run::KIND,
    // Reaction roles: pages every member to take a role, and every reactor of every menu after a
    // restart. On the light lane they held a server's lock, unlock and panic end for minutes (P11).
    "rr_strip",
    "rr_catchup",
    // An automatic backup: reads every channel and role of the server.
    "auto_backup",
    // "Give a role to everyone": pages every member.
    crate::give_all::KIND,
    // The Revert Center: up to 200 Discord calls; each undone row is marked, so it goes on.
    "revert_rows",
    // Pages every member once "Remove dangerous roles" is turned on.
    "enforce_permits_sweep",
    // Gives every member in quarantine a new Quarantine role.
    "quarantine_role_move",
];
/// Kinds that protect the server. They have their own worker, so a lock, a timed unlock, the end of
/// panic mode or a raid punishment never waits behind the server's other jobs, also not behind the
/// ones that were claimed before it (owner rule 2026-12-05: protection goes first).
pub const PROTECT: [&str; 8] = [
    "lock",
    "auto_lock",
    "unlock",
    "panic_end",
    "panic_lock",
    "raid_punish",
    "raid_lock",
    "verify_hold",
];
/// Kinds that come in floods (one row per form answer, raider or new member). The claim takes them after every
/// other kind of their lane, so a backup load, a giveaway end or a lock never waits behind them.
/// They still run when nothing else is due.
pub const LAST: [&str; 5] = [
    "form_response",
    "form_roles",
    "form_ticket",
    "raid_punish",
    "verify_hold",
];
/// Protection that must start at once: its own worker, so no other server's heavy job delays it
/// (security review-11-17, s02:t-cap-job-fifo). Can run for minutes too.
/// `panic_resume` finishes a panic start a restart cut off. `temp_voice_disconnect` is the part of a
/// lockdown that takes everyone out of temporary voice channels: it does not wait behind the
/// server's own member walk.
pub const URGENT: [&str; 4] = [
    "panic_start",
    "nuke_revert",
    "panic_resume",
    "temp_voice_disconnect",
];

/// Which worker claims a job.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lane {
    Light,
    Heavy,
    Protect,
    Urgent,
}

impl Lane {
    /// The worker that takes a job of this kind.
    pub fn of(kind: &str) -> Lane {
        if URGENT.contains(&kind) {
            Lane::Urgent
        } else if HEAVY.contains(&kind) {
            Lane::Heavy
        } else if PROTECT.contains(&kind) {
            Lane::Protect
        } else {
            Lane::Light
        }
    }
}

/// How long a claim holds a row. The process renews it ([`renew`]) every [`RENEW_SECS`] for every
/// row it holds, so only a dead process lets it end: a crash costs about a minute, not the time of
/// the longest job.
const LEASE_SECS: i32 = 60;
/// Seconds between two [`renew`] calls.
pub const RENEW_SECS: u64 = 20;

/// The rows this process has claimed and not ended: renewed while they run or wait, given back at
/// shutdown.
static HELD: Mutex<BTreeSet<i64>> = Mutex::new(BTreeSet::new());

/// Held while [`renew`] reads the set and writes the leases, and taken by everything that changes
/// a held row's lease (a retry, a release, a give back) before it leaves the set: so a renew that
/// read the set earlier can never write over the new lease.
static RENEWING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Takes rows out of the set, after a renew in progress.
async fn unhold(ids: &[i64]) {
    let _wait = RENEWING.lock().await;
    held().retain(|id| !ids.contains(id));
}

fn held() -> MutexGuard<'static, BTreeSet<i64>> {
    HELD.lock().unwrap_or_else(|e| e.into_inner())
}

/// Stops holding these rows (no write): for a task that ended without finishing them, a panic
/// included. The lease then ends within a minute and the rows run again.
pub fn forget(ids: &[i64]) {
    held().retain(|id| !ids.contains(id));
}

/// Seconds to wait before the next try of a job that failed `tries` times: short first, as most
/// failures are a Discord hiccup, then longer. Urgent work (panic start, nuke revert) goes first.
pub fn retry_in(lane: Lane, tries: i32) -> i32 {
    let steps = match lane {
        Lane::Urgent => [2, 10, 30, 30],
        _ => [10, 60, 300, 900],
    };
    steps[(tries.max(1) as usize - 1).min(steps.len() - 1)]
}

/// How long an urgent job is tried again when the fault is an outage (Discord or the database did
/// not answer). An outage does not count as a try, so a 2 minute outage never drops a panic start
/// or a nuke revert; a refusal still counts.
pub const URGENT_OUTAGE_SECS: i32 = 30 * 60;
/// How long a job that saves its place (a member or reaction walk) goes on: a try that moved the
/// place does not count, so a long walk ends by this time and not after a number of tries.
pub const WALK_SECS: i32 = 24 * 3600;

/// [`retry`] without a counted try, while the job is younger than `budget` seconds (by its
/// `run_at`) and, with `moved_from`, only when its payload changed since it was claimed (a walk
/// saved a new place). False when not: the caller counts the try as usual.
pub async fn retry_free(
    pool: &PgPool,
    id: i64,
    secs: i32,
    budget: i32,
    moved_from: Option<&Value>,
) -> Result<bool> {
    unhold(&[id]).await;
    let n = sqlx::query(
        "UPDATE scheduled_jobs SET locked_until = now() + make_interval(secs => $2),
                attempts = attempts - 1, waiting = true
         WHERE id = $1 AND run_at > now() - make_interval(secs => $3)
           AND ($4::jsonb IS NULL OR payload IS DISTINCT FROM $4)",
    )
    .bind(id)
    .bind(secs)
    .bind(budget)
    .bind(moved_from)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// Holds a claimed row back for `secs` seconds, so the next claim takes it then. A failed try
/// counts; with `counted` false it does not (a guard, not a failure, held it back).
pub async fn retry(pool: &PgPool, id: i64, secs: i32, counted: bool) -> Result<()> {
    unhold(&[id]).await;
    sqlx::query(
        "UPDATE scheduled_jobs SET locked_until = now() + make_interval(secs => $2),
                attempts = attempts - $3, waiting = true
         WHERE id = $1",
    )
    .bind(id)
    .bind(secs)
    .bind(i32::from(!counted))
    .execute(pool)
    .await?;
    Ok(())
}

/// Other work waits for the place this heavy job holds: a due job of another server that no worker
/// took, or a job of the same server, whose heavy jobs run one after the other.
pub async fn others_wait(pool: &PgPool, id: i64, guild: i64) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM scheduled_jobs
           WHERE id <> $1 AND kind = ANY($3) AND run_at <= now() AND NOT undone
             AND (locked_until IS NULL OR locked_until < now() OR (guild_id = $2 AND NOT waiting)))",
    )
    .bind(id)
    .bind(guild)
    .bind(HEAVY.to_vec())
    .fetch_one(pool)
    .await?)
}

/// Saves where a member walk stopped (`after`: the last member id it finished) in the job's payload,
/// so a try after a failure starts there and not at the first member.
pub async fn save_cursor(pool: &PgPool, id: i64, after: u64) -> Result<()> {
    save_place(pool, id, serde_json::json!({"after": after.to_string()})).await
}

/// Merges `place` (an object) into the job's payload: where a walk stopped, so a try after a
/// failure goes on from there.
pub async fn save_place(pool: &PgPool, id: i64, place: Value) -> Result<()> {
    sqlx::query(
        "UPDATE scheduled_jobs
         SET payload = CASE WHEN jsonb_typeof(payload) = 'object' THEN payload ELSE '{}'::jsonb END
                       || $2
         WHERE id = $1",
    )
    .bind(id)
    .bind(place)
    .execute(pool)
    .await?;
    Ok(())
}

/// Extends the lease of every row this process holds. Called every [`RENEW_SECS`].
pub async fn renew(pool: &PgPool) -> Result<()> {
    let _only = RENEWING.lock().await;
    let ids: Vec<i64> = held().iter().copied().collect();
    if ids.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "UPDATE scheduled_jobs SET locked_until = now() + make_interval(secs => $2)
         WHERE id = ANY($1)",
    )
    .bind(ids)
    .bind(LEASE_SECS)
    .execute(pool)
    .await?;
    Ok(())
}

/// Set by [`stop_claims`]: this process claims no more rows.
static STOPPED: AtomicBool = AtomicBool::new(false);

/// At shutdown, before [`give_back`]: no claim of this process takes a row from now on, so the
/// workers that still run cannot take rows that would wait for their lease to end.
pub fn stop_claims() {
    STOPPED.store(true, Ordering::SeqCst);
}

/// At shutdown: gives back every row this process holds, so the next process takes them at once
/// and not when the lease ends. The tries are not counted.
pub async fn give_back(pool: &PgPool) -> Result<usize> {
    let _wait = RENEWING.lock().await;
    let ids: Vec<i64> = std::mem::take(&mut *held()).into_iter().collect();
    sqlx::query(
        "UPDATE scheduled_jobs SET locked_until = NULL, attempts = attempts - 1 WHERE id = ANY($1)",
    )
    .bind(&ids)
    .execute(pool)
    .await?;
    Ok(ids.len())
}

/// Replaces any pending job of the same guild and kind (e.g. panic mode restarted).
pub async fn replace(
    pool: &PgPool,
    guild: i64,
    kind: &str,
    payload: Value,
    run_at_secs: i64,
) -> Result<()> {
    sqlx::query("DELETE FROM scheduled_jobs WHERE guild_id = $1 AND kind = $2")
        .bind(guild)
        .bind(kind)
        .execute(pool)
        .await?;
    enqueue(pool, guild, kind, payload, run_at_secs)
        .await
        .map(drop)
}

/// Leases due jobs of one [`Lane`] ([`URGENT`], [`HEAVY`], [`PROTECT`] or all others) and returns
/// them, the [`LAST`] kinds after the others and each group oldest first; call [`finish`] when done.
/// SKIP LOCKED keeps two instances from claiming the same row, and a crashed claimer's jobs
/// return after the lease.
pub async fn claim_due(pool: &PgPool, limit: i64, lane: Lane) -> Result<Vec<Job>> {
    claim_in(pool, limit, lane, None, &[]).await
}

/// [`claim_due`] without the rows of the servers in `skip`: the heavy worker names the servers
/// that still run a job, so a long job of one server never holds the work of the others and a
/// server's next job never starts beside its running one.
pub async fn claim_due_skipping(
    pool: &PgPool,
    limit: i64,
    lane: Lane,
    skip: &[i64],
) -> Result<Vec<Job>> {
    claim_in(pool, limit, lane, None, skip).await
}

/// [`claim_due`], for one server when `guild` is set (tests claim only their own rows).
async fn claim_in(
    pool: &PgPool,
    limit: i64,
    lane: Lane,
    guild: Option<i64>,
    skip: &[i64],
) -> Result<Vec<Job>> {
    if STOPPED.load(Ordering::SeqCst) {
        return Ok(vec![]);
    }
    let (kinds, light): (Vec<&str>, bool) = match lane {
        Lane::Urgent => (URGENT.to_vec(), false),
        Lane::Heavy => (HEAVY.to_vec(), false),
        Lane::Protect => (PROTECT.to_vec(), false),
        Lane::Light => (
            [HEAVY.as_slice(), PROTECT.as_slice(), URGENT.as_slice()].concat(),
            true,
        ),
    };
    let due: Vec<Job> = sqlx::query_as(
        "WITH gone AS (
             -- Undone by Secure my account while claimed (migration 4271): never runs again.
             DELETE FROM scheduled_jobs WHERE undone AND (locked_until IS NULL OR locked_until < now())),
         c AS (
             UPDATE scheduled_jobs
             SET locked_until = now() + make_interval(secs => $2), attempts = attempts + 1,
                 waiting = false
             WHERE id IN (
                 SELECT id FROM scheduled_jobs
                 WHERE run_at <= now() AND (locked_until IS NULL OR locked_until < now())
                   AND NOT undone AND (kind = ANY($4)) <> $3 AND ($6::bigint IS NULL OR guild_id = $6)
                   AND NOT (guild_id = ANY($7))
                   -- The work of a server Brim left waits: it runs if Brim comes back.
                   AND guild_id NOT IN (SELECT guild_id FROM guild_left)
                 ORDER BY (kind = ANY($5)), run_at
                 FOR UPDATE SKIP LOCKED LIMIT $1)
             RETURNING id, guild_id, kind, payload, run_at, attempts)
         SELECT id, guild_id, kind, payload, attempts FROM c
         ORDER BY (kind = ANY($5)), run_at",
    )
    .bind(limit)
    .bind(LEASE_SECS)
    .bind(light)
    .bind(&kinds)
    .bind(LAST.to_vec())
    .bind(guild)
    .bind(skip)
    .fetch_all(pool)
    .await?;
    let ids: Vec<i64> = due.iter().map(|j| j.id).collect();
    // A claim that ran while the give back did: its rows go back too.
    if STOPPED.load(Ordering::SeqCst) {
        release(pool, &ids).await?;
        return Ok(vec![]);
    }
    held().extend(ids);
    Ok(due)
}

/// Gives claimed rows back untouched (the lease ends and the try is not counted), for rows a
/// worker took and has no room to run.
pub async fn release(pool: &PgPool, ids: &[i64]) -> Result<()> {
    unhold(ids).await;
    sqlx::query(
        "UPDATE scheduled_jobs SET locked_until = NULL, attempts = attempts - 1 WHERE id = ANY($1)",
    )
    .bind(ids)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn finish(pool: &PgPool, id: i64) -> Result<()> {
    held().remove(&id);
    sqlx::query("DELETE FROM scheduled_jobs WHERE id = $1")
        .bind(id)
        .execute(pool)
        .await?;
    Ok(())
}

/// The pending `kind` job for `user` (payload `user`) as (id, run_at secs, payload): one that is not
/// running, also while it waits for its next try.
pub async fn of_user(
    pool: &PgPool,
    guild: i64,
    kind: &str,
    user: u64,
) -> Result<Option<(i64, i64, Value)>> {
    Ok(sqlx::query_as(
        "SELECT id, extract(epoch from run_at)::bigint, payload FROM scheduled_jobs
         WHERE guild_id = $1 AND kind = $2 AND payload->>'user' = $3
           AND (waiting OR locked_until IS NULL OR locked_until < now())
         ORDER BY run_at LIMIT 1",
    )
    .bind(guild)
    .bind(kind)
    .bind(user.to_string())
    .fetch_optional(pool)
    .await?)
}

/// Ends panic mode early: moves the pending `panic_end` job to now and names who ended it. The bot
/// ends it with the unlock settings it stored, and puts the timed end back if `by` may not end it
/// then. A job that waits for a retry after a failure runs at once too. A second call keeps the
/// first one's `ends_at`. False: panic mode is not running. Used by the dashboard and the
/// `/panic end` command.
pub async fn end_panic_now(pool: &PgPool, guild: i64, by: u64) -> Result<bool> {
    let moved = sqlx::query(
        "UPDATE scheduled_jobs SET run_at = now(), payload = payload || jsonb_build_object('ended_by', $2::text, 'ends_at', coalesce(payload->'ends_at', to_jsonb(extract(epoch from run_at)::bigint))),
             locked_until = CASE WHEN waiting THEN NULL ELSE locked_until END,
             attempts = CASE WHEN waiting THEN 0 ELSE attempts END, waiting = false
         WHERE guild_id = $1 AND kind = 'panic_end'",
    )
    .bind(guild)
    .bind(by.to_string())
    .execute(pool)
    .await?;
    Ok(moved.rows_affected() > 0)
}

/// Deletes the pending jobs of these `kinds` for `user` (payload `user`) other than `keep`: a later
/// ban or a lift makes an older temp ban's unban, or an older timeout's renewal, wrong.
pub async fn cancel_user<'e>(
    db: impl sqlx::PgExecutor<'e>,
    guild: i64,
    kinds: &[&str],
    user: u64,
    keep: Option<i64>,
) -> Result<u64> {
    Ok(sqlx::query(
        "DELETE FROM scheduled_jobs WHERE guild_id = $1 AND kind = ANY($2) AND payload->>'user' = $3
           AND id IS DISTINCT FROM $4",
    )
    .bind(guild)
    .bind(kinds)
    .bind(user.to_string())
    .bind(keep)
    .execute(db)
    .await?
    .rows_affected())
}

/// Pending jobs of one kind as (guild, payload), for rebuilding in-memory state at boot. Oldest
/// `run_at` first, so a caller keeping one per guild keeps the latest.
pub async fn pending(pool: &PgPool, kind: &str) -> Result<Vec<(i64, Value)>> {
    Ok(sqlx::query_as(
        "SELECT guild_id, payload FROM scheduled_jobs WHERE kind = $1 ORDER BY run_at, id",
    )
    .bind(kind)
    .fetch_all(pool)
    .await?)
}

/// Jobs that are due now and not leased, for the metrics endpoint.
pub async fn backlog(pool: &PgPool) -> Result<i64> {
    Ok(sqlx::query_scalar(
        "SELECT count(*) FROM scheduled_jobs
         WHERE run_at <= now() AND (locked_until IS NULL OR locked_until < now())
           AND guild_id NOT IN (SELECT guild_id FROM guild_left)",
    )
    .fetch_one(pool)
    .await?)
}

/// Deactivates cases whose expiry passed; returns how many.
pub async fn expire_cases(pool: &PgPool) -> Result<u64> {
    Ok(sqlx::query(
        "UPDATE cases SET active = false
         WHERE active AND expires_at IS NOT NULL AND expires_at < now()",
    )
    .execute(pool)
    .await?
    .rows_affected())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> i64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
    }

    /// A run time older than any row another test makes. `claim_due` takes the oldest rows of every
    /// server first, so a test that enqueues at this time and claims with a limit of its own row
    /// count gets its rows, and only its rows, however many due rows other tests hold.
    fn oldest(secs: i64) -> i64 {
        1_000_000_000 + secs
    }

    /// Skips (None) without DATABASE_URL. Other tests share the tables, so each uses its own guild.
    async fn setup(offset: i64) -> Option<(PgPool, i64)> {
        let url = crate::db::test_url().ok()?;
        let pool = crate::db::connect(&url).await.unwrap();
        let gid = 5_000_000_000 + std::process::id() as i64 * 10 + offset;
        clean(&pool, gid).await;
        Some((pool, gid))
    }

    async fn clean(pool: &PgPool, gid: i64) {
        for t in ["scheduled_jobs", "cases"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "DELETE FROM {t} WHERE guild_id = $1"
            )))
            .bind(gid)
            .execute(pool)
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn claims_in_order_and_never_twice() {
        let Some((pool, gid)) = setup(1).await else {
            return;
        };
        let n = now();
        enqueue(&pool, gid, "b", Value::Null, oldest(2))
            .await
            .unwrap();
        enqueue(&pool, gid, "a", Value::Null, oldest(1))
            .await
            .unwrap();
        enqueue(&pool, gid, "later", Value::Null, n + 3600)
            .await
            .unwrap();
        let got = claim_due(&pool, 2, Lane::Light).await.unwrap();
        let kinds: Vec<_> = got
            .iter()
            .filter(|j| j.guild_id == gid)
            .map(|j| j.kind.as_str())
            .collect();
        assert_eq!(kinds, ["a", "b"]);
        // Leased jobs are not handed out again until finished or the lease runs out.
        let again = claim_due(&pool, 1, Lane::Light).await.unwrap();
        assert!(again.iter().all(|j| j.guild_id != gid));
        for j in got.iter().filter(|j| j.guild_id == gid) {
            finish(&pool, j.id).await.unwrap();
        }
        let (left,): (i64,) =
            sqlx::query_as("SELECT count(*) FROM scheduled_jobs WHERE guild_id=$1")
                .bind(gid)
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(left, 1);
        clean(&pool, gid).await;

        // Same test on purpose: claim_due takes every guild's rows, so a test that claims must
        // hold the oldest rows and ask for no more than it made (see `oldest`).
        for i in 0..20 {
            enqueue(&pool, gid, "k", Value::from(i), oldest(i))
                .await
                .unwrap();
        }
        let (a, b) = tokio::join!(
            claim_due(&pool, 10, Lane::Light),
            claim_due(&pool, 10, Lane::Light)
        );
        let mut ids: Vec<i64> = [a.unwrap(), b.unwrap()]
            .into_iter()
            .flatten()
            .filter(|j| j.guild_id == gid)
            .map(|j| j.id)
            .collect();
        let total = ids.len();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), total);
        clean(&pool, gid).await;
        each_lane_claims_only_its_kinds(&pool, gid).await;
        lease_expiry_and_replace(&pool, gid).await;
        form_kinds_go_last(&pool, gid).await;
        protection_has_its_own_lane(&pool, gid).await;
        an_outage_retry_is_not_counted_until_the_cap(&pool, gid).await;
        a_left_servers_jobs_wait(&pool, gid).await;
        busy_servers_are_skipped(&pool, gid).await;
        a_waiting_retry_is_the_pending_job(&pool, gid).await;
        held_rows_are_renewed_retried_and_given_back(&pool, gid).await;
    }

    /// Seconds until the row's lease ends (negative: it ended).
    async fn lease_left(pool: &PgPool, id: i64) -> f64 {
        sqlx::query_scalar(
            "SELECT coalesce(extract(epoch FROM locked_until - now()), -1)::float8
             FROM scheduled_jobs WHERE id = $1",
        )
        .bind(id)
        .fetch_one(pool)
        .await
        .unwrap()
    }

    /// Called from the claim test. A claimed row stays leased while the process holds it (renewed),
    /// a failed try waits its retry time, and a row given back at shutdown is free at once.
    ///
    /// `give_back` drains every row the process holds: only this test claims in the core test
    /// process, so a new core test that claims must run inside this one.
    async fn held_rows_are_renewed_retried_and_given_back(pool: &PgPool, gid: i64) {
        clean(pool, gid).await;
        let id = enqueue(pool, gid, "backup_load", Value::Null, oldest(1))
            .await
            .unwrap();
        let got = claim_in(pool, 1, Lane::Heavy, Some(gid), &[])
            .await
            .unwrap();
        assert_eq!(got[0].id, id);
        // 58 s of the lease went by while the job ran: renewing sets it back to the full lease, so
        // the row is not claimed a second time under the job that still runs.
        sqlx::query(
            "UPDATE scheduled_jobs SET locked_until = now() + interval '2 seconds' WHERE id = $1",
        )
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
        renew(pool).await.unwrap();
        assert!(lease_left(pool, id).await > 50.0);
        // A failed try waits its retry time, not the lease; a guard's wait is not a try.
        retry(pool, id, 10, true).await.unwrap();
        let left = lease_left(pool, id).await;
        assert!((5.0..=10.0).contains(&left), "{left}");
        renew(pool).await.unwrap();
        assert!(
            lease_left(pool, id).await < 11.0,
            "a retry row is not held any more"
        );
        sqlx::query("UPDATE scheduled_jobs SET locked_until = NULL WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
        let again = claim_in(pool, 1, Lane::Heavy, Some(gid), &[])
            .await
            .unwrap();
        assert_eq!(again[0].attempts, 2);
        retry(pool, id, 10, false).await.unwrap();
        sqlx::query("UPDATE scheduled_jobs SET locked_until = NULL WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
        let third = claim_in(pool, 1, Lane::Heavy, Some(gid), &[])
            .await
            .unwrap();
        assert_eq!(third[0].attempts, 2, "a held back look is not counted");
        // Shutdown: the lease ends at once and the try is not counted.
        assert!(lease_left(pool, id).await > 50.0);
        let n = give_back(pool).await.unwrap();
        assert!(n >= 1);
        assert!(lease_left(pool, id).await < 0.0);
        let back = claim_in(pool, 1, Lane::Heavy, Some(gid), &[])
            .await
            .unwrap();
        assert_eq!(back[0].attempts, 2);
        // A task that ended without finishing its row (a panic) stops renewing it: the lease ends.
        forget(&[id]);
        sqlx::query(
            "UPDATE scheduled_jobs SET locked_until = now() + interval '2 seconds' WHERE id = $1",
        )
        .bind(id)
        .execute(pool)
        .await
        .unwrap();
        renew(pool).await.unwrap();
        assert!(lease_left(pool, id).await < 3.0);
        clean(pool, gid).await;
    }

    #[test]
    fn retries_start_in_seconds_and_grow() {
        assert_eq!(
            [1, 2, 3, 4, 5, 9].map(|n| retry_in(Lane::Urgent, n)),
            [2, 10, 30, 30, 30, 30]
        );
        assert_eq!(
            [1, 2, 3, 4, 5].map(|n| retry_in(Lane::Heavy, n)),
            [10, 60, 300, 900, 900]
        );
        assert_eq!(retry_in(Lane::Light, 0), 10);
        assert_eq!(Lane::of("panic_start"), Lane::Urgent);
        assert_eq!(Lane::of("backup_load"), Lane::Heavy);
        assert_eq!(Lane::of("unban"), Lane::Light);
        assert_eq!(Lane::of("lock"), Lane::Protect);
        // A lockdown's disconnect waits for no member walk.
        assert_eq!(Lane::of("temp_voice_disconnect"), Lane::Urgent);
    }

    /// Called from the claim test. An ask while a job waits for its retry makes no second job: the
    /// waiting one becomes the ask. A job that runs does not count, so one more runs after it.
    async fn a_waiting_retry_is_the_pending_job(pool: &PgPool, gid: i64) {
        const KIND: &str = "backup_load";
        clean(pool, gid).await;
        type Row = (i64, i32, bool, Value, f64);
        let rows = || async {
            let q = "SELECT id, attempts, waiting, payload, extract(epoch FROM coalesce(locked_until, run_at) - now())::float8
                     FROM scheduled_jobs WHERE guild_id = $1 ORDER BY id";
            let r: Vec<Row> = sqlx::query_as(q).bind(gid).fetch_all(pool).await.unwrap();
            r
        };
        let claim = || async {
            let got = claim_in(pool, 5, Lane::Heavy, Some(gid), &[]).await;
            got.unwrap()
        };
        enqueue_once(pool, gid, KIND, oldest(1)).await.unwrap();
        enqueue_once(pool, gid, KIND, oldest(1)).await.unwrap();
        let first = claim().await;
        assert_eq!(first.len(), 1);
        save_cursor(pool, first[0].id, 77).await.unwrap();
        retry(pool, first[0].id, 900, true).await.unwrap();
        // An ask for a later time leaves the retry where it is.
        enqueue_once(pool, gid, KIND, now() + 3600).await.unwrap();
        let r = rows().await;
        assert_eq!(r.len(), 1, "a second job beside the waiting one: {r:?}");
        assert!(r[0].4 > 800.0 && r[0].4 <= 900.0, "{r:?}");
        sqlx::query("UPDATE scheduled_jobs SET payload = '{\"user\": \"5\"}' WHERE id = $1")
            .bind(r[0].0)
            .execute(pool)
            .await
            .unwrap();
        let found = of_user(pool, gid, KIND, 5).await.unwrap();
        assert_eq!(found.map(|f| f.0), Some(r[0].0), "not seen as pending");
        // An ask for now moves it up, as a new job: all tries, from the first page.
        enqueue_once(pool, gid, KIND, oldest(1)).await.unwrap();
        let r = rows().await;
        assert_eq!((r.len(), r[0].0), (1, first[0].id));
        assert_eq!(
            (r[0].1, r[0].2, &r[0].3),
            (0, false, &serde_json::json!({}))
        );
        let again = claim().await;
        assert_eq!(again.len(), 1);
        // It runs now: a change made meanwhile needs one more run after it, and only one.
        enqueue_once(pool, gid, KIND, now() + 3600).await.unwrap();
        enqueue_once(pool, gid, KIND, now() + 3600).await.unwrap();
        assert_eq!(rows().await.len(), 2);
        forget(&[again[0].id]);
        clean(pool, gid).await;
    }

    /// Called from the claim test. The jobs of a server Brim left wait, and run when it is back.
    async fn a_left_servers_jobs_wait(pool: &PgPool, gid: i64) {
        clean(pool, gid).await;
        enqueue(pool, gid, "backup_load", Value::Null, oldest(1))
            .await
            .unwrap();
        let mark = "INSERT INTO guild_left (guild_id) VALUES ($1)";
        sqlx::query(mark).bind(gid).execute(pool).await.unwrap();
        let claim = || claim_in(pool, 1, Lane::Heavy, Some(gid), &[]);
        let got = claim().await.unwrap();
        let clear = "DELETE FROM guild_left WHERE guild_id = $1";
        sqlx::query(clear).bind(gid).execute(pool).await.unwrap();
        assert!(got.is_empty(), "a job ran for a server Brim left");
        assert_eq!(claim().await.unwrap().len(), 1);
        clean(pool, gid).await;
    }

    /// Called from the claim test. A server the worker still runs a job for is skipped, and its
    /// rows are claimed once it is free; a row is never handed out twice.
    async fn busy_servers_are_skipped(pool: &PgPool, gid: i64) {
        let other = gid + 5;
        clean(pool, other).await;
        for g in [gid, other] {
            enqueue(pool, g, "backup_load", Value::Null, oldest(1))
                .await
                .unwrap();
        }
        let guilds = |v: Vec<Job>| -> Vec<i64> { v.into_iter().map(|j| j.guild_id).collect() };
        // My rows are the oldest, so one row is mine: the other server's, as the first is skipped.
        let first = claim_in(pool, 1, Lane::Heavy, None, &[gid]).await.unwrap();
        assert_eq!(guilds(first), [other]);
        let freed = claim_in(pool, 1, Lane::Heavy, Some(gid), &[])
            .await
            .unwrap();
        let freed_id = freed[0].id;
        assert_eq!(guilds(freed), [gid], "the skipped server's row waited");
        let again = claim_in(pool, 1, Lane::Heavy, Some(other), &[])
            .await
            .unwrap();
        assert!(again.is_empty(), "a leased row is not handed out twice");
        // A row given back is free at once and the try is not counted.
        release(pool, &[freed_id]).await.unwrap();
        let back = claim_in(pool, 1, Lane::Heavy, Some(gid), &[])
            .await
            .unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].attempts, 1);
        clean(pool, other).await;
        clean(pool, gid).await;
    }

    /// Called from the claim test. Old form rows wait behind newer important rows, and are claimed
    /// when nothing else is due: a flood of form answers does not starve and does not block.
    async fn form_kinds_go_last(pool: &PgPool, gid: i64) {
        for k in ["form_response", "form_roles", "form_ticket"] {
            enqueue(pool, gid, k, Value::Null, oldest(1)).await.unwrap();
        }
        for k in ["backup_load", "giveaway_end", "verify_sweep"] {
            enqueue(pool, gid, k, Value::Null, oldest(5)).await.unwrap();
        }
        let kinds = |v: Vec<Job>| -> Vec<String> {
            let mut k: Vec<_> = v
                .into_iter()
                .filter(|j| j.guild_id == gid)
                .map(|j| j.kind)
                .collect();
            k.sort();
            k
        };
        let first = kinds(
            claim_in(pool, 3, Lane::Heavy, Some(gid), &[])
                .await
                .unwrap(),
        );
        assert_eq!(first, ["backup_load", "giveaway_end", "verify_sweep"]);
        let then = kinds(
            claim_in(pool, 3, Lane::Heavy, Some(gid), &[])
                .await
                .unwrap(),
        );
        assert_eq!(then, ["form_response", "form_roles", "form_ticket"]);
        clean(pool, gid).await;
    }

    /// Called from the claim test. A lock, unlock, panic end or raid punishment is claimed by a worker
    /// of its own, not after older light rows of the same server (P11).
    async fn protection_has_its_own_lane(pool: &PgPool, gid: i64) {
        for k in ["unban", "case_log"] {
            enqueue(pool, gid, k, Value::Null, oldest(1)).await.unwrap();
        }
        for k in PROTECT {
            enqueue(pool, gid, k, Value::Null, oldest(5)).await.unwrap();
        }
        for (lane, want) in [
            (Lane::Light, ["unban", "case_log"].as_slice()),
            (Lane::Protect, &PROTECT),
        ] {
            let got = claim_in(pool, 20, lane, Some(gid), &[]).await.unwrap();
            // Rows of one time come in any order.
            let (mut got, mut want): (Vec<_>, Vec<_>) =
                (got.into_iter().map(|j| j.kind).collect(), want.to_vec());
            got.sort();
            want.sort();
            assert_eq!(got, want);
        }
        clean(pool, gid).await;
    }

    /// Called from the claim test. An urgent job's outage retry does not count, but only while the
    /// job is younger than the cap; then the caller counts it.
    async fn an_outage_retry_is_not_counted_until_the_cap(pool: &PgPool, gid: i64) {
        let id = enqueue(pool, gid, "panic_start", Value::Null, oldest(1))
            .await
            .unwrap();
        let got = claim_in(pool, 1, Lane::Urgent, Some(gid), &[])
            .await
            .unwrap();
        assert_eq!(got[0].attempts, 1);
        // `oldest` is far in the past: past the cap.
        assert!(!retry_free(pool, id, 0, URGENT_OUTAGE_SECS, None)
            .await
            .unwrap());
        sqlx::query("UPDATE scheduled_jobs SET run_at = now(), locked_until = NULL WHERE id = $1")
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
        claim_in(pool, 1, Lane::Urgent, Some(gid), &[])
            .await
            .unwrap();
        // A walk that saved no new place counts; one that did does not.
        let before = serde_json::json!({});
        assert!(!retry_free(pool, id, 0, WALK_SECS, Some(&Value::Null))
            .await
            .unwrap());
        save_cursor(pool, id, 5).await.unwrap();
        assert!(retry_free(pool, id, 0, WALK_SECS, Some(&before))
            .await
            .unwrap());
        let tries: i32 = sqlx::query_scalar("SELECT attempts FROM scheduled_jobs WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
        assert_eq!(tries, 1, "the outage try was not counted");
        clean(pool, gid).await;
    }

    async fn each_lane_claims_only_its_kinds(pool: &PgPool, gid: i64) {
        for k in ["unban", "backup_load", "panic_start"] {
            enqueue(pool, gid, k, Value::Null, oldest(1)).await.unwrap();
        }
        let kinds = |v: Vec<Job>| -> Vec<String> {
            v.into_iter()
                .filter(|j| j.guild_id == gid)
                .map(|j| j.kind)
                .collect()
        };
        assert_eq!(
            kinds(claim_due(pool, 1, Lane::Heavy).await.unwrap()),
            ["backup_load"]
        );
        assert_eq!(
            kinds(claim_due(pool, 1, Lane::Urgent).await.unwrap()),
            ["panic_start"]
        );
        assert_eq!(
            kinds(claim_due(pool, 1, Lane::Light).await.unwrap()),
            ["unban"]
        );
        clean(pool, gid).await;
    }

    /// Future jobs only, so the claim test never takes them.
    /// A job Secure my account marked `undone` while it was claimed is never claimed again: the next
    /// claim after its lease deletes it, and a job still under a lease (running) is left to end.
    /// An urgent kind: the light lane tests claim without a server filter.
    #[tokio::test]
    async fn an_undone_job_is_never_claimed_again() {
        let Some((pool, gid)) = setup(9).await else {
            return;
        };
        let (live, ended, plain) = (
            enqueue(&pool, gid, "nuke_revert", Value::Null, oldest(1))
                .await
                .unwrap(),
            enqueue(&pool, gid, "nuke_revert", Value::Null, oldest(2))
                .await
                .unwrap(),
            enqueue(&pool, gid, "nuke_revert", Value::Null, oldest(3))
                .await
                .unwrap(),
        );
        sqlx::query("UPDATE scheduled_jobs SET undone = true, locked_until = now() + interval '1 minute' WHERE id = $1")
            .bind(live).execute(&pool).await.unwrap();
        sqlx::query("UPDATE scheduled_jobs SET undone = true, locked_until = now() - interval '1 second' WHERE id = $1")
            .bind(ended).execute(&pool).await.unwrap();
        let got = claim_in(&pool, 10, Lane::Urgent, Some(gid), &[])
            .await
            .unwrap();
        assert_eq!(got.iter().map(|j| j.id).collect::<Vec<_>>(), [plain]);
        let left: Vec<i64> =
            sqlx::query_scalar("SELECT id FROM scheduled_jobs WHERE guild_id = $1 ORDER BY id")
                .bind(gid)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(left, [live, plain]);
        forget(&[plain]);
        clean(&pool, gid).await;
    }

    #[tokio::test]
    async fn of_user_finds_only_their_job() {
        let Some((pool, gid)) = setup(4).await else {
            return;
        };
        let at = now() + 600;
        let job = serde_json::json!({"user": 42});
        enqueue(&pool, gid, "v", job.clone(), at).await.unwrap();
        assert!(of_user(&pool, gid, "v", 43).await.unwrap().is_none());
        let (_, run_at, payload) = of_user(&pool, gid, "v", 42).await.unwrap().unwrap();
        assert_eq!((run_at, payload), (at, job));
        clean(&pool, gid).await;
    }

    #[tokio::test]
    async fn cancel_user_keeps_other_users_and_the_new_job() {
        let Some((pool, gid)) = setup(5).await else {
            return;
        };
        let at = now() + 600;
        let user = |u: u64| serde_json::json!({ "user": u });
        enqueue(&pool, gid, "unban", user(42), at).await.unwrap();
        enqueue(&pool, gid, "unban", user(43), at).await.unwrap();
        enqueue(&pool, gid, "timeout_renew", user(42), at)
            .await
            .unwrap();
        let new = enqueue(&pool, gid, "unban", user(42), at).await.unwrap();
        assert_eq!(
            cancel_user(&pool, gid, &["unban"], 42, Some(new))
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            of_user(&pool, gid, "unban", 42).await.unwrap().unwrap().0,
            new
        );
        assert!(of_user(&pool, gid, "unban", 43).await.unwrap().is_some());
        assert!(of_user(&pool, gid, "timeout_renew", 42)
            .await
            .unwrap()
            .is_some());
        assert_eq!(
            cancel_user(&pool, gid, &["unban"], 42, None).await.unwrap(),
            1
        );
        assert!(of_user(&pool, gid, "unban", 42).await.unwrap().is_none());
        clean(&pool, gid).await;
    }

    /// Called from the claim test: claim_due takes every guild's rows, so it cannot run in parallel.
    async fn lease_expiry_and_replace(pool: &PgPool, gid: i64) {
        let pool = pool.clone();
        enqueue(&pool, gid, "x", Value::Null, oldest(1))
            .await
            .unwrap();
        let first = claim_due(&pool, 1, Lane::Light).await.unwrap();
        assert!(first.iter().any(|j| j.guild_id == gid && j.attempts == 1));
        // Simulate a crash: the claimer never finished and the lease ran out.
        sqlx::query("UPDATE scheduled_jobs SET locked_until = now() - interval '1 second' WHERE guild_id=$1")
            .bind(gid)
            .execute(&pool)
            .await
            .unwrap();
        let second = claim_due(&pool, 1, Lane::Light).await.unwrap();
        assert!(second.iter().any(|j| j.guild_id == gid && j.attempts == 2));
        clean(&pool, gid).await;

        replace(&pool, gid, "p", Value::from(1), now() + 60)
            .await
            .unwrap();
        replace(&pool, gid, "p", Value::from(2), now() + 120)
            .await
            .unwrap();
        let p: Vec<_> = pending(&pool, "p")
            .await
            .unwrap()
            .into_iter()
            .filter(|r| r.0 == gid)
            .collect();
        assert_eq!(p.len(), 1);
        assert_eq!(p[0].1, Value::from(2));
        clean(&pool, gid).await;
    }

    #[tokio::test]
    async fn expiry_flips_only_expired_cases() {
        let Some((pool, gid)) = setup(3).await else {
            return;
        };
        for (no, expiry) in [
            (1, "now() - interval '1 hour'"),
            (2, "now() + interval '1 hour'"),
            (3, "NULL"),
        ] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "INSERT INTO cases (guild_id, case_no, kind, user_id, mod_id, expires_at)
                 VALUES ($1, $2, 'warn', 1, 1, {expiry})"
            )))
            .bind(gid)
            .bind(no)
            .execute(&pool)
            .await
            .unwrap();
        }
        expire_cases(&pool).await.unwrap();
        let rows: Vec<(i32, bool)> =
            sqlx::query_as("SELECT case_no, active FROM cases WHERE guild_id=$1 ORDER BY case_no")
                .bind(gid)
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(rows, [(1, false), (2, true), (3, true)]);
        clean(&pool, gid).await;
    }

    /// An end job that failed before waits for its retry time; "End panic" does not wait for it.
    #[tokio::test]
    async fn end_panic_now_does_not_wait_for_a_retry() {
        let Some((pool, gid)) = setup(77).await else {
            return;
        };
        let id = enqueue(&pool, gid, "panic_end", serde_json::json!({}), now() + 3600)
            .await
            .unwrap();
        retry(&pool, id, 900, false).await.unwrap();
        assert!(end_panic_now(&pool, gid, 1).await.unwrap());
        let due: bool = sqlx::query_scalar(
            "SELECT run_at <= now() AND (locked_until IS NULL OR locked_until <= now()) AND NOT waiting
             FROM scheduled_jobs WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(due);
        clean(&pool, gid).await;
    }
}
