//! Giveaway templates and plans (see `brim_core::giveaway_plans`): the list on the Giveaways page,
//! save and delete, and a preview of the next runs. The bot starts a plan's giveaway
//! (`crates/bot/src/msgrun/plans.rs`).
use crate::{
    api::Res,
    auth::Sess,
    giveaways::{bad, check_role, id_of, member, writer},
    lockdown::audit,
    msgrules::lines_view,
    ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    routing::post,
    Json, Router,
};
use brim_core::{
    giveaway_plans::{self as plans, Plan},
    giveaways::{Extras, Req},
    msgsched,
};
use chrono::Utc;
use serde::Deserialize;
use serde_json::{json, Value};

pub fn routes() -> Router<AppState> {
    let g = "/api/guilds/{guild}/giveaway-plans";
    Router::new()
        .route(g, post(save))
        .route(&format!("{g}/preview"), post(preview))
        .route(&format!("{g}/{{id}}/delete"), post(delete))
}

fn row(p: &Plan) -> Value {
    let id = |v: Option<i64>| v.map(|x| x.to_string());
    let now = Utc::now();
    let lines = p
        .spec
        .as_ref()
        .and_then(|s| msgsched::parse(s, now).ok())
        .map(|s| lines_view(&s, now));
    json!({
        "id": p.id, "name": p.name, "channel": id(p.channel_id), "prize": p.prize,
        "host": id(p.host_id), "sponsor": id(p.sponsor_id), "winners": p.winners,
        "duration_secs": p.duration_secs, "claim_hours": p.claim_hours, "req": p.req.0,
        "extras": p.extras.0, "spec": p.spec, "lines": lines, "enabled": p.enabled,
        "wait_for_end": p.wait_for_end, "held": p.held, "issue": p.issue,
        "next": p.next_at.map(|t| t.timestamp()), "last_run": p.last_run.map(|t| t.timestamp()),
    })
}

/// The templates and plans of a server for the page.
pub(crate) async fn view(st: &AppState, guild: i64) -> Result<Value, ApiError> {
    let all = plans::list(&st.db, guild).await?;
    let (plan, template): (Vec<&Plan>, Vec<&Plan>) = all.iter().partition(|p| p.spec.is_some());
    Ok(json!({
        "plans": plan.into_iter().map(row).collect::<Vec<_>>(),
        "templates": template.into_iter().map(row).collect::<Vec<_>>(),
    }))
}

#[derive(Deserialize)]
struct SaveIn {
    /// The template or plan to change; none: a new one.
    #[serde(default)]
    id: Option<i64>,
    name: String,
    #[serde(default)]
    channel: Option<String>,
    prize: String,
    #[serde(default)]
    host: Option<String>,
    #[serde(default)]
    sponsor: Option<String>,
    winners: i64,
    duration_secs: i64,
    #[serde(default)]
    claim_hours: Option<i64>,
    #[serde(default)]
    req: Req,
    #[serde(default)]
    extras: Extras,
    /// The schedule of a plan (`msgsched`); none: a template.
    #[serde(default)]
    spec: Option<Value>,
    #[serde(default)]
    enabled: bool,
    #[serde(default)]
    wait_for_end: bool,
}

async fn save(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<SaveIn>,
) -> Res {
    writer(&st, &s, guild).await?;
    let channel = id_of(&b.channel)?;
    if let Some(c) = channel {
        crate::feeds::check_channel(&st, guild, c).await?;
    }
    let gives =
        crate::giveaways::winner_role_bar(&st, &s, guild, b.extras.winner_role.is_some()).await?;
    check_role(&st, guild, &b.extras, &b.req).await?;
    let save = plans::Save {
        name: b.name,
        channel_id: channel,
        prize: b.prize,
        host_id: member(&st, guild, id_of(&b.host)?, "host").await?,
        sponsor_id: member(&st, guild, id_of(&b.sponsor)?, "sponsor").await?,
        winners: b.winners,
        duration_secs: b.duration_secs,
        claim_hours: b.claim_hours,
        req: b.req,
        extras: b.extras,
        spec: b.spec,
        enabled: b.enabled,
        wait_for_end: b.wait_for_end,
    };
    let p = plans::save(&st.db, guild, b.id, &save, s.user_id, Utc::now())
        .await?
        .map_err(bad)?;
    let what = if p.spec.is_some() { "plan" } else { "template" };
    audit(
        &st,
        &s,
        guild,
        format!("saved the giveaway {what} “{}”{gives}", p.name),
    )
    .await?;
    Ok(Json(row(&p)))
}

#[derive(Deserialize)]
struct Preview {
    spec: Value,
}

/// The next runs of a schedule being edited, before it is saved.
async fn preview(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Preview>,
) -> Res {
    crate::giveaways::staff(&st, &s, guild).await?;
    let now = Utc::now();
    let spec = msgsched::parse(&b.spec, now).map_err(ApiError::BadRequest)?;
    Ok(Json(json!({"lines": lines_view(&spec, now)})))
}

async fn delete(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    writer(&st, &s, guild).await?;
    if !plans::delete(&st.db, guild, id).await? {
        return Err(ApiError::NotFound);
    }
    audit(
        &st,
        &s,
        guild,
        format!("deleted the giveaway plan or template #{id}"),
    )
    .await?;
    Ok(Json(json!({"ok": true})))
}
