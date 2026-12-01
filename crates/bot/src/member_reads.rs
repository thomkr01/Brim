//! The daily read of a server's whole member list (sticky roles, the name logs). Its state is in
//! the table `member_reads` (migration 4152), not in memory: when the last read ended, and where a
//! read that did not end stopped. So a restart does not read every member again, and a failed read
//! goes on after its last finished page at the next hourly round.
use anyhow::Result;
use sqlx::{
    types::chrono::{DateTime, Utc},
    PgPool,
};
use twilight_model::id::{marker::UserMarker, Id};

/// A read to do now. `start`: when it began (rows not seen since then belong to members who left).
/// `after`: the last member of the last finished page, or None for the first page.
pub(crate) struct Read {
    guild: i64,
    kind: &'static str,
    pub start: DateTime<Utc>,
    pub after: Option<Id<UserMarker>>,
}

/// The read to do now, or None while the last one ended less than a day ago. A read that stopped
/// goes on from its place. A place older than a day is not used: that read starts again.
pub(crate) async fn due(pool: &PgPool, guild: i64, kind: &'static str) -> Result<Option<Read>> {
    let row: Option<(bool, bool, DateTime<Utc>, Option<i64>)> = sqlx::query_as(
        "SELECT coalesce(done_at > now() - interval '1 day', false),
                after IS NOT NULL AND started_at > now() - interval '1 day', started_at, after
         FROM member_reads WHERE guild_id = $1 AND kind = $2",
    )
    .bind(guild)
    .bind(kind)
    .fetch_optional(pool)
    .await?;
    let read = |start, after: Option<i64>| Read {
        guild,
        kind,
        start,
        after: after.and_then(|a| Id::new_checked(a as u64)),
    };
    match row {
        Some((_, true, start, after)) => return Ok(Some(read(start, after))),
        Some((true, ..)) => return Ok(None),
        _ => {}
    }
    let start: DateTime<Utc> = sqlx::query_scalar(
        "INSERT INTO member_reads (guild_id, kind, started_at) VALUES ($1, $2, now())
         ON CONFLICT (guild_id, kind) DO UPDATE SET started_at = now(), after = NULL
         RETURNING started_at",
    )
    .bind(guild)
    .bind(kind)
    .fetch_one(pool)
    .await?;
    Ok(Some(read(start, None)))
}

impl Read {
    /// Every member up to `last` is done.
    pub(crate) async fn page_done(&self, pool: &PgPool, last: Id<UserMarker>) -> Result<()> {
        sqlx::query("UPDATE member_reads SET after = $3 WHERE guild_id = $1 AND kind = $2")
            .bind(self.guild)
            .bind(self.kind)
            .bind(last.get() as i64)
            .execute(pool)
            .await?;
        Ok(())
    }

    /// The whole list is read: the next read is due in a day.
    pub(crate) async fn finish(&self, pool: &PgPool) -> Result<()> {
        sqlx::query(
            "UPDATE member_reads SET done_at = now(), after = NULL WHERE guild_id = $1 AND kind = $2",
        )
        .bind(self.guild)
        .bind(self.kind)
        .execute(pool)
        .await?;
        Ok(())
    }
}
