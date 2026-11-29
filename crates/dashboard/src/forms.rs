//! Forms page: the forms of a server, the editor, the responses and their decisions, and the
//! saved templates. Needs the Manage Forms permit perm (`forms`) or Trusted Admin and up. Rows,
//! rules and checks are in `brim_core::forms`; this file only checks who asks and calls them.
//! Every change is audited.
use crate::{
    api::{self, Res},
    auth::Sess,
    giveaways::bad,
    lockdown::audit,
    ApiError, AppState,
};
use axum::{
    extract::{Path, Query, State},
    routing::{get, post},
    Json, Router,
};
use brim_core::forms::{self as store, Setup, Starter};
use serde::Deserialize;
use serde_json::{json, Value};

pub fn routes() -> Router<AppState> {
    let f = "/api/guilds/{guild}/forms";
    Router::new()
        .route(f, get(list).post(create))
        .route(&format!("{f}/{{id}}"), get(one).post(update))
        .route(&format!("{f}/{{id}}/accepting"), post(accepting))
        .route(&format!("{f}/{{id}}/delete"), post(delete))
        .route(&format!("{f}/{{id}}/responses"), get(responses))
        .route(&format!("{f}/{{id}}/responses/{{rid}}"), post(decide))
        .route("/api/guilds/{guild}/form-templates", post(save_template))
        .route(
            "/api/guilds/{guild}/form-templates/{id}/delete",
            post(delete_template),
        )
}

async fn staff(st: &AppState, s: &Sess, guild: i64) -> Result<(), ApiError> {
    api::staff(st, s, guild, &["forms"]).await.map(drop)
}

/// A change: [`staff`], and not while panic mode locks mod commands.
async fn writer(st: &AppState, s: &Sess, guild: i64) -> Result<(), ApiError> {
    staff(st, s, guild).await?;
    crate::appeals::mod_lock_guard(st, s, guild, &mut *st.db.acquire().await?).await
}

fn ts(t: Option<sqlx::types::chrono::DateTime<sqlx::types::chrono::Utc>>) -> Option<i64> {
    t.map(|t| t.timestamp())
}

async fn list(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    staff(&st, &s, guild).await?;
    let forms: Vec<Value> = store::list(&st.db, guild)
        .await?
        .iter()
        .map(|r| {
            let f = &r.form;
            json!({
                "id": f.id, "kind": f.kind, "name": f.name, "open": f.open,
                "waiting": r.waiting, "total": f.next_number - 1,
                "questions": f.body.questions.len(), "ways": f.body.ways,
                "opens_at": ts(f.opens_at), "closes_at": ts(f.closes_at),
            })
        })
        .collect();
    let templates: Vec<Value> = store::templates(&st.db, guild)
        .await?
        .iter()
        .map(|t| json!({"id": t.id, "name": t.name, "template": t.body.0}))
        .collect();
    let starters: Vec<Value> = Starter::ALL
        .iter()
        .map(|k| json!({"key": k, "setup": k.setup()}))
        .collect();
    Ok(Json(json!({
        "forms": forms, "templates": templates, "starters": starters,
        "limits": {
            "forms": store::MAX_FORMS, "questions": store::MAX_QUESTIONS, "name": store::MAX_NAME,
            "description": store::MAX_DESCRIPTION, "title": store::MAX_TITLE, "hint": store::MAX_HINT,
            "block": store::MAX_BLOCK, "answer": store::MAX_ANSWER, "options": store::MAX_OPTIONS,
            "dropdown": store::MAX_DROPDOWN, "picks": store::MAX_PICKS, "pattern": store::MAX_PATTERN,
            "id": store::MAX_ID, "cooldown_min": store::COOLDOWN_SECS.0, "cooldown_max": store::COOLDOWN_SECS.1,
            "templates": store::MAX_TEMPLATES, "reason": store::MAX_REASON,
            "per_page": store::PAGE,
        },
        "anonymous_ready": store::anonymous_ready(),
    })))
}

/// The review channel must be a text channel of this server that is not one of Brim's own.
async fn check_review(
    st: &AppState,
    guild: i64,
    s: &Setup,
    old: Option<&Setup>,
) -> Result<(), ApiError> {
    let Some(ch) = s.body.review_channel else {
        return Ok(());
    };
    if old.is_some_and(|o| o.body.review_channel == Some(ch)) {
        return Ok(());
    }
    crate::feeds::check_channel(st, guild, ch.get() as i64).await
}

