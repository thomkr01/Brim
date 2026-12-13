//! Colours a person saved in the colour picker: one list per person per server, the same in every
//! place a colour is picked. Only the signed-in person reads and writes their own list, and only
//! Trusted Admins and above (every page with a colour is a Trusted Admin page).
use crate::{
    access::Level,
    api::{self, Res},
    auth::Sess,
    ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    routing::get,
    Json, Router,
};
use serde::Deserialize;
use serde_json::json;

/// Saved colours per person per server.
const MAX_SAVED: usize = 20;

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/guilds/{guild}/saved-colours", get(list).put(replace))
}

async fn list(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    let rows: Vec<i32> = sqlx::query_scalar(
        "select colour from user_saved_colours where guild_id = $1 and user_id = $2 order by position",
    )
    .bind(guild)
    .bind(s.user_id)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(json!(rows)))
}

#[derive(Deserialize)]
struct List {
    colours: Vec<i64>,
}

/// The list as sent: each colour 0 to 0xFFFFFF, no repeats, at most [`MAX_SAVED`].
fn clean(colours: &[i64]) -> Result<Vec<i32>, ApiError> {
    let mut out: Vec<i32> = Vec::new();
    for &c in colours {
        if !(0..=0xFF_FFFF).contains(&c) {
            return Err(ApiError::BadRequest("a colour is 0 to 16777215".into()));
        }
        if !out.contains(&(c as i32)) {
            out.push(c as i32);
        }
    }
    if out.len() > MAX_SAVED {
        return Err(ApiError::BadRequest(format!(
            "you can save {MAX_SAVED} colours: remove one first"
        )));
    }
    Ok(out)
}

async fn replace(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<List>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    let list = clean(&b.colours)?;
    let mut tx = st.db.begin().await?;
    sqlx::query("delete from user_saved_colours where guild_id = $1 and user_id = $2")
        .bind(guild)
        .bind(s.user_id)
        .execute(&mut *tx)
        .await?;
    for (i, c) in list.iter().enumerate() {
        sqlx::query(
            "insert into user_saved_colours (guild_id, user_id, position, colour) values ($1, $2, $3, $4)",
        )
        .bind(guild)
        .bind(s.user_id)
        .bind(i as i32)
        .bind(c)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Json(json!(list)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_is_checked() {
        assert_eq!(clean(&[1, 2, 1, 0xFF_FFFF]).unwrap(), vec![1, 2, 0xFF_FFFF]);
        assert!(clean(&[-1]).is_err());
        assert!(clean(&[0x100_0000]).is_err());
        let many: Vec<i64> = (0..21).collect();
        assert!(clean(&many).is_err());
        assert_eq!(clean(&many[..20]).unwrap().len(), 20);
    }
}
