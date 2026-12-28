//! The pass that gives the verification roles to the members already in the server. The bot does it
//! (job [`KIND`], `crates/bot/src/verify.rs::grant_all`) and notes how far it is in
//! `verify_started`; the dashboard's setup asks for it ([`ask`]) and reads it ([`read`]), as no
//! channel may be hidden before everyone here has a role that opens it.
use sqlx::PgPool;

/// The heavy job of the pass.
pub const KIND: &str = "verify_grant_all";

/// The job of one member's time limit. With `staff` in its payload the member is on hold: no time
/// runs, and staff decide.
pub const DEADLINE: &str = "verify_deadline";

/// What a member reads when a quarantine that is not verification's holds them: in the answer to
/// the Verify button and on the verification page.
pub const QUARANTINED: &str =
    "You are in quarantine for another reason, so verifying cannot release you; staff must release you.";

/// Whether the member is on hold until staff decide: no give to many members lets them in, and
/// neither does verifying again. The bot and the verification page ask here.
pub async fn waits_for_staff(db: &PgPool, guild: i64, user: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM scheduled_jobs WHERE guild_id = $1 AND kind = $2
                          AND payload->>'user' = $3 AND payload->>'staff' = 'true')",
    )
    .bind(guild)
    .bind(DEADLINE)
    .bind(user.to_string())
    .fetch_one(db)
    .await
}

/// How far the pass is, for the roles asked about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pass {
    /// Members looked at, bots included.
    pub done: u32,
    /// Members in the server. Never less than `done`; 0 before the pass began.
    pub total: u32,
    /// Members Discord refused a role for a reason of their own. The bot tries each again every
    /// hour; the pass does not wait for them. A member who left is not one of them.
    pub missed: u32,
    /// Members left out because a join raid caught them in the last 30 days (`raid_log`). They get
    /// no role and no time limit; they can verify at any time.
    pub raiders: u32,
    /// The roles a whole pass went through everyone with.
    pub given: Vec<u64>,
    pub state: State,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Queued or running, or the bot is not there. Also while Brim protects the server.
    Going,
    /// Nothing asks for it (the bot gave up): [`ask`] again.
    Idle,
    /// Everyone here was given all the roles.
    Done,
    /// It ended without all the roles, for this reason (plain words, with Discord mentions of
    /// roles). `given` says which ones everyone has. The bot looks again every hour, and at [`ask`].
    Refused(String),
}

/// Discord counts at least two members in a server Brim is in: the owner and Brim. With no more than
/// these, no member has to be read to know that nobody needs the role. 0 is no count.
pub fn alone(members: Option<u64>) -> bool {
    members.is_some_and(|n| (1..=2).contains(&n))
}

/// Whether this member loses the channels when they close to those without the role. The owner of the
/// server and who has Administrator (`perms`: what their roles and @everyone allow) see them all, and
/// a bot has a role of its own.
pub fn loses(owner: bool, bot: bool, perms: u64) -> bool {
    !owner && !bot && perms & (1 << 3) == 0
}

/// Nobody here loses a channel without the role: the pass counts as done with `roles`, so no job is
/// made for it now or later, and who joins from here on verifies.
pub async fn nobody(db: &PgPool, guild: i64, roles: &[i64]) -> sqlx::Result<()> {
    sqlx::query(
        "INSERT INTO verify_started (guild_id, on_at, granted, roles, pass_roles)
         VALUES ($1, now(), true, $2, $2)
         ON CONFLICT (guild_id) DO UPDATE SET granted = true, roles = $2, pass_roles = $2,
                on_at = coalesce(verify_started.on_at, now()), refused = NULL, refused_at = NULL,
                pass_done = 0, pass_total = 0, pass_missed = 0, pass_raiders = 0",
    )
    .bind(guild)
    .bind(roles)
    .execute(db)
    .await?;
    // A pass that Brim gave up on before is no work any more.
    crate::job_words::solved(db, guild, &[KIND], &serde_json::Value::Null).await
}

/// Queues the pass to run now. When verification was never on before, members who join from here on
/// verify by themselves.
pub async fn ask(db: &PgPool, guild: i64) -> anyhow::Result<()> {
    // The time verification was turned on: who joined after it verifies. A refusal from before this
    // ask is no answer to it.
    sqlx::query(
        "INSERT INTO verify_started (guild_id, on_at) VALUES ($1, now())
         ON CONFLICT (guild_id) DO UPDATE SET refused_at = NULL",
    )
    .bind(guild)
    .execute(db)
    .await?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    crate::jobs::enqueue_once(db, guild, KIND, now).await
}

