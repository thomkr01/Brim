//! Problems of the whole bot that the Overview shows to each server that uses the part (table
//! `bot_noted`, migration `4227_bot_noted.sql`). The bot writes them, the dashboard reads them.
//! The bot also keeps its own marks here (the bot's `app_emojis::SET`); the Overview shows only
//! the rows it knows.

/// The link lists that are on but hold no entries; `detail` names them (`bad_sites`, `nsfw_links`).
pub const SITE_LISTS: &str = "site_lists";
/// The image model of the NSFW image filter did not load.
pub const NSFW_MODEL: &str = "nsfw_model";
/// Brim's emojis that are not up to date after a failed upload; `detail` names them, or `all`.
pub const EMOJIS: &str = "emojis";
/// The NOTIFY channel on which the bot tells the dashboard that the emoji ids changed.
pub const EMOJIS_CHANGED: &str = "app_emojis";

/// Notes the problem `what` with `detail`, or clears it with `None`.
pub async fn set(pool: &sqlx::PgPool, what: &str, detail: Option<&str>) -> sqlx::Result<()> {
    match detail {
        Some(d) => sqlx::query(
            "INSERT INTO bot_noted (what, detail) VALUES ($1, $2)
             ON CONFLICT (what) DO UPDATE SET detail = $2, at = now()",
        )
        .bind(what)
        .bind(d)
        .execute(pool)
        .await
        .map(|_| ()),
        None => sqlx::query("DELETE FROM bot_noted WHERE what = $1")
            .bind(what)
            .execute(pool)
            .await
            .map(|_| ()),
    }
}

/// Every noted problem, as (what, detail).
pub async fn all(pool: &sqlx::PgPool) -> sqlx::Result<Vec<(String, String)>> {
    sqlx::query_as("SELECT what, detail FROM bot_noted")
        .fetch_all(pool)
        .await
}
