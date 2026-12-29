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
use axum::http::Method;
use axum::{
    extract::{Path, Query, State},
    routing::{get, post},
    Json, Router,
};
use brim_core::forms::{self as store, Btn, Setup, Starter};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::access::Level;

pub fn routes() -> Router<AppState> {
    let f = "/api/guilds/{guild}/forms";
    Router::new()
        .route(f, get(list).post(create))
        .route(&format!("{f}/{{id}}"), get(one).post(update))
        .route(&format!("{f}/{{id}}/accepting"), post(accepting))
        .route(&format!("{f}/{{id}}/delete"), post(delete))
        .route(&format!("{f}/{{id}}/responses"), get(responses))
        .route(&format!("{f}/{{id}}/responses/{{rid}}"), post(decide))
        .route(
            &format!("{f}/{{id}}/responses/{{rid}}/ticket"),
            post(open_ticket),
        )
        .route(
            "/api/guilds/{guild}/form-panels",
            get(panels).post(save_panel),
        )
        .route(
            "/api/guilds/{guild}/form-panels/preview",
            post(preview_panel),
        )
        .route("/api/guilds/{guild}/form-panels/{id}", post(save_panel))
        .route(
            "/api/guilds/{guild}/form-panels/{id}/post",
            post(post_panel),
        )
        .route(
            "/api/guilds/{guild}/form-panels/{id}/delete",
            post(delete_panel),
        )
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
                // As the editor's switch shows it: a form that opens later accepts.
                "id": f.id, "kind": f.kind, "name": f.name, "open": f.setup().open,
                "waiting": r.waiting, "total": f.next_number - 1,
                "questions": f.body.questions.len(), "ways": f.body.ways,
                "opens_at": ts(f.opens_at), "closes_at": ts(f.closes_at),
                "channel": f.body.channel.mode, "channel_issue": f.channel_issue,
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
        "tickets": tickets(&st, guild).await?,
    })))
}

/// Whether Tickets is on and the server's ticket types: the Open ticket button and the switch need them.
async fn tickets(st: &AppState, guild: i64) -> Result<Value, ApiError> {
    let (_, config) = crate::store::current(&st.db, guild).await?;
    Ok(json!({
        "enabled": config["tickets"]["enabled"].as_bool().unwrap_or(false),
        "types": config["tickets"]["types"].as_array().cloned().unwrap_or_default(),
    }))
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

/// The roles of the form: a ping role is a role of this server (not @everyone); a role the form
/// gives is one Brim may give to anyone, and only an Owner, Extra Owner or Trusted Admin with a
/// fresh 2FA code changes that list.
async fn check_roles(
    st: &AppState,
    s: &Sess,
    guild: i64,
    new: &Setup,
    old: Option<&Setup>,
) -> Result<&'static str, ApiError> {
    for r in &new.body.ping_roles {
        if old.is_none_or(|o| !o.body.ping_roles.contains(r)) {
            crate::feeds::check_role(st, guild, Some(r.get() as i64)).await?;
        }
    }
    let mut line = "";
    let was = old
        .map(|o| o.body.roles_on_submit.as_slice())
        .unwrap_or(&[]);
    // Who may answer decides who gets the roles, so changing it on a form that gives roles is as
    // strong as changing the roles.
    let rules = |s: &Setup| json!([s.kind, s.body.who, s.body.ways, s.body.several]);
    let gives = !new.body.roles_on_submit.is_empty() || !was.is_empty();
    let loosened = old.is_some_and(|o| gives && rules(o) != rules(new));
    if new.body.roles_on_submit.as_slice() != was || loosened {
        let (min, step_up) = crate::access::level_of_bar(brim_core::bars::GIVES_ROLE);
        api::require(st, s, guild, min, step_up).await?;
        line = brim_core::change_log::GIVES_ROLE;
        let give: Vec<i64> = new
            .body
            .roles_on_submit
            .iter()
            .map(|r| r.get() as i64)
            .collect();
        crate::give_role::check(st, guild, &give, "role", brim_core::give_role::For::Form).await?;
    }
    // Letting banned and quarantined people answer loosens the quarantine: as strong as giving roles.
    if new.body.outcasts && old.is_none_or(|o| !o.body.outcasts) {
        let (min, step_up) = crate::access::level_of_bar(brim_core::bars::GIVES_ROLE);
        api::require(st, s, guild, min, step_up).await?;
        line = brim_core::change_log::GIVES_ROLE;
    }
    // Who may answer: roles of this server only, or nobody could match them.
    if old.is_none_or(|o| o.body.who.roles().ne(new.body.who.roles())) {
        let who: Vec<i64> = new.body.who.roles().map(|r| r.get() as i64).collect();
        crate::give_role::own_roles(st, guild, &who).await?;
    }
    Ok(line)
}

