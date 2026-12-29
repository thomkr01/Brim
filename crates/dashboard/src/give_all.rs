//! "Give a role to everyone" (Channel Setup > Roles > Advanced): starts, shows and stops a run of
//! `brim_core::give_all`. A start needs the bar of every role Brim gives
//! (`brim_core::bars::GIVES_ROLE`, Trusted Admin with 2FA) and a role the one rule lets Brim give.
use crate::{
    access::{level_of_bar, Level},
    api::{log_by, require, Res},
    auth::Sess,
    giveaways::bad,
    AppState,
};
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use brim_core::give_all::{self as run, Who};
use brim_core::give_role::For;
use serde::Deserialize;
use serde_json::json;

pub fn routes() -> Router<AppState> {
    let r = "/api/guilds/{guild}/give-role";
    Router::new()
        .route(r, get(state).post(start))
        .route(&format!("{r}/stop"), post(stop))
}

/// The last run and the members now (the most a start can reach).
async fn state(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Admin, false).await?;
    let members: Option<i64> = sqlx::query_scalar("SELECT n FROM stat_members WHERE guild_id = $1")
        .bind(guild)
        .fetch_optional(&st.db)
        .await?;
    let last = run::get(&st.db, guild).await?;
    Ok(Json(json!({"run": last, "members": members.unwrap_or(0)})))
}

#[derive(Deserialize)]
struct Start {
    role: String,
    who: Who,
    #[serde(default)]
    with_role: Option<String>,
}

fn id(s: &str) -> Result<i64, crate::ApiError> {
    s.parse().map_err(|_| bad("pick a role"))
}

async fn start(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Start>,
) -> Res {
    let (min, step_up) = level_of_bar(brim_core::bars::GIVES_ROLE);
    require(&st, &s, guild, min, step_up).await?;
    let role = id(&b.role)?;
    let with_role = match (b.who, b.with_role.as_deref()) {
        (Who::Role, Some(w)) => {
            let w = id(w)?;
            if w == guild || w == role {
                return Err(bad("pick another role that members must have"));
            }
            Some(w)
        }
        (Who::Role, None) => return Err(bad("pick the role members must have")),
        _ => None,
    };
    crate::sections::not_protecting(&st, guild).await?;
    crate::give_role::check(&st, guild, &[role], "role", For::Everyone).await?;
    crate::give_role::own_roles(&st, guild, &with_role.into_iter().collect::<Vec<_>>()).await?;
    let members: i64 = sqlx::query_scalar("SELECT n FROM stat_members WHERE guild_id = $1")
        .bind(guild)
        .fetch_optional(&st.db)
        .await?
        .unwrap_or(0);
    let started = run::start(&st.db, guild, role, b.who, with_role, s.user_id, members).await?;
    if started.is_none() {
        return Err(bad(
            "Brim is giving a role to members already. Wait until it is done, or stop it.",
        ));
    }
    let (_, config) = crate::store::current(&st.db, guild).await?;
    let who = match b.who {
        Who::All => "every member".to_string(),
        Who::Humans => "every human member".into(),
        Who::Bots => "every bot".into(),
        Who::Role => format!("every member with role <@&{}>", with_role.unwrap_or(0)),
    };
    log_by(
        &st,
        &s,
        guild,
        &config,
        None,
        &format!("started to give role <@&{role}> to {who}"),
    )
    .await;
    Ok(Json(json!({"started": true})))
}

/// Stop: the rest is cancelled; the members who got the role keep it. No 2FA: a stop only makes
/// Brim do less, and must be quick.
async fn stop(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Admin, false).await?;
    let done = run::stop(&st.db, guild, None).await?;
    if done {
        let (_, config) = crate::store::current(&st.db, guild).await?;
        log_by(
            &st,
            &s,
            guild,
            &config,
            None,
            "stopped giving a role to members",
        )
        .await;
    }
    Ok(Json(json!({"stopped": done})))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The line staff read names both roles as mentions, not as numbers.
    #[tokio::test]
    async fn the_change_line_names_the_roles() {
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_716_000_000).await else {
            return;
        };
        let (give, have) = (g + 1, g + 2);
        let app = Router::new().fallback(move |uri: axum::http::Uri| async move {
            let role = |id: i64, position: i64| {
                json!({"id": id.to_string(), "name": "r", "permissions": "0", "position": position})
            };
            let body = match uri.path().rsplit('/').next() {
                Some("roles") => json!([role(g, 0), role(give, 1), role(have, 2),
                    {"id": (g + 3).to_string(), "name": "Brim", "permissions": "8",
                     "position": 3, "managed": true}]),
                Some("channels") => json!([]),
                Some("@me") => json!({"id": "1"}),
                Some("1") => json!({"roles": [(g + 3).to_string()]}),
                _ => json!({"id": g.to_string(), "owner_id": "7", "name": "T", "roles": []}),
            };
            body.to_string()
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        brim_core::db::purge_guild(&st.db, g).await.unwrap();
        let body = Start {
            role: give.to_string(),
            who: Who::Role,
            with_role: Some(have.to_string()),
        };
        let _ = start(State(st.clone()), s, Path(g), Json(body))
            .await
            .unwrap();
        let text: String =
            sqlx::query_scalar("select text from dashboard_audit where guild_id = $1")
                .bind(g)
                .fetch_one(&st.db)
                .await
                .unwrap();
        brim_core::db::purge_guild(&st.db, g).await.unwrap();
        assert!(
            text.contains(&format!(
                "started to give role <@&{give}> to every member with role <@&{have}>"
            )),
            "{text}"
        );
    }
}
