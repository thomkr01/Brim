//! Message Builder tags: a short name staff use with `/tag` to post a saved message in the channel
//! where they type it. Owner, Extra Owners and Trusted Admins set the tag (in the Automation tab);
//! the bot checks the `tags` permit, the pause and the rate limits and queues a run
//! (`message_tag_runs`, with a NOTIFY on `message_runs`). The bot's message runner posts it as
//! Brim with no pings and writes the result back, which the bot shows to the member.
use crate::{
    access::Level,
    api::{self, Res},
    auth::Sess,
    lockdown::audit,
    msgrules, ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;

/// Longest tag (Discord shows autocomplete names up to 100 characters; short is easier to type).
const MAX_LEN: usize = 32;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/guilds/{guild}/embeds/{id}/tag", get(show).post(save))
}

async fn show(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    let tag: Option<Option<String>> =
        sqlx::query_scalar("select tag from embeds where id = $1 and guild_id = $2")
            .bind(id)
            .bind(guild)
            .fetch_optional(&st.db)
            .await?;
    Ok(Json(json!({"tag": tag.ok_or(ApiError::NotFound)?})))
}

/// Lower case letters, digits, `-` and `_`, 1 to [`MAX_LEN`] long; empty removes the tag.
fn clean(tag: &str) -> Result<Option<String>, String> {
    let t = tag.trim().to_lowercase();
    if t.is_empty() {
        return Ok(None);
    }
    if t.chars().count() > MAX_LEN
        || !t
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
    {
        return Err(format!(
            "a tag is 1 to {MAX_LEN} characters: letters a to z, digits, - and _"
        ));
    }
    Ok(Some(t))
}

#[derive(Deserialize)]
struct Save {
    tag: String,
    #[serde(default)]
    seen: Option<String>,
}

/// Sets or removes the tag (Owner, Extra Owners, Trusted Admins). A tag vouches for the message
/// like a rule that is on: from then on only that level changes it.
async fn save(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
    Json(b): Json<Save>,
) -> Res {
    let level = api::require(&st, &s, guild, Level::Admin, false).await?;
    let tag = clean(&b.tag).map_err(ApiError::BadRequest)?;
    let mut tx = st.db.begin().await?;
    let version =
        msgrules::lock_message(&mut tx, guild, id, tag.is_some(), b.seen.as_deref(), false).await?;
    let taken: bool = sqlx::query_scalar(
        "select exists(select 1 from embeds where guild_id = $1 and tag = $2 and id <> $3)",
    )
    .bind(guild)
    .bind(&tag)
    .bind(id)
    .fetch_one(&mut *tx)
    .await?;
    if taken {
        return Err(ApiError::BadRequest(format!(
            "another message in this server already has the tag “{}”",
            tag.unwrap_or_default()
        )));
    }
    let set = sqlx::query("update embeds set tag = $3 where id = $1 and guild_id = $2")
        .bind(id)
        .bind(guild)
        .bind(&tag)
        .execute(&mut *tx)
        .await;
    // Two saves of the same new tag at once: the unique index refuses the second.
    if let Err(sqlx::Error::Database(e)) = &set {
        if e.is_unique_violation() {
            return Err(ApiError::BadRequest(
                "another message in this server already has that tag".into(),
            ));
        }
    }
    set?;
    let version = if tag.is_some() {
        msgrules::vouch(&mut tx, guild, id, level).await?
    } else {
        version
    };
    tx.commit().await?;
    audit(
        &st,
        &s,
        guild,
        match &tag {
            Some(t) => format!("set the tag “{t}” on message #{id}"),
            None => format!("removed the tag of message #{id}"),
        },
    )
    .await?;
    Ok(Json(json!({"tag": tag, "version": version})))
}

#[cfg(test)]
mod tests {
    use super::clean;

    #[test]
    fn tags_are_short_lower_case_words() {
        assert_eq!(clean("  Rules "), Ok(Some("rules".into())));
        assert_eq!(clean("faq_2-b"), Ok(Some("faq_2-b".into())));
        assert_eq!(clean(""), Ok(None));
        assert!(clean("two words").is_err());
        assert!(clean("<@123>").is_err());
        assert!(clean(&"a".repeat(33)).is_err());
    }
}
