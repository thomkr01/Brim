//! The time limit to verify: the one place that starts it, starts it again and decides who may be
//! removed at its end.
//!
//! A member is removed only when, for one whole limit without a break, they were in the server,
//! could see and read the verification channel with a Verify button that works and a role Brim may
//! give, Brim was connected, and no quarantine, timeout, server-wide lock or running setup stood in the way.
//! Never a bot, someone with a permit, someone with the role, or someone who waits for staff.
//!
//! The job's payload holds `from`: since when all of that is true. Whatever breaks it moves `from`
//! ([`again`], [`on_member_update`]), and [`judge`] looks at all of it once more at the end. A
//! failed read is a break too: it never removes anybody.
use super::{no_way_in, panel, Way, CLOSED_WAIT};
use crate::app::{now_secs, App};
use anyhow::Result;
use brim_automod::join::FailAction;
use brim_core::{jobs, permits::Level};
use serde_json::json;
use sqlx::PgPool;
use twilight_model::{
    gateway::{payload::incoming::MemberUpdate, ShardId},
    guild::Member,
    id::{
        marker::{GuildMarker, UserMarker},
        Id,
    },
};

pub(crate) const DEADLINE: &str = "verify_deadline";
/// How often Brim looks if a member who waits for staff is still there and has the role.
const STAFF_LOOK: i64 = 86_400;
/// A connection that is gone for longer than this starts the limits again. A shorter one only
/// makes them longer: Discord ends each connection now and then, and a long limit must end too.
pub(crate) const SHORT_GAP: i64 = 60;

/// Starts the limit of a member at `from`, in place of the ones of earlier joins.
pub(super) async fn start(
    pool: &PgPool,
    g: i64,
    user: Id<UserMarker>,
    (from, limit): (i64, i64),
    timeout: Option<i64>,
) -> Result<()> {
    let (from, paused) = past_timeout(from, timeout);
    let job = json!({"user": user.get(), "from": from, "paused_until": paused});
    let mut tx = pool.begin().await?;
    jobs::cancel_user(&mut *tx, g, &[DEADLINE], user.get(), None).await?;
    jobs::enqueue(&mut *tx, g, DEADLINE, job, from + limit).await?;
    tx.commit().await?;
    Ok(())
}

/// A timed out member cannot press Verify: the time starts at the end of the timeout.
fn past_timeout(from: i64, timeout: Option<i64>) -> (i64, Option<i64>) {
    let timeout = timeout.filter(|t| *t > from);
    (timeout.unwrap_or(from), timeout)
}

/// Whose limits.
pub(crate) enum Who {
    All,
    Shard(ShardId),
    Server(i64),
    Member(i64, u64),
}

/// These members get their whole time from now on: `limit` seconds, or as long as each limit was.
/// One that starts later (after a timeout, at a reminder) stays.
pub(crate) async fn again<'e>(
    db: impl sqlx::PgExecutor<'e>,
    who: Who,
    limit: Option<i64>,
) -> sqlx::Result<()> {
    let (guild, user, shard) = match who {
        Who::All => (None, None, None),
        Who::Shard(s) => (None, None, Some(s)),
        Who::Server(g) => (Some(g), None, None),
        Who::Member(g, u) => (Some(g), Some(u.to_string()), None),
    };
    sqlx::query(
        "UPDATE scheduled_jobs SET
             run_at = now() + make_interval(secs => coalesce($2::float8, greatest(0,
                 extract(epoch FROM run_at)::float8 - (payload->>'from')::float8))),
             payload = payload || jsonb_build_object('from', ceil(extract(epoch FROM now()))::bigint)
         WHERE kind = $1 AND payload->>'staff' IS NULL
           AND coalesce((payload->>'from')::float8, 0) <= extract(epoch FROM now())
           AND ($3::bigint IS NULL OR guild_id = $3) AND ($4::text IS NULL OR payload->>'user' = $4)
           AND ($5::bigint IS NULL OR (guild_id >> 22) % $5 = $6)",
    )
    .bind(DEADLINE)
    .bind(limit.map(|l| l as f64))
    .bind(guild)
    .bind(user)
    .bind(shard.map(|s| i64::from(s.total())))
    .bind(shard.map(|s| i64::from(s.number())))
    .execute(db)
    .await?;
    Ok(())
}

/// Who may see the channel changed: what was noted of each member's sight counts no more.
pub(super) async fn sight_changed(pool: &PgPool, g: i64) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE scheduled_jobs SET payload = payload - 'sees' WHERE guild_id = $1 AND kind = $2",
    )
    .bind(g)
    .bind(DEADLINE)
    .execute(pool)
    .await?;
    Ok(())
}

