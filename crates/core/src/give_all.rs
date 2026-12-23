//! "Give a role to everyone" (Channel Setup > Roles > Advanced): Trusted Admin and above give one
//! role to every member, to humans or bots only, or to the members with another role. The bot runs
//! it as the heavy job [`KIND`], which pages the members, saves its place with its counts and
//! waits while Brim protects the server. One run per server; a second start while one runs is
//! refused.
use crate::jobs;
use serde::{Deserialize, Serialize};
use sqlx::PgPool;

/// The heavy job of a run.
pub const KIND: &str = "role_give_all";

/// Who gets the role.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, sqlx::Type)]
#[serde(rename_all = "lowercase")]
#[sqlx(type_name = "text", rename_all = "lowercase")]
pub enum Who {
    All,
    Humans,
    Bots,
    /// The members with the run's `with_role`.
    Role,
}

impl Who {
    /// Whether a member with these facts is one the run gives the role to.
    pub fn takes(self, bot: bool, roles: &[u64], with_role: Option<u64>) -> bool {
        match self {
            Who::All => true,
            Who::Humans => !bot,
            Who::Bots => bot,
            Who::Role => with_role.is_some_and(|r| roles.contains(&r)),
        }
    }
}

/// A run as the dashboard shows it. `state`: running, done, stopped or failed.
#[derive(Debug, Serialize, sqlx::FromRow)]
pub struct Run {
    /// The run's number: a new run starts the page's progress bar again.
    pub no: i64,
    /// Ids as text: JavaScript numbers lose the last digits of a Discord id.
    pub role_id: String,
    pub who: Who,
    pub with_role: Option<String>,
    pub state: String,
    pub total: i64,
    pub seen: i64,
    pub given: i64,
    pub had: i64,
    pub quarantined: i64,
    /// Members a join raid caught: skipped, as the verification grant skips them.
    pub raiders: i64,
    pub refused: i64,
    pub why: Option<String>,
}

/// The counts of one page of members.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub seen: i64,
    pub given: i64,
    pub had: i64,
    pub quarantined: i64,
    pub raiders: i64,
    pub refused: i64,
}

/// Starts a run and queues its job, which names the run by its number; none while one runs
/// already. `total`: the members now, for the progress bar.
pub async fn start(
    pool: &PgPool,
    guild: i64,
    role: i64,
    who: Who,
    with_role: Option<i64>,
    by: i64,
    total: i64,
) -> sqlx::Result<Option<i64>> {
    let mut tx = pool.begin().await?;
    let no: Option<i64> = sqlx::query_scalar(
        "INSERT INTO role_give_runs (guild_id, role_id, who, with_role, started_by, state, total)
         VALUES ($1, $2, $3, $4, $5, 'running', $6)
         ON CONFLICT (guild_id) DO UPDATE SET role_id = $2, who = $3, with_role = $4,
           no = role_give_runs.no + 1, started_by = $5, state = 'running', total = $6, after = NULL,
           seen = 0, given = 0, had = 0, quarantined = 0, raiders = 0, refused = 0, why = NULL,
           started_at = now(), ended_at = NULL
         WHERE role_give_runs.state <> 'running'
         RETURNING no",
    )
    .bind(guild)
    .bind(role)
    .bind(who)
    .bind(with_role.filter(|_| who == Who::Role))
    .bind(by)
    .bind(total)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(no) = no {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        jobs::enqueue(&mut *tx, guild, KIND, serde_json::json!({ "at": no }), now)
            .await
            .map_err(|e| sqlx::Error::Protocol(e.to_string()))?;
    }
    tx.commit().await?;
    Ok(no)
}

/// The last run of the server, if any.
pub async fn get(pool: &PgPool, guild: i64) -> sqlx::Result<Option<Run>> {
    sqlx::query_as(
        "SELECT no, role_id::text, who, with_role::text, state, total, seen, given, had, quarantined, raiders, refused, why
         FROM role_give_runs WHERE guild_id = $1",
    )
    .bind(guild)
    .fetch_optional(pool)
    .await
}

