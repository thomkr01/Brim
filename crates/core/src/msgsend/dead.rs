//! Buttons of saved messages whose target does not exist: a form, giveaway, repeating giveaway or
//! ticket type that is gone. The bot greys such buttons out on recent copies; the dashboard
//! Overview names the message. One rule for both.
use serde_json::Value;
use sqlx::PgPool;

/// The actions that point at something that can be deleted.
pub const KINDS: &str = "^(form|giveaway|giveaway_plan|ticket):";

/// Whether the target of a button action does not exist (any more) in this server. A form that is
/// closed for now, or a ticket type that is turned off, still exists. `config` is the server's
/// config, read only for ticket types.
pub async fn dead(db: &PgPool, guild: i64, action: &str, config: &Value) -> sqlx::Result<bool> {
    let Some((kind, id)) = action.split_once(':') else {
        return Ok(false);
    };
    let sql = match kind {
        "form" => "select not exists(select 1 from forms where id = $1 and guild_id = $2)",
        "giveaway" => "select not exists(select 1 from giveaways where id = $1 and guild_id = $2 and status = 'running')",
        "giveaway_plan" => "select not exists(select 1 from giveaway_plans where id = $1 and guild_id = $2)",
        "ticket" => {
            return Ok(!config["tickets"]["panels"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|p| p["id"] == id))
        }
        _ => return Ok(false),
    };
    let Ok(id) = id.parse::<i64>() else {
        return Ok(true);
    };
    sqlx::query_scalar(sql)
        .bind(id)
        .bind(guild)
        .fetch_one(db)
        .await
}