/// The limit and its start move by `secs` for this member.
pub(super) async fn later(pool: &PgPool, g: i64, user: u64, secs: i64) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE scheduled_jobs SET run_at = run_at + make_interval(secs => $4::float8),
                payload = payload || jsonb_build_object('from', (payload->>'from')::bigint + $4)
         WHERE guild_id = $1 AND kind = $2 AND payload->>'user' = $3 AND payload->>'staff' IS NULL",
    )
    .bind(g)
    .bind(DEADLINE)
    .bind(user.to_string())
    .bind(secs)
    .execute(pool)
    .await?;
    Ok(())
}

/// A joiner must verify, with a time limit or without. Their leave gets no goodbye.
pub(super) async fn waits(
    pool: &PgPool,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO verify_waiting (guild_id, user_id) VALUES ($1, $2)
         ON CONFLICT (guild_id, user_id) DO UPDATE SET at = now()",
    )
    .bind(gid.get() as i64)
    .bind(user.get() as i64)
    .execute(pool)
    .await?;
    Ok(())
}

/// They passed, or staff gave them the role.
pub(super) async fn waits_no_more(
    pool: &PgPool,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM verify_waiting WHERE guild_id = $1 AND user_id = $2")
        .bind(gid.get() as i64)
        .bind(user.get() as i64)
        .execute(pool)
        .await?;
    Ok(())
}

/// Verification is off: nobody has a limit. Who is here then gets the role when it is on again, but
/// not who waits for staff.
pub(super) async fn drop_all(pool: &PgPool, g: i64) -> sqlx::Result<()> {
    sqlx::query(
        "WITH waits AS (DELETE FROM verify_waiting WHERE guild_id = $1)
         DELETE FROM scheduled_jobs WHERE guild_id = $1 AND kind = $2 AND payload->>'staff' IS NULL",
    )
    .bind(g)
    .bind(DEADLINE)
    .execute(pool)
    .await?;
    Ok(())
}

/// The website's check put the member on hold: no time runs, until staff give the role or they
/// leave. The row stays, so nothing starts a new limit.
pub(super) async fn wait_for_staff(pool: &PgPool, g: i64, user: Id<UserMarker>) -> Result<()> {
    let job = json!({"user": user.get(), "staff": true});
    let mut tx = pool.begin().await?;
    jobs::cancel_user(&mut *tx, g, &[DEADLINE], user.get(), None).await?;
    jobs::enqueue(&mut *tx, g, DEADLINE, job, now_secs() + STAFF_LOOK).await?;
    tx.commit().await?;
    Ok(())
}

/// Whether the member waits for staff ([`wait_for_staff`]): no give to many members lets them in, and
/// neither does verifying again.
pub(super) async fn waits_for_staff(pool: &PgPool, g: i64, user: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM scheduled_jobs WHERE guild_id = $1 AND kind = $2
                          AND payload->>'user' = $3 AND payload->>'staff' = 'true')",
    )
    .bind(g)
    .bind(DEADLINE)
    .bind(user.to_string())
    .fetch_one(pool)
    .await
}

/// The bot starts: it was down, and what happened meanwhile it does not know. Before the first job
/// runs.
pub(crate) async fn after_downtime(tx: &mut sqlx::PgConnection) -> sqlx::Result<()> {
    again(&mut *tx, Who::All, None).await?;
    sqlx::query("UPDATE bot_seen SET at = now()")
        .execute(tx)
        .await?;
    Ok(())
}

/// A shard was not connected to Discord from `since` (unix seconds) up until now. In a `new`
/// session Discord sends nothing of what happened meanwhile.
pub(crate) async fn stood_still(
    pool: &PgPool,
    since: i64,
    new: bool,
    shard: ShardId,
) -> sqlx::Result<()> {
    stood_still_in(&mut *pool.acquire().await?, since, new, shard).await
}

/// One server was not available at Discord and is there again ([`crate::gap::server_back`]).
pub(crate) async fn server_back(pool: &PgPool, gid: Id<GuildMarker>) {
    if let Err(e) = again(pool, Who::Server(gid.get() as i64), None).await {
        tracing::warn!(?e, %gid, "starting the verification time limits again failed");
    }
    crate::gap::server_over(gid);
}