/// The running run as the job reads it. `at` (the run's number) names it: a job of an earlier run
/// that was stopped never writes into a new one.
#[derive(Debug, sqlx::FromRow)]
pub struct Running {
    pub at: i64,
    pub role_id: i64,
    pub who: Who,
    pub with_role: Option<i64>,
    pub after: Option<i64>,
}

/// The run `at` while it runs; none when it ended or a newer run replaced it.
pub async fn running(pool: &PgPool, guild: i64, at: i64) -> sqlx::Result<Option<Running>> {
    sqlx::query_as(
        "SELECT no AS at, role_id, who, with_role, after FROM role_give_runs
         WHERE guild_id = $1 AND no = $2 AND state = 'running'",
    )
    .bind(guild)
    .bind(at)
    .fetch_optional(pool)
    .await
}

/// Stop: the rest is cancelled, the members who got the role keep it. A job not started yet is
/// deleted; a running one ends at its next page. False when no run is running.
/// Takes a pool, or a transaction it then joins (Secure my account stops runs in its own). With
/// `by`, only a run that person started.
pub async fn stop<'a>(
    db: impl sqlx::Acquire<'a, Database = sqlx::Postgres>,
    guild: i64,
    by: Option<i64>,
) -> sqlx::Result<bool> {
    let mut tx = db.begin().await?;
    let stopped = sqlx::query(
        "UPDATE role_give_runs SET state = 'stopped', ended_at = now()
         WHERE guild_id = $1 AND state = 'running' AND ($2::bigint IS NULL OR started_by = $2)",
    )
    .bind(guild)
    .bind(by)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if !stopped && by.is_some() {
        return Ok(false);
    }
    sqlx::query(
        "DELETE FROM scheduled_jobs WHERE guild_id = $1 AND kind = $2
           AND (waiting OR locked_until IS NULL OR locked_until < now())",
    )
    .bind(guild)
    .bind(KIND)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(stopped)
}

/// Adds the counts of the members up to `last` and saves the place after it, in one write. A
/// stopped run gets the counts of its last page too. False when the run no longer runs: the job
/// ends.
pub async fn page(pool: &PgPool, guild: i64, at: i64, last: i64, c: Counts) -> sqlx::Result<bool> {
    Ok(sqlx::query_scalar::<_, bool>(
        "UPDATE role_give_runs SET after = $8, seen = seen + $2, given = given + $3,
           had = had + $4, quarantined = quarantined + $5, refused = refused + $6,
           raiders = raiders + $9
         WHERE guild_id = $1 AND no = $7 AND state IN ('running', 'stopped')
         RETURNING state = 'running'",
    )
    .bind(guild)
    .bind(c.seen)
    .bind(c.given)
    .bind(c.had)
    .bind(c.quarantined)
    .bind(c.refused)
    .bind(at)
    .bind(last)
    .bind(c.raiders)
    .fetch_optional(pool)
    .await?
    .unwrap_or(false))
}

/// Ends the run `at` as `done` or `failed` (with why), if it still runs. None: whatever runs.
pub async fn end(
    pool: &PgPool,
    guild: i64,
    at: Option<i64>,
    failed: Option<&str>,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE role_give_runs SET state = $2, why = $3, ended_at = now()
         WHERE guild_id = $1 AND state = 'running' AND ($4::bigint IS NULL OR no = $4)",
    )
    .bind(guild)
    .bind(if failed.is_some() { "failed" } else { "done" })
    .bind(failed)
    .bind(at)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_takes_the_right_members() {
        assert!(Who::All.takes(true, &[], None));
        assert!(Who::Humans.takes(false, &[], None));
        assert!(!Who::Humans.takes(true, &[], None));
        assert!(Who::Bots.takes(true, &[], None));
        assert!(!Who::Bots.takes(false, &[], None));
        assert!(Who::Role.takes(false, &[1, 7], Some(7)));
        assert!(!Who::Role.takes(false, &[1], Some(7)));
        assert!(!Who::Role.takes(false, &[1], None));
    }
}
