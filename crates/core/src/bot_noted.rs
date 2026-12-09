//! Problems of the whole bot that the Overview shows to each server that uses the part (table
//! `bot_noted`, migration `4227_bot_noted.sql`). The bot writes them, the dashboard reads them.

/// The link lists that are on but hold no entries; `detail` names them (`bad_sites`, `nsfw_links`).
pub const SITE_LISTS: &str = "site_lists";
/// The image model of the NSFW image filter did not load.
pub const NSFW_MODEL: &str = "nsfw_model";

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