pub(super) async fn stood_still_in(
    db: &mut sqlx::PgConnection,
    since: i64,
    new: bool,
    shard: ShardId,
) -> sqlx::Result<()> {
    if new || now_secs() - since > SHORT_GAP {
        return again(db, Who::Shard(shard), None).await;
    }
    sqlx::query(
        "UPDATE scheduled_jobs j SET run_at = run_at + make_interval(secs => gap.secs),
                payload = payload || jsonb_build_object('from', (payload->>'from')::bigint + gap.secs::bigint)
         FROM (SELECT id, ceil(greatest(0, extract(epoch FROM now())
                   - greatest($2::float8, (payload->>'from')::float8)))::float8 AS secs
               FROM scheduled_jobs WHERE kind = $1 AND payload->>'staff' IS NULL
                 AND (guild_id >> 22) % $3 = $4) gap
         WHERE j.id = gap.id",
    )
    .bind(DEADLINE)
    .bind(since as f64)
    .bind(i64::from(shard.total()))
    .bind(i64::from(shard.number()))
    .execute(db)
    .await?;
    Ok(())
}

/// A timeout starts, changes or is lifted early, or a role change shows or hides the channel.
pub async fn on_member_update(app: &App, m: &MemberUpdate) -> Result<()> {
    let cfg = app.cfg(m.guild_id.get()).await?;
    let v = &cfg.verification;
    if !v.enabled || m.roles.iter().any(|r| v.roles.contains(r)) {
        return Ok(());
    }
    let g = m.guild_id.get() as i64;
    let user = m.user.id;
    // Also one that a worker took: it reads its row again before it removes anybody.
    let row: Option<(serde_json::Value,)> = sqlx::query_as(
        "SELECT payload FROM scheduled_jobs
         WHERE guild_id = $1 AND kind = $2 AND payload->>'user' = $3 AND payload->>'staff' IS NULL
         ORDER BY run_at LIMIT 1",
    )
    .bind(g)
    .bind(DEADLINE)
    .bind(user.get().to_string())
    .fetch_optional(&app.pool)
    .await?;
    let Some((job,)) = row else {
        return Ok(());
    };
    let now = now_secs();
    let old = job["paused_until"].as_i64().filter(|t| *t > now);
    let timeout = m.communication_disabled_until.map(|t| t.as_secs());
    let timeout = timeout.filter(|t| *t > now);
    if timeout != old {
        let from = timeout.unwrap_or(now);
        set(app, g, user, json!({"paused_until": timeout})).await?;
        begin(app, g, user, from, v.verify.time_limit_ms / 1000).await?;
    }
    let sees = panel::roles_see(app, m.guild_id, user, &m.roles).await?;
    let before = match job["sees"].as_bool() {
        Some(b) => b,
        None => panel::roles_see(app, m.guild_id, user, &[]).await?,
    };
    if sees && !before {
        again(&app.pool, Who::Member(g, user.get()), None).await?;
    }
    if job["sees"] != json!(sees) {
        set(app, g, user, json!({"sees": sees})).await?;
    }
    Ok(())
}