async fn create(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Setup>,
) -> Res {
    writer(&st, &s, guild).await?;
    check_review(&st, guild, &b, None).await?;
    let id = store::create(&st.db, guild, s.user_id, &b)
        .await?
        .map_err(bad)?;
    audit(
        &st,
        &s,
        guild,
        format!("made the form #{id} “{}”", b.name.trim()),
    )
    .await?;
    Ok(Json(json!({"id": id})))
}

async fn found(st: &AppState, guild: i64, id: i64) -> Result<store::Form, ApiError> {
    store::get(&st.db, guild, id)
        .await?
        .ok_or(ApiError::NotFound)
}

async fn one(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    staff(&st, &s, guild).await?;
    let f = found(&st, guild, id).await?;
    Ok(Json(
        json!({"id": f.id, "setup": f.setup(), "total": f.next_number - 1}),
    ))
}

async fn update(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
    Json(b): Json<Setup>,
) -> Res {
    writer(&st, &s, guild).await?;
    let old = found(&st, guild, id).await?.setup();
    check_review(&st, guild, &b, Some(&old)).await?;
    if !store::update(&st.db, guild, id, &b).await?.map_err(bad)? {
        return Err(ApiError::NotFound);
    }
    audit(
        &st,
        &s,
        guild,
        format!("changed the form #{id} “{}”", b.name.trim()),
    )
    .await?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct Accepting {
    open: bool,
}

async fn accepting(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
    Json(b): Json<Accepting>,
) -> Res {
    writer(&st, &s, guild).await?;
    let mut setup = found(&st, guild, id).await?.setup();
    setup.open = b.open;
    if !store::update(&st.db, guild, id, &setup)
        .await?
        .map_err(bad)?
    {
        return Err(ApiError::NotFound);
    }
    let what = if b.open { "opened" } else { "closed" };
    audit(&st, &s, guild, format!("{what} the form #{id} for answers")).await?;
    Ok(Json(json!({"ok": true})))
}

async fn delete(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    writer(&st, &s, guild).await?;
    if !store::delete(&st.db, guild, id).await? {
        return Err(ApiError::NotFound);
    }
    audit(&st, &s, guild, format!("deleted the form #{id}")).await?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
struct Filter {
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    page: i64,
}

async fn responses(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
    Query(q): Query<Filter>,
) -> Res {
    staff(&st, &s, guild).await?;
    let f = found(&st, guild, id).await?;
    let status = q.status.filter(|s| !s.is_empty());
    if status
        .as_deref()
        .is_some_and(|s| !["open", "accepted", "denied", "collected", "withdrawn"].contains(&s))
    {
        return Err(bad("that is not a status"));
    }
    let (rows, total) = store::responses(&st.db, guild, id, status.as_deref(), q.page).await?;
    // Discord ids go out as text: a JavaScript number cannot hold them.
    let rows: Vec<Value> = rows
        .iter()
        .map(|r| {
            json!({
                "id": r.id, "number": r.number, "user": r.user_id.map(|u| u.to_string()),
                "status": r.status, "answers": r.answers, "via": r.via,
                "at": r.submitted_at.timestamp(), "by": r.decided_by.map(|u| u.to_string()),
                "decided_at": ts(r.decided_at), "reason": r.reason,
            })
        })
        .collect();
    Ok(Json(json!({
        "responses": rows, "total": total, "per_page": store::PAGE,
        "questions": f.body.questions, "kind": f.kind,
    })))
}

#[derive(Deserialize)]
struct Decision {
    accept: bool,
    #[serde(default)]
    reason: String,
}

async fn decide(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id, rid)): Path<(i64, i64, i64)>,
    Json(b): Json<Decision>,
) -> Res {
    writer(&st, &s, guild).await?;
    store::decide(&st.db, guild, id, rid, s.user_id, b.accept, &b.reason)
        .await?
        .map_err(bad)?;
    let what = if b.accept { "accepted" } else { "denied" };
    audit(
        &st,
        &s,
        guild,
        format!("{what} response #{rid} of the form #{id}"),
    )
    .await?;
    Ok(Json(json!({"ok": true})))
}

async fn save_template(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Setup>,
) -> Res {
    writer(&st, &s, guild).await?;
    let id = store::save_template(&st.db, guild, s.user_id, &b)
        .await?
        .map_err(bad)?;
    audit(
        &st,
        &s,
        guild,
        format!("saved the form template “{}”", b.name.trim()),
    )
    .await?;
    Ok(Json(json!({"id": id})))
}

async fn delete_template(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
) -> Res {
    writer(&st, &s, guild).await?;
    if !store::delete_template(&st.db, guild, id).await? {
        return Err(ApiError::NotFound);
    }
    audit(&st, &s, guild, format!("deleted the form template #{id}")).await?;
    Ok(Json(json!({"ok": true})))
}