/// Verification begins again (it was off, or its role is gone): everyone who is here now gets the
/// roles. Without this the pass of an older verification counts as done, and only who holds its
/// roles gets the new ones. In the transaction that saves the settings.
pub async fn begin(tx: &mut sqlx::PgConnection, guild: i64) -> sqlx::Result<()> {
    restart(tx, guild, false).await.map(drop)
}

/// [`begin`], only when Brim could give the roles to nobody until now: who joined since could not
/// verify either, so they count as here before. Whether it did; then [`ask`].
pub async fn begin_refused(tx: &mut sqlx::PgConnection, guild: i64) -> sqlx::Result<bool> {
    restart(tx, guild, true).await
}

async fn restart(tx: &mut sqlx::PgConnection, guild: i64, refused: bool) -> sqlx::Result<bool> {
    let r = sqlx::query(
        "UPDATE verify_started SET granted = false, roles = NULL, on_at = now(), refused = NULL,
                pass_roles = NULL, pass_done = 0, pass_total = 0, pass_missed = 0,
                pass_raiders = 0
         WHERE guild_id = $1 AND (NOT $2 OR (NOT granted AND refused IS NOT NULL))",
    )
    .bind(guild)
    .bind(refused)
    .execute(tx)
    .await?;
    Ok(r.rows_affected() > 0)
}

/// How far the pass is for `roles`. A refusal counts only when it is newer than `since` (unix
/// seconds, the database's clock), so one from before the caller's [`ask`] is not taken for its answer.
pub async fn read(db: &PgPool, guild: i64, roles: &[u64], since: i64) -> sqlx::Result<Pass> {
    type Row = (
        i32,
        i32,
        i32,
        i32,
        Option<Vec<i64>>,
        bool,
        Option<Vec<i64>>,
        Option<String>,
        bool,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT pass_done, pass_total, pass_missed, pass_raiders, pass_roles, granted, roles,
                CASE WHEN refused_at >= to_timestamp($3::float8) THEN refused END,
                EXISTS(SELECT 1 FROM scheduled_jobs j WHERE j.guild_id = $1 AND j.kind = $2)
           FROM verify_started WHERE guild_id = $1",
    )
    .bind(guild)
    .bind(KIND)
    .bind(since as f64)
    .fetch_optional(db)
    .await?;
    let Some((done, total, missed, raiders, pass, granted, first, refused, queued)) = row else {
        return Ok(Pass {
            done: 0,
            total: 0,
            missed: 0,
            raiders: 0,
            given: vec![],
            state: State::Idle,
        });
    };
    let mut given: Vec<u64> = pass.into_iter().flatten().map(|r| r as u64).collect();
    // A pass from before its progress was kept.
    given.extend(
        first
            .into_iter()
            .flatten()
            .filter(|_| granted)
            .map(|r| r as u64),
    );
    given.sort_unstable();
    given.dedup();
    let state = match refused {
        _ if roles.iter().all(|r| given.contains(r)) => State::Done,
        Some(why) => State::Refused(why),
        None if queued => State::Going,
        None => State::Idle,
    };
    Ok(Pass {
        done: done.max(0) as u32,
        total: total.max(done).max(0) as u32,
        missed: missed.max(0) as u32,
        raiders: raiders.max(0) as u32,
        given,
        state,
    })
}

/// The bot: how far it is. `total` is given when a pass begins at the first member.
pub async fn note(
    db: &PgPool,
    guild: i64,
    done: usize,
    missed: usize,
    total: Option<u64>,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE verify_started SET pass_done = $2, pass_missed = $3,
                pass_total = coalesce($4, pass_total)
         WHERE guild_id = $1",
    )
    .bind(guild)
    .bind(done as i32)
    .bind(missed as i32)
    .bind(total.map(|t| t as i32))
    .execute(db)
    .await?;
    Ok(())
}

/// The bot: how many members a pass left out because a join raid caught them.
pub async fn note_raiders(db: &PgPool, guild: i64, raiders: usize) -> sqlx::Result<()> {
    sqlx::query("UPDATE verify_started SET pass_raiders = $2 WHERE guild_id = $1")
        .bind(guild)
        .bind(raiders as i32)
        .execute(db)
        .await?;
    Ok(())
}

/// The bot: a pass went through every member with these roles.
pub async fn whole(db: &PgPool, guild: i64, roles: &[i64]) -> sqlx::Result<()> {
    sqlx::query("UPDATE verify_started SET pass_roles = $2 WHERE guild_id = $1")
        .bind(guild)
        .bind(roles)
        .execute(db)
        .await?;
    Ok(())
}
