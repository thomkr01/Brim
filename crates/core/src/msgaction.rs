//! Buttons of a saved message that do something (`action` in the button). One check for all
//! of them: a press counts only on a message Brim sent in this server whose button names that action.
use sqlx::PgPool;

/// Whether `message` is a copy of a saved message in this server (as its Sent log row last holds it)
/// with a button whose `action` is `action`. A button id on any other message is refused.
pub async fn sent_with(
    pool: &PgPool,
    guild: i64,
    message: i64,
    action: &str,
) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM message_sends
                        WHERE posted_id = $1 AND guild_id = $2 AND jsonb_path_exists(body,
                            '$.components[*].components[*] ? (@.action == $a)',
                            jsonb_build_object('a', $3::text)))",
    )
    .bind(message)
    .bind(guild)
    .bind(action)
    .fetch_one(pool)
    .await
}
