//! What the bot and the dashboard's setup run (`auto_setup_runs`) must know of each other.
use sqlx::PgPool;

/// The job that does the work of the saved settings again (the bot's `app::follow`).
pub const FOLLOW: &str = "config_follow";

/// A setup run goes on in this server: what it makes is not saved yet, and the server is half done.
/// A run that has not moved for 15 minutes was cut off.
pub async fn going(db: &PgPool, guild: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM auto_setup_runs WHERE guild_id = $1
           AND state IN ('running', 'waiting') AND updated_at > now() - interval '15 minutes')",
    )
    .bind(guild)
    .fetch_one(db)
    .await
}

/// Until when (unix seconds) the last setup run worked on the server: now, while one goes on
/// ([`going`]); None when there was none.
pub async fn busy_until(db: &PgPool, guild: i64) -> sqlx::Result<Option<i64>> {
    sqlx::query_scalar(
        "SELECT ceil(extract(epoch FROM CASE WHEN state IN ('running', 'waiting')
             THEN least(now(), updated_at + interval '15 minutes') ELSE updated_at END))::bigint
         FROM auto_setup_runs WHERE guild_id = $1",
    )
    .bind(guild)
    .fetch_optional(db)
    .await
}

/// The roles and channels setup made in this server, over every run, and those of a run that goes
/// on or was cut off.
pub async fn made(db: &PgPool, guild: i64) -> sqlx::Result<Vec<u64>> {
    let ids: Vec<String> = sqlx::query_scalar(
        "SELECT id FROM auto_setup_runs r, LATERAL (
             SELECT jsonb_array_elements_text(r.made->'roles')
             UNION SELECT jsonb_array_elements_text(r.made->'channels')
             UNION SELECT e.value FROM jsonb_each_text(r.progress->'ids') e) AS x(id)
         WHERE r.guild_id = $1",
    )
    .bind(guild)
    .fetch_all(db)
    .await?;
    Ok(ids.iter().filter_map(|i| i.parse().ok()).collect())
}

/// The name of the lock on making a verification channel, for `hashtextextended(_, 0)`: whoever
/// makes the first one holds it until the channel is saved, and reads the settings after it got it.
/// (Making a deleted one again does not wait: a run keeps a channel that was saved meanwhile.)
pub fn verification_lock(guild: u64) -> String {
    format!("verification_setup:{guild}")
}

/// What `config_handled.verify_panel` holds while [`check_panel`] waits for its answer.
pub const PANEL_ASKED: i64 = 0;

/// Asks the bot to look in the saved verification channel now: it posts the Verify button when the
/// channel has none, also when it had one before, and puts the quarantine role's entry right. It
/// does so with verification off too, so the button is there before anyone has to use it, and
/// answers ([`panel_in`]) only when new members see the channel. After the save.
pub async fn check_panel(db: &PgPool, guild: i64) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO config_handled (guild_id, verify_panel) VALUES ($1, $2)
         ON CONFLICT (guild_id) DO UPDATE SET verify_panel = $2",
    )
    .bind(guild)
    .bind(PANEL_ASKED)
    .execute(db)
    .await?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    crate::jobs::enqueue_once(db, guild, FOLLOW, now).await
}

/// Nobody waits for the answer to [`check_panel`] any more: the bot posts no button for it later.
pub async fn leave_panel(db: &PgPool, guild: i64) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE config_handled SET verify_panel = NULL WHERE guild_id = $1 AND verify_panel = $2",
    )
    .bind(guild)
    .bind(PANEL_ASKED)
    .execute(db)
    .await?;
    Ok(())
}

/// The channel that has the Verify button, by the bot's own note. Verification works only when
/// this is the saved channel.
pub async fn panel_in(db: &PgPool, guild: i64) -> sqlx::Result<Option<u64>> {
    let ch: Option<Option<i64>> =
        sqlx::query_scalar("SELECT verify_panel FROM config_handled WHERE guild_id = $1")
            .bind(guild)
            .fetch_optional(db)
            .await?;
    Ok(ch.flatten().filter(|c| *c != PANEL_ASKED).map(|c| c as u64))
}