/// The channel of a form: a picked one is a text channel of this server that is not one of Brim's
/// own, and "Brim makes one" is as strong as giving roles (it makes a channel): an Owner, Extra
/// Owner or Trusted Admin with a fresh 2FA code. Only a new choice is checked.
async fn check_channel(
    st: &AppState,
    s: &Sess,
    guild: i64,
    new: &Setup,
    old: Option<&Setup>,
) -> Result<(), ApiError> {
    let c = &new.body.channel;
    let was = old.map(|o| &o.body.channel);
    match (c.mode, c.id) {
        (store::Mode::Pick, Some(id)) if was != Some(c) => {
            crate::feeds::check_channel(st, guild, id.get() as i64).await
        }
        (store::Mode::Made, _) if was.map(|w| w.mode) != Some(store::Mode::Made) => {
            api::require(st, s, guild, Level::Admin, true)
                .await
                .map(drop)
        }
        _ => Ok(()),
    }
}

async fn create(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Setup>,
) -> Res {
    writer(&st, &s, guild).await?;
    check_review(&st, guild, &b, None).await?;
    let gives = check_roles(&st, &s, guild, &b, None).await?;
    check_channel(&st, &s, guild, &b, None).await?;
    let id = store::create(&st.db, guild, s.user_id, &b)
        .await?
        .map_err(bad)?;
    if b.body.channel.mode == store::Mode::Made {
        audit(
            &st,
            &s,
            guild,
            format!("let Brim make a channel for the form #{id}"),
        )
        .await?;
    }
    audit(
        &st,
        &s,
        guild,
        format!("made the form #{id} “{}”{gives}", b.name.trim()),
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
    let gives = check_roles(&st, &s, guild, &b, Some(&old)).await?;
    check_channel(&st, &s, guild, &b, Some(&old)).await?;
    if !store::update(&st.db, guild, id, &b).await?.map_err(bad)? {
        return Err(ApiError::NotFound);
    }
    if b.body.channel.mode == store::Mode::Made && old.body.channel.mode != store::Mode::Made {
        audit(
            &st,
            &s,
            guild,
            format!("let Brim make a channel for the form #{id}"),
        )
        .await?;
    }
    audit(
        &st,
        &s,
        guild,
        format!("changed the form #{id} “{}”{gives}", b.name.trim()),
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
    let Some(panels) = store::delete(&st.db, guild, id).await? else {
        return Err(ApiError::NotFound);
    };
    audit(&st, &s, guild, format!("deleted the form #{id}")).await?;
    // The posts of the panels that offered it lose its button; a panel left empty goes. The form
    // is gone already: a panel that cannot be cleaned now goes to the log, not a failed delete.
    let clean = async {
        for p in panels {
            let Some(p) = store::panel(&st.db, guild, p).await? else {
                continue;
            };
            let post = p.channel_id.zip(p.message_id);
            if p.message.0.is_empty() {
                store::delete_panel(&st.db, guild, p.id).await?;
                if let Some((c, m)) = post {
                    take_down(&st, c, m).await;
                }
            } else if let Some((c, m)) = post {
                let path = format!("/channels/{c}/messages/{m}");
                let body = panel_body(&st, guild, &p.message.0).await?;
                if let Err(e) = crate::embeds::discord(&st, Method::PATCH, &path, Some(body)).await
                {
                    tracing::warn!(?e, c, m, "editing a form panel failed");
                }
            }
        }
        Ok::<_, ApiError>(())
    };
    if let Err(e) = clean.await {
        tracing::warn!(?e, guild, "cleaning the panels of a deleted form failed");
    }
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
                "ticket": r.ticket_number, "ticket_note": r.ticket_note,
            })
        })
        .collect();
    Ok(Json(json!({
        "responses": rows, "total": total, "per_page": store::PAGE,
        "questions": f.body.questions, "kind": f.kind,
        "tickets": tickets(&st, guild).await?,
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
    let r = store::review(&st.db, guild, rid).await?;
    store::decide(&st.db, guild, id, rid, s.user_id, b.accept, &b.reason)
        .await?
        .map_err(bad)?;
    let what = if b.accept { "accepted" } else { "denied" };
    if let Some(r) = r {
        let what = format!("{what} response #{} of the form “{}”", r.number, r.name);
        audit(&st, &s, guild, what).await?;
    }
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

/// Opens a ticket for a response, as the Open ticket button of the review post does: the bot does
/// it from a queued job and keeps the result on the response.
async fn open_ticket(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id, rid)): Path<(i64, i64, i64)>,
) -> Res {
    writer(&st, &s, guild).await?;
    let r = store::review(&st.db, guild, rid)
        .await?
        .filter(|r| r.form_id == id)
        .ok_or(ApiError::NotFound)?;
    if r.user_id.is_none() {
        return Err(bad(
            "an anonymous response has no member to open a ticket for",
        ));
    }
    let now = sqlx::types::chrono::Utc::now().timestamp();
    let p = json!({"id": rid, "by": s.user_id});
    brim_core::jobs::enqueue(&st.db, guild, store::TICKET_JOB, p, now).await?;
    audit(
        &st,
        &s,
        guild,
        format!(
            "asked for a ticket for response #{} of the form “{}”",
            r.number, r.name
        ),
    )
    .await?;
    Ok(Json(json!({"ok": true})))
}

/// The panel's message as Discord gets it: the saved `form.panel` copy, the forms' names and
/// descriptions, and one button per form.
async fn panel_body(st: &AppState, guild: i64, buttons: &[Btn]) -> Result<Value, ApiError> {
    let (mut forms, mut links) = (vec![], vec![]);
    for b in buttons {
        let f = found(st, guild, b.form)
            .await
            .map_err(|_| bad("a form of the panel does not exist anymore"))?;
        forms.push((f.name.clone(), f.description.clone()));
        links.push(
            f.body
                .ways
                .web
                .then(|| store::web_link(guild, f.id))
                .flatten(),
        );
    }
    let look: Option<Value> = sqlx::query_scalar(
        "select message from bot_messages where guild_id = $1 and key = 'form.panel'",
    )
    .bind(guild)
    .fetch_optional(&st.db)
    .await?;
    Ok(store::panel_message(buttons, &forms, &links, look.as_ref()))
}

async fn panels(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    staff(&st, &s, guild).await?;
    let rows: Vec<Value> = store::panels(&st.db, guild)
        .await?
        .iter()
        .map(|p| {
            json!({
                "id": p.id, "buttons": p.message.0,
                "channel": p.channel_id.map(|c| c.to_string()),
                "message": p.message_id.map(|m| m.to_string()),
            })
        })
        .collect();
    Ok(Json(
        json!({"panels": rows, "limit": store::MAX_PANELS, "buttons": store::MAX_BUTTONS}),
    ))
}

#[derive(Deserialize)]
struct PanelIn {
    buttons: Vec<Btn>,
}

async fn preview_panel(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<PanelIn>,
) -> Res {
    staff(&st, &s, guild).await?;
    Ok(Json(
        json!({"message": panel_body(&st, guild, &b.buttons).await?}),
    ))
}

async fn save_panel(
    State(st): State<AppState>,
    s: Sess,
    path: Path<Vec<i64>>,
    Json(b): Json<PanelIn>,
) -> Res {
    let guild = path.0[0];
    writer(&st, &s, guild).await?;
    let id = store::save_panel(&st.db, guild, path.0.get(1).copied(), &b.buttons)
        .await?
        .map_err(bad)?;
    audit(&st, &s, guild, format!("saved the form panel #{id}")).await?;
    Ok(Json(json!({"id": id})))
}

#[derive(Deserialize)]
struct PostIn {
    channel: String,
}

/// Posts the panel in a channel (a new message; the old post is taken down) and records where it
/// is, so the bot accepts its buttons.
async fn post_panel(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
    Json(b): Json<PostIn>,
) -> Res {
    writer(&st, &s, guild).await?;
    let p = store::panel(&st.db, guild, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    // Digits only: the id becomes part of the Discord path.
    let channel: i64 = b.channel.parse().map_err(|_| bad("pick a channel"))?;
    crate::feeds::check_channel(&st, guild, channel).await?;
    let body = panel_body(&st, guild, &p.message.0).await?;
    let posted = crate::embeds::discord(
        &st,
        Method::POST,
        &format!("/channels/{channel}/messages"),
        Some(body),
    )
    .await?
    .ok_or_else(|| bad("that channel no longer exists"))?;
    let message: i64 = posted["id"]
        .as_str()
        .and_then(|m| m.parse().ok())
        .ok_or_else(|| anyhow::anyhow!("no message id"))?;
    store::record_post(&st.db, guild, id, channel, message).await?;
    if let (Some(c), Some(m)) = (p.channel_id, p.message_id) {
        take_down(&st, c, m).await;
    }
    audit(
        &st,
        &s,
        guild,
        format!("posted the form panel #{id} in <#{channel}>"),
    )
    .await?;
    Ok(Json(json!({"message": message.to_string()})))
}

/// Deletes a panel post; a post that is gone already is fine.
async fn take_down(st: &AppState, channel: i64, message: i64) {
    let path = format!("/channels/{channel}/messages/{message}");
    if let Err(e) = crate::embeds::discord(st, Method::DELETE, &path, None).await {
        tracing::warn!(?e, channel, message, "removing an old form panel failed");
    }
}

async fn delete_panel(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
) -> Res {
    writer(&st, &s, guild).await?;
    let p = store::panel(&st.db, guild, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    store::delete_panel(&st.db, guild, id).await?;
    if let (Some(c), Some(m)) = (p.channel_id, p.message_id) {
        take_down(&st, c, m).await;
    }
    audit(&st, &s, guild, format!("deleted the form panel #{id}")).await?;
    Ok(Json(json!({"ok": true})))
}

/// The [`brim_antinuke::security::Fix::setting`] of the Overview row below.
pub(crate) const CHANNEL_FIX: &str = "form_channel";

/// Overview: forms whose channel Brim made and somebody deleted by hand. An empty channel list is
/// a failed read, never a server without channels.
pub(crate) async fn overview_check(
    st: &AppState,
    guild: i64,
    chans: &[brim_antinuke::ChannelImg],
) -> Result<Option<brim_antinuke::security::Check>, ApiError> {
    use brim_antinuke::security::{Check, Fix, Severity};
    if chans.is_empty() {
        return Ok(None);
    }
    let live: Vec<i64> = chans.iter().map(|c| c.id as i64).collect();
    let gone = store::gone(&st.db, guild, &live).await?;
    if gone.is_empty() {
        return Ok(None);
    }
    let names: Vec<String> = gone.iter().map(|(_, n)| format!("“{n}”")).collect();
    Ok(Some(Check {
        id: "form_channel_gone".into(),
        severity: Severity::Warn,
        title: "A form's channel was deleted",
        detail: format!(
            "Brim made a channel for {}, and it was deleted by hand. Brim makes a new one with the same name. If the form is open, it posts the form's button there too.",
            names.join(", ")
        ),
        fix: Some(Fix {
            label: "Make it again",
            role_id: None,
            channel_id: None,
            setting: Some(CHANNEL_FIX),
            move_under_bot: false,
        }),
        steps: vec![],
    }))
}

/// The Fix: forgets the deleted channels and queues the job that makes them again. The Fix bar
/// (Trusted Admin with 2FA) is the same as for choosing "Brim makes one".
pub(crate) async fn make_channels_again(
    st: &AppState,
    s: &Sess,
    guild: i64,
    config: &Value,
) -> Res {
    let l = crate::ops::live(st, guild, config).await?;
    if l.image.channels.is_empty() {
        return Err(bad("Brim could not read the server's channels. Try again."));
    }
    let live: Vec<i64> = l.image.channels.iter().map(|c| c.id as i64).collect();
    let ids = store::forget_gone(&st.db, guild, &live).await?;
    let mut db = st.db.acquire().await?;
    for id in &ids {
        store::queue(&mut db, guild, *id).await?;
    }
    api::log_by(
        st,
        s,
        guild,
        config,
        None,
        "made the forms' deleted channels again from the security score",
    )
    .await;
    Ok(Json(json!({"ok": true, "queued": ids.len()})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn the_list_shows_a_form_that_opens_later_as_accepting_and_can_switch_it_off() {
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(9_871_000_000).await else {
            return;
        };
        let mut setup = Starter::Feedback.setup();
        setup.opens_at =
            Some(sqlx::types::chrono::Utc::now() + std::time::Duration::from_secs(3600));
        let id = store::create(&st.db, g, s.user_id, &setup)
            .await
            .unwrap()
            .unwrap();
        let open = || async {
            let Ok(Json(v)) = list(State(st.clone()), s.clone(), Path(g)).await else {
                panic!("list");
            };
            (
                v["forms"][0]["open"].clone(),
                v["forms"][0]["opens_at"].is_i64(),
            )
        };
        assert_eq!(open().await, (json!(true), true));
        let _ = accepting(
            State(st.clone()),
            s.clone(),
            Path((g, id)),
            Json(Accepting { open: false }),
        )
        .await
        .map_err(|_| "accepting")
        .unwrap();
        assert_eq!(open().await, (json!(false), false));
        sqlx::query("delete from forms where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
    }
}