/// Notes `what` in the member's limit.
async fn set(app: &App, g: i64, user: Id<UserMarker>, what: serde_json::Value) -> Result<()> {
    sqlx::query(
        "UPDATE scheduled_jobs SET payload = payload || $4
         WHERE guild_id = $1 AND kind = $2 AND payload->>'user' = $3",
    )
    .bind(g)
    .bind(DEADLINE)
    .bind(user.get().to_string())
    .bind(what)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// The member's time starts at `from`, whenever it did before.
async fn begin(app: &App, g: i64, user: Id<UserMarker>, from: i64, limit: i64) -> Result<()> {
    sqlx::query(
        "UPDATE scheduled_jobs SET run_at = to_timestamp($4::float8),
                payload = payload || jsonb_build_object('from', $5::bigint)
         WHERE guild_id = $1 AND kind = $2 AND payload->>'user' = $3 AND payload->>'staff' IS NULL",
    )
    .bind(g)
    .bind(DEADLINE)
    .bind(user.get().to_string())
    .bind((from + limit) as f64)
    .bind(from)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// What a limit that ran out leads to.
pub(super) enum Next {
    /// The member needs no limit any more.
    Done,
    /// The time counts from here (seconds), so the limit ends later; with the end of a timeout.
    From(i64, Option<i64>),
    /// Staff decide.
    Staff,
    Remove(Box<Member>),
}

/// Whether the member of this limit may be removed now: the rule at the top of this file.
pub(super) async fn judge(app: &App, gid: Id<GuildMarker>, job: &jobs::Job) -> Result<Next> {
    let user = Id::new(crate::scheduler::need(&job.payload, "user")?);
    let g = gid.get() as i64;
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    let Some(member) = crate::http_err::member(&app.http, gid, user).await? else {
        return Ok(Next::Done);
    };
    let verified = member.roles.iter().any(|r| v.roles.contains(r));
    if member.user.bot || verified {
        return Ok(Next::Done);
    }
    // Anyone with a permit is staff, and staff are never removed for not verifying (permits, not
    // Discord permissions, decide).
    let owner = app.guild_info(gid).await?.owner;
    if app.level(gid, owner, user).await? != Level::None {
        return Ok(Next::Done);
    }
    // Before the switches: a hold has no time limit, so it does not end with the limits.
    if job.payload["staff"] == true {
        return Ok(Next::Staff);
    }
    if !v.enabled || v.verify.on_fail == FailAction::Nothing {
        return Ok(Next::Done);
    }
    let now = now_secs();
    let limit = v.verify.time_limit_ms / 1000;
    // Something stands in the way now. A short limit waits a while, or Brim looks all the time.
    let wait = Ok(Next::From(now + (CLOSED_WAIT - limit).max(0), None));
    let setup = brim_core::setup_run::busy_until(&app.pool, g).await?;
    let held = crate::antinuke::quarantine_kind(app, gid, user).await? == Some(false);
    if held || setup.is_some_and(|t| t >= now) || passed(app, g, gid, user).await? {
        return wait;
    }
    // A job from before the rule had a start, or a member who left and came back, or a timeout or a
    // setup that Brim did not hear of. The limit may be longer now than at the start.
    let timeout = member.communication_disabled_until.map(|t| t.as_secs());
    let joined = member.joined_at.map(|t| t.as_secs());
    let from = job.payload["from"].as_i64().unwrap_or(now);
    let from = from.max(joined.unwrap_or(0)).max(setup.unwrap_or(0));
    let (from, paused) = past_timeout(from, timeout);
    if now < from + limit {
        return Ok(Next::From(from, paused.filter(|t| *t > now)));
    }
    if no_way_in(app, gid).await? == Way::Shut || !panel::seen_by(app, gid, &member).await? {
        return wait;
    }
    Ok(Next::Remove(Box::new(member)))
}

/// The member solved the check, and the role is still on its way (a full queue, a Discord error).
async fn passed(app: &App, g: i64, gid: Id<GuildMarker>, user: Id<UserMarker>) -> Result<bool> {
    if super::given::passed_lately(gid, user) {
        return Ok(true);
    }
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'verify_grant'
           AND payload->>'user' = $2)",
    )
    .bind(g)
    .bind(user.get().to_string())
    .fetch_one(&app.pool)
    .await?)
}

/// Nothing moved the limit since the worker took it. Right before the removal.
pub(super) async fn unmoved(app: &App, job: &jobs::Job) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM scheduled_jobs WHERE id = $1 AND NOT undone
           AND run_at <= now() AND payload->'from' IS NOT DISTINCT FROM $2::jsonb->'from')",
    )
    .bind(job.id)
    .bind(&job.payload)
    .fetch_one(&app.pool)
    .await?)
}

/// Gives the job back with a new start; one that was moved further meanwhile stays there. The row
/// itself is moved: a second one beside it would act at the old time after a crash.
pub(super) async fn put(
    app: &App,
    gid: Id<GuildMarker>,
    job: &jobs::Job,
    from: i64,
    paused: Option<i64>,
) -> Result<()> {
    let limit = app.cfg(gid.get()).await?.verification.verify.time_limit_ms / 1000;
    sqlx::query(
        "UPDATE scheduled_jobs SET
             run_at = to_timestamp(greatest((payload->>'from')::float8, $2::float8) + $3::float8),
             payload = payload || jsonb_build_object('paused_until', $4::bigint,
                 'from', greatest((payload->>'from')::bigint, $2::bigint)),
             locked_until = NULL, waiting = false, attempts = 0
         WHERE id = $1",
    )
    .bind(job.id)
    .bind(from)
    .bind(limit)
    .bind(paused)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// Looks again tomorrow at a member who waits for staff.
pub(super) async fn put_staff(app: &App, job: &jobs::Job) -> Result<()> {
    sqlx::query(
        "UPDATE scheduled_jobs SET run_at = now() + make_interval(secs => $2::float8),
                locked_until = NULL, waiting = false, attempts = 0 WHERE id = $1",
    )
    .bind(job.id)
    .bind(STAFF_LOOK as f64)
    .execute(&app.pool)
    .await?;
    Ok(())
}
