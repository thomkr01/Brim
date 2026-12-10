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
        Who::Role => format!("every member with role {}", with_role.unwrap_or(0)),
    };
    log_by(
        &st,
        &s,
        guild,
        &config,
        None,
        &format!("started to give role {role} to {who}"),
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
