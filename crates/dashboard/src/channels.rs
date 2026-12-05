//! Channel Setup: a per-guild draft of channel changes (create, rename, move, delete, who can see
//! it). Nothing reaches Discord until Push, which checks the result with the security score's
//! rules, takes a backup and then runs the steps.
use crate::{
    access::Level,
    api::{log_by, log_change, require, Res},
    auth::Sess,
    ops::{self, overwrite_body},
    recovery::live_image,
    store, ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use brim_antinuke::{security, ChannelImg, RoleImg};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

pub use brim_core::push::channels::*;

/// The page title of a config section, for the texts that name one.
pub(crate) fn section_title(key: &str) -> Option<String> {
    crate::schema::schema()
        .into_iter()
        .find(|s| s["name"] == key)
        .and_then(|s| s["title"].as_str().map(String::from))
}

/// [`brim_core::push::channels::used_by`] with the dashboard's page titles.
pub(crate) fn used_by(config: &Value, id: &str) -> Option<String> {
    brim_core::push::channels::used_by(config, id, section_title)
}

/// [`brim_core::push::channels::draft_issues`] with the dashboard's page titles.
pub fn draft_issues(live: &[ChannelImg], nodes: &[Node], ctx: &Ctx, config: &Value) -> Vec<Issue> {
    brim_core::push::channels::draft_issues(live, nodes, ctx, config, section_title)
}

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/guilds/{guild}/channel-setup",
            get(get_draft).put(put_draft).delete(discard),
        )
        .route("/api/guilds/{guild}/channel-setup/push", post(push))
}

async fn world(st: &AppState, guild: i64) -> Result<World, ApiError> {
    Ok(world_live(st, guild).await?.0)
}

/// [`world`] for the page load: it reads Discord and keeps the read for the edits.
async fn world_keep(st: &AppState, guild: i64) -> Result<World, ApiError> {
    let (_, config) = store::current(&st.db, guild).await?;
    let l = ops::live_keep(st, guild, &config).await?;
    world_of(st, guild, config, &l).await
}

/// [`world`] for an edit: nothing is written to Discord before Push, so it works on the last read.
async fn world_edit(st: &AppState, guild: i64) -> Result<World, ApiError> {
    let (_, config) = store::current(&st.db, guild).await?;
    let l = ops::live_edit(st, guild, &config).await?;
    world_of(st, guild, config, &l).await
}

/// [`world`] with the live read it came from, for the layout checks after a push.
async fn world_live(st: &AppState, guild: i64) -> Result<(World, ops::Live), ApiError> {
    let (_, config) = store::current(&st.db, guild).await?;
    let l = ops::live(st, guild, &config).await?;
    Ok((world_of(st, guild, config, &l).await?, l))
}

/// [`world`] from a [`ops::Live`] already read with `config`.
async fn world_of(
    st: &AppState,
    guild: i64,
    config: Value,
    l: &ops::Live,
) -> Result<World, ApiError> {
    let bot = st.discord.client_id.parse().unwrap_or_default();
    Ok(brim_core::push::channels::world_of(&st.db, guild, bot, config, l).await?)
}

/// The stored draft and its version (`updated_at`, empty without a row).
async fn load(st: &AppState, guild: i64) -> Result<(Draft, String), ApiError> {
    let row: Option<(Value, String)> =
        sqlx::query_as("SELECT draft, updated_at::text FROM channel_drafts WHERE guild_id = $1")
            .bind(guild)
            .fetch_optional(&st.db)
            .await?;
    Ok(row
        .map(|(v, t)| (serde_json::from_value(v).unwrap_or_default(), t))
        .unwrap_or_default())
}

/// Stores the draft and returns its new version; an empty one without a `next` is deleted.
async fn save(st: &AppState, guild: i64, draft: &Draft, user: i64) -> sqlx::Result<String> {
    if draft.is_empty() && draft.next == 0 {
        sqlx::query("DELETE FROM channel_drafts WHERE guild_id = $1")
            .bind(guild)
            .execute(&st.db)
            .await?;
        return Ok(String::new());
    }
    sqlx::query_scalar(
        "INSERT INTO channel_drafts (guild_id, draft, updated_by) VALUES ($1, $2, $3)
         ON CONFLICT (guild_id) DO UPDATE SET draft = $2, updated_by = $3, updated_at = now()
         RETURNING updated_at::text",
    )
    .bind(guild)
    .bind(sqlx::types::Json(draft))
    .bind(user)
    .fetch_one(&st.db)
    .await
}

/// The guild's draft lock, held until the transaction ends (also when it is dropped or the process
/// dies). Push holds it exclusively for its whole run; PUT and DELETE share it while they save, so
/// they are refused during a push instead of overwriting the draft it writes back.
/// Every holder ends it with `release` before answering: a dropped transaction only queues its
/// ROLLBACK, so the lock outlives the request and the next try-lock is refused (PITFALLS.md).
async fn lock(
    st: &AppState,
    guild: i64,
    push: bool,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, ApiError> {
    let mut tx = st.db.begin().await?;
    let sql = if push {
        "SELECT pg_try_advisory_xact_lock(hashtextextended('channel_drafts:' || $1, 0))"
    } else {
        "SELECT pg_try_advisory_xact_lock_shared(hashtextextended('channel_drafts:' || $1, 0))"
    };
    let ok: bool = sqlx::query_scalar(sql)
        .bind(guild)
        .fetch_one(&mut *tx)
        .await?;
    if !ok {
        return Err(ApiError::Busy(if push {
            "a push is running or the draft is being saved; try again in a moment"
        } else {
            "a push is running; wait for it to finish, then reload"
        }));
    }
    Ok(tx)
}

/// Holds off Channel Setup pushes, draft saves and Auto Setup (the draft lock, alone) until
/// [`release_pushes`]: turning the Staff role off.
pub(crate) async fn hold_pushes(
    st: &AppState,
    guild: i64,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, ApiError> {
    lock(st, guild, true).await
}

/// The draft lock, shared with pushes waiting: Auto Setup's channel steps, so the Staff role
/// cannot be turned off between its read and its overwrites.
pub(crate) async fn hold_shared(
    st: &AppState,
    guild: i64,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, ApiError> {
    lock(st, guild, false).await
}

pub(crate) async fn release_pushes(tx: sqlx::Transaction<'static, sqlx::Postgres>) {
    release(tx).await
}

async fn release(tx: sqlx::Transaction<'static, sqlx::Postgres>) {
    if let Err(e) = tx.rollback().await {
        tracing::warn!("channel draft lock release failed: {e}");
    }
}

/// After the Staff role is turned on or made again: a draft item for every "Staff" channel that
/// does not let the role in yet, so the owner sees the change and Push makes it (Channel Setup's
/// own rule, `Ctx::staff_role`). Admins and Owner channels, ticket channels and temporary
/// channels are left out; an item the owner has already keeps its own access. Returns how many
/// channels it added.
pub(crate) async fn queue_staff_role(
    st: &AppState,
    guild: i64,
    user: i64,
) -> Result<usize, ApiError> {
    let tx = lock(st, guild, false).await?;
    let r = async {
        let w = world(st, guild).await?;
        let Some(role) = w.ctx.staff_role else {
            return Ok(0);
        };
        let (mut draft, _) = load(st, guild).await?;
        prune(&mut draft, &w.channels);
        let tickets = crate::tickets::categories(&w.config);
        let mut n = 0;
        for c in &w.channels {
            let a = access_of(&c.overwrites, &w.ctx);
            let id = c.id.to_string();
            let skip = !a.is_limited()
                || !a.staff
                || a.only.is_some()
                || w.temp.all.contains(&c.id)
                || tickets.contains(&id.as_str())
                || fixed_of(&w, &id) == Some("Tickets")
                || c.overwrites
                    .iter()
                    .any(|o| o.is_role && o.target == role && o.allow & VIEW != 0);
            if skip {
                continue;
            }
            let it = draft.items.entry(id).or_default();
            if it.access.is_none() {
                it.access = Some(a);
                n += 1;
            }
        }
        if n > 0 {
            save(st, guild, &draft, user).await?;
        }
        Ok(n)
    }
    .await;
    release(tx).await;
    r
}

/// The Overview's row for an unpushed draft that Push would refuse, by Channel Setup's own rules.
pub(crate) async fn overview_check(
    st: &AppState,
    guild: i64,
    config: &Value,
    l: &ops::Live,
) -> Result<Option<security::Check>, ApiError> {
    let (draft, _) = load(st, guild).await?;
    if draft.items.is_empty() {
        return Ok(None);
    }
    // The score's own read: Discord is not asked twice.
    let w = world_of(st, guild, config.clone(), l).await?;
    let tree = desired(&w.channels, &draft, &w.ctx);
    let n = draft_issues(&w.channels, &tree, &w.ctx, &w.config).len();
    Ok((n > 0).then(|| security::Check {
        id: "channel_setup_draft".into(),
        severity: security::Severity::Warn,
        title: "Channel Setup draft is not safe",
        detail: format!("{n} problem(s) in the unpushed Channel Setup draft, so Push refuses it."),
        fix: None,
        steps: security::steps("channel_setup_draft"),
    }))
}

/// The tree with its issues, as every route answers.
fn view(w: &World, draft: &Draft, level: Level, version: &str) -> (Vec<Node>, Vec<Issue>, Value) {
    let mut tree = desired(&w.channels, draft, &w.ctx);
    for n in &mut tree {
        n.fixed = fixed_of(w, &n.id);
        n.temp = match n.img.id {
            _ if n.new => None,
            id if w.temp.lock.contains(&id) => Some("Lockdown"),
            id if w.temp.form.contains(&id) => Some("Form"),
            id if w.temp.open.contains(&id) => Some("Ticket"),
            _ => None,
        };
    }
    let issues = draft_issues(&w.channels, &tree, &w.ctx, &w.config);
    for n in &mut tree {
        // Member overwrites stop Push but do not make the row pulse.
        n.issues = issues
            .iter()
            .filter(|i| i.channel == n.id && !i.member)
            .cloned()
            .collect();
    }
    let pickable: Vec<String> = w
        .ctx
        .roles
        .iter()
        .filter(|r| w.ctx.pickable(r.id))
        .map(|r| r.id.to_string())
        .collect();
    let roles = crate::roles::desired(&w.ctx.roles, draft, &w.rc());
    let server = draft.server.clone().unwrap_or_default();
    let server_changed = crate::roles::server_body(&w.settings, &server).is_some();
    let reply = json!({
        "draft": draft,
        "version": version,
        "tree": tree,
        "issues": issues,
        "changes": tree.iter().filter(|n| n.changed).count()
            + roles.iter().filter(|n| n.changed).count()
            + usize::from(server_changed),
        "roles": roles,
        "server": {"live": w.settings, "want": crate::roles::want_settings(&w.settings, &server), "changed": server_changed},
        "staff_roles": w.ctx.staff.iter().map(u64::to_string).collect::<Vec<_>>(),
        "staff_role": w.ctx.staff_role.is_some(),
        "pickable_roles": pickable,
        "can_unstaff": level >= Level::Owner,
        "grid_roles": w.ctx.roles.iter().filter(|r| w.ctx.grid_role(r.id)).map(|r| r.id.to_string()).collect::<Vec<_>>(),
        // Which of "Admins only" and "Owner only" have roles to let in.
        "tiers": {"admins": !w.ctx.admins.is_empty(), "owner": !w.ctx.owners.is_empty()},
    });
    (tree, issues, reply)
}

async fn get_draft(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    let level = require(&st, &s, guild, Level::Admin, false).await?;
    let w = world_keep(&st, guild).await?;
    let (mut draft, version) = load(&st, guild).await?;
    prune(&mut draft, &w.channels);
    crate::roles::prune(&mut draft, &w.ctx.roles);
    Ok(Json(view(&w, &draft, level, &version).2))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutBody {
    draft: Draft,
}

async fn put_draft(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Value>,
) -> Res {
    // Access first, so someone without it learns nothing about the draft's shape.
    let level = require(&st, &s, guild, Level::Owner, false).await?;
    let mut draft = serde_json::from_value::<PutBody>(b)
        .map_err(|e| ApiError::BadRequest(format!("invalid draft: {e}")))?
        .draft;
    let lock = lock(&st, guild, false).await?;
    let r: Res = async {
        let w = world_edit(&st, guild).await?;
        prune(&mut draft, &w.channels);
        crate::roles::prune(&mut draft, &w.ctx.roles);
        hold_fixed(&mut draft, &w);
        // The draft's own key means nothing to the person who typed the name.
        validate(&mut draft, &w.channels, &w.ctx)
            .and_then(|_| {
                crate::roles::validate(&mut draft, &w.channels, &w.config, &w.rc(), section_title)
            })
            .map_err(|e| ApiError::BadRequest(e.replace("new-0: ", "")))?;
        let (mut before, _) = load(&st, guild).await?;
        prune(&mut before, &w.channels);
        draft.next = before.next;
        let old_icon = before
            .server
            .as_ref()
            .and_then(|s| s.icon.clone())
            .flatten();
        if let Some(sv) = &mut draft.server {
            crate::roles::clean_icon(sv, old_icon.as_deref())
                .await
                .map_err(ApiError::BadRequest)?;
        }
        let reused = draft.items.keys().chain(draft.roles.keys()).any(|k| {
            !before.items.contains_key(k)
                && !before.roles.contains_key(k)
                && new_num(k).is_some_and(|n| n < before.next)
        });
        if reused {
            return Err(ApiError::Busy(
                "this draft is older than the last push; reload the page",
            ));
        }
        // What an owner already put in the draft may stay while someone else edits the rest.
        let hidden = |d: &Draft| unstaffed(&desired(&w.channels, d, &w.ctx), &w.channels, &w.ctx);
        if level < Level::Owner && !hidden(&draft).is_subset(&hidden(&before)) {
            return Err(ApiError::Forbidden(unstaff_refusal(&w.ctx)));
        }
        let version = save(&st, guild, &draft, s.user_id).await?;
        Ok(Json(view(&w, &draft, level, &version).2))
    }
    .await;
    release(lock).await;
    r
}

async fn discard(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    let level = require(&st, &s, guild, Level::Owner, false).await?;
    let lock = lock(&st, guild, false).await?;
    let r: Res = async {
        let empty = Draft {
            next: load(&st, guild).await?.0.next,
            ..Default::default()
        };
        let version = save(&st, guild, &empty, s.user_id).await?;
        let w = world_edit(&st, guild).await?;
        Ok(Json(view(&w, &empty, level, &version).2))
    }
    .await;
    release(lock).await;
    r
}

async fn push(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Value>,
) -> Result<Response, ApiError> {
    let level = require(&st, &s, guild, Level::Owner, true).await?;
    let lock = lock(&st, guild, true).await?;
    // A task, so the push finishes and releases the lock also when this request is dropped.
    let mut task = tokio::spawn(async move {
        // The push waits as long as Discord's rate limit asks and goes on by itself.
        let r = crate::discord::PATIENT
            .scope((), push_locked(st.clone(), s, guild, b, level))
            .await;
        ops::forget_reads(&st, guild);
        release(lock).await;
        r
    });
    // A quick push answers as always. A long one (a rate-limit wait) answers at once with a body
    // that gets a space every 15 s and the result at the end: a proxy such as Cloudflare cuts a
    // request that gets no answer for 100 s, and the push must not look failed while it goes on.
    if let Ok(r) = tokio::time::timeout(std::time::Duration::from_secs(20), &mut task).await {
        return r?;
    }
    let (tx, rx) =
        tokio::sync::mpsc::channel::<Result<axum::body::Bytes, std::convert::Infallible>>(4);
    tokio::spawn(async move {
        let r = loop {
            tokio::select! {
                r = &mut task => break r,
                _ = tokio::time::sleep(std::time::Duration::from_secs(15)) => {
                    if tx.send(Ok(" ".into())).await.is_err() {
                        // The page is gone; the push goes on.
                        let _ = task.await;
                        return;
                    }
                }
            }
        };
        let body = match r {
            Ok(Ok(resp)) => {
                let ok = resp.status().is_success();
                let bytes = axum::body::to_bytes(resp.into_body(), 1 << 20)
                    .await
                    .unwrap_or_default();
                if ok {
                    bytes
                } else {
                    let e = serde_json::from_slice::<Value>(&bytes)
                        .ok()
                        .and_then(|v| v["error"].as_str().map(String::from))
                        .unwrap_or_else(|| "the push did not run".into());
                    json!({"done": 0, "failed": [e], "backup": null})
                        .to_string()
                        .into()
                }
            }
            Ok(Err(e)) => {
                let bytes = axum::body::to_bytes(e.into_response().into_body(), 1 << 20)
                    .await
                    .unwrap_or_default();
                let e = serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .and_then(|v| v["error"].as_str().map(String::from))
                    .unwrap_or_else(|| "the push did not run".into());
                json!({"done": 0, "failed": [e], "backup": null})
                    .to_string()
                    .into()
            }
            Err(_) => {
                json!({"done": 0, "failed": ["the push stopped unexpectedly"], "backup": null})
                    .to_string()
                    .into()
            }
        };
        let _ = tx.send(Ok(body)).await;
    });
    Response::builder()
        .header("content-type", "application/json")
        .body(axum::body::Body::from_stream(
            tokio_stream::wrappers::ReceiverStream::new(rx),
        ))
        .map_err(|e| ApiError::Internal(e.into()))
}

async fn push_locked(
    st: AppState,
    s: Sess,
    guild: i64,
    b: Value,
    level: Level,
) -> Result<Response, ApiError> {
    let (w, l) = world_live(&st, guild).await?;
    // Read before anything runs: the push's layout version is built on this one, or not saved.
    let base = crate::layout::base(&st.db, guild).await?;
    let (mut draft, version) = load(&st, guild).await?;
    // Push runs exactly the draft the user reviewed.
    if b["version"].as_str() != Some(version.as_str()) {
        return Err(ApiError::Busy(
            "the draft changed since you looked at it; check it again, then push",
        ));
    }
    prune(&mut draft, &w.channels);
    crate::roles::prune(&mut draft, &w.ctx.roles);
    hold_fixed(&mut draft, &w);
    validate(&mut draft, &w.channels, &w.ctx)
        .and_then(|_| {
            crate::roles::validate(&mut draft, &w.channels, &w.config, &w.rc(), section_title)
        })
        .map_err(ApiError::BadRequest)?;
    if let Some(c) = crate::roles::server_uses_deleted(&draft) {
        return Err(ApiError::BadRequest(format!(
            "<#{c}> is deleted in this draft: pick another AFK or system messages channel first"
        )));
    }
    let (tree, issues, _) = view(&w, &draft, level, &version);
    let role_nodes = crate::roles::desired(&w.ctx.roles, &draft, &w.rc());
    let server = draft
        .server
        .as_ref()
        .and_then(|s| crate::roles::server_body(&w.settings, s));
    // A role or server change must not bring a serious problem (the quarantine role below
    // another one) or a weaker server; the channel part is checked by `issues`.
    if role_nodes.iter().any(|n| n.changed) || server.is_some() {
        let want =
            crate::roles::want_settings(&w.settings, &draft.server.clone().unwrap_or_default());
        if let Some(why) = crate::roles::weaker(&w.settings, &want) {
            return Err(ApiError::BadRequest(format!(
                "this push would make the server less safe: {why}"
            )));
        }
        let safety = crate::layout::safety_with(&l, Some(&want));
        let roles: Vec<RoleImg> = role_nodes
            .iter()
            .filter(|n| !n.deleted)
            .map(|n| n.img.clone())
            .collect();
        let c = &w.config;
        // New roles renumber the list, Brim's role too.
        let top = crate::roles::bot_top(&roles, &w.ctx, l.bot_pos);
        let after =
            crate::layout::blocking(&st.db, guild, c, &l, &safety, top, &roles, &w.channels)
                .await?;
        let before = crate::layout::blocking(
            &st.db,
            guild,
            c,
            &l,
            &l.safety,
            l.bot_pos,
            &w.ctx.roles,
            &w.channels,
        )
        .await?;
        let new: Vec<&str> = after
            .iter()
            .filter(|a| !before.iter().any(|b| b.id == a.id))
            .map(|a| a.title)
            .collect();
        if !new.is_empty() {
            return Err(ApiError::BadRequest(format!(
                "this push would bring a serious problem: {}",
                new.join("; ")
            )));
        }
    }
    if level < Level::Owner && !unstaffed(&tree, &w.channels, &w.ctx).is_empty() {
        return Err(ApiError::Forbidden(unstaff_refusal(&w.ctx)));
    }
    if !issues.is_empty() {
        let body = json!({"error": "the draft is not safe yet", "issues": issues});
        return Ok((StatusCode::CONFLICT, Json(body)).into_response());
    }
    let (pre, post) = crate::roles::plan(&w.ctx.roles, &role_nodes, &w.ctx, server);
    let steps: Vec<Step> = pre
        .into_iter()
        .chain(plan(&w.channels, &tree))
        .chain(post)
        .collect();
    if steps.is_empty() {
        let empty = Draft {
            next: draft.next,
            ..Default::default()
        };
        save(&st, guild, &empty, s.user_id).await?;
        return Ok(Json(json!({"done": 0, "failed": [], "backup": null})).into_response());
    }
    // Not while locked or in panic mode: that state must not become the newest backup.
    let backup: Option<i64> = match crate::recovery::no_backup_now(&st.db, guild).await? {
        true => None,
        false => Some(
            sqlx::query_scalar(
                "INSERT INTO backups (guild_id, image) VALUES ($1, $2) RETURNING id",
            )
            .bind(guild)
            .bind(sqlx::types::Json(live_image(guild, &w.raw.0, &w.raw.1)))
            .fetch_one(&st.db)
            .await?,
        ),
    };
    let named = crate::recovery::backup_named(backup);
    // The layout takes the draft as the user made it, before Push pins live followers.
    let reviewed = draft.clone();
    pin_follows(&mut draft, &tree);
    save(&st, guild, &draft, s.user_id).await?;
    let who = format!("{} (<@{}>)", s.username, s.user_id);
    let summary = outline(&steps, &tree);
    log_change(
        &st,
        guild,
        s.user_id,
        &w.config,
        None,
        format!("{who} started a channel setup push: {summary}, {named}"),
    )
    .await;
    let n = steps.len();
    let (done, failed, made) = run_steps(st.clone(), guild, s.user_id, draft, steps).await;
    // A push that stopped halfway keeps its draft; the next push finishes it and saves the layout.
    let layout = match failed.is_empty() {
        true => {
            let at = crate::layout::Push {
                w: &w,
                l: &l,
                base,
                made: &made,
            };
            crate::layout::after_push(&st.db, at, &reviewed, s.user_id, &summary).await
        }
        false => crate::layout::Recorded::None,
    };
    log_change(
        &st,
        guild,
        s.user_id,
        &w.config,
        None,
        format!(
            "{who} pushed the channel setup: {done} of {n} step(s) done, {} failed, {named}{}",
            failed.len(),
            layout.log_text()
        ),
    )
    .await;
    Ok(
        Json(json!({"done": done, "failed": failed, "backup": backup, "layout": layout.reply()}))
            .into_response(),
    )
}

/// One new text channel made outside a draft (the Message Builder's "+ New channel"), with Channel
/// Setup's own rules: the same overwrites (quarantine deny, staff visibility, the bot let in), the
/// same safety check, and the push lock so it never runs beside a push. The caller checks the level.
pub(crate) async fn create_one(
    st: AppState,
    s: Sess,
    guild: i64,
    name: String,
    parent: Option<String>,
    staff_only: bool,
) -> Result<String, ApiError> {
    let lock = lock(&st, guild, true).await?;
    // A task, so the create finishes, is logged and releases the lock also when this request is dropped.
    tokio::spawn(async move {
        let r = create_locked(&st, &s, guild, &name, parent, staff_only).await;
        release(lock).await;
        r
    })
    .await?
}

async fn create_locked(
    st: &AppState,
    s: &Sess,
    guild: i64,
    name: &str,
    parent: Option<String>,
    staff_only: bool,
) -> Result<String, ApiError> {
    {
        // Under the push lock, so two creates at once cannot both pass the caps.
        let (hour, day): (i64, i64) = sqlx::query_as(
            "select count(*) filter (where made_at > now() - interval '1 hour'), count(*)
             from message_new_channels where guild_id = $1 and made_at > now() - interval '1 day'",
        )
        .bind(guild)
        .fetch_one(&st.db)
        .await?;
        if hour >= 5 || day >= 25 {
            return Err(ApiError::BadRequest(format!(
                "this server made {} channels from the Message Builder in the last {}: the limit is {}. Make it in Channel Setup, or wait",
                if hour >= 5 { hour } else { day },
                if hour >= 5 { "hour" } else { "day" },
                if hour >= 5 { 5 } else { 25 }
            )));
        }
        let (w, l) = world_live(st, guild).await?;
        let base = crate::layout::base(&st.db, guild).await?;
        if let Some(p) = parent.as_deref().and_then(|p| p.parse::<u64>().ok()) {
            let ours = crate::tickets::categories(&w.config).contains(&p.to_string().as_str())
                || w.channels.iter().any(|c| {
                    c.parent == Some(p) && crate::embeds::bot_channel(&w.config, c.id as i64, &[])
                });
            if ours {
                return Err(ApiError::BadRequest(
                    "that category holds Brim's log, ticket, verification or appeal channels: pick another one".into(),
                ));
            }
        }
        let mut draft = Draft::default();
        draft.items.insert(
            "new-0".into(),
            Item {
                kind: Some(0),
                name: Some(name.into()),
                parent: Some(parent),
                access: Some(Access {
                    roles: vec![],
                    staff: true,
                    limited: Some(staff_only),
                    ..Default::default()
                }),
                ..Default::default()
            },
        );
        // The draft's own key means nothing to the person who typed the name.
        validate(&mut draft, &w.channels, &w.ctx)
            .map_err(|e| ApiError::BadRequest(e.replace("new-0: ", "")))?;
        let tree = desired(&w.channels, &draft, &w.ctx);
        let issues = draft_issues(&w.channels, &tree, &w.ctx, &w.config);
        if let Some(i) = issues.first() {
            return Err(ApiError::BadRequest(format!(
                "Channel Setup's rules refuse this channel: {}. {}",
                i.title, i.detail
            )));
        }
        let mut made = HashMap::new();
        for step in plan(&w.channels, &tree) {
            match run(st, guild, &step, &made).await {
                Ok(Some((key, id))) => {
                    made.insert(key, id);
                }
                Ok(None) => {}
                // Once the channel exists, a later step (its place in the list) failing must not
                // read as "not made": a retry would make a second one.
                Err(e) if made.contains_key("new-0") => {
                    tracing::warn!("message builder new channel: {}: {e:#}", what(&step));
                    break;
                }
                Err(e) => return Err(ApiError::BadRequest(format!("{}: {e:#}", what(&step)))),
            }
        }
        let id = made
            .get("new-0")
            .cloned()
            .ok_or_else(|| ApiError::from(anyhow::anyhow!("the channel was not created")))?;
        let note = format!("Message Builder: new channel #{name}");
        let at = crate::layout::Push {
            w: &w,
            l: &l,
            base,
            made: &made,
        };
        let layout = crate::layout::after_push(&st.db, at, &draft, s.user_id, &note).await;
        sqlx::query(
            "insert into message_new_channels (guild_id, channel_id, made_by) values ($1, $2, $3)",
        )
        .bind(guild)
        .bind(id.parse::<i64>().unwrap_or_default())
        .bind(s.user_id)
        .execute(&st.db)
        .await?;
        log_by(
            st,
            s,
            guild,
            &w.config,
            None,
            &format!(
                "made the channel <#{id}> from the Message Builder ({}){}",
                if staff_only { "only staff" } else { "everyone" },
                layout.log_text()
            ),
        )
        .await;
        Ok(id)
    }
}

/// Runs the steps in Discord and stops at the first failure: the plan is diff-based, so the next
/// push resumes there. Created ids are written back into the draft as they happen.
/// Returns the steps done, the failures and the channels made (draft key -> new id).
async fn run_steps(
    st: AppState,
    guild: i64,
    user: i64,
    mut draft: Draft,
    steps: Vec<Step>,
) -> (usize, Vec<String>, HashMap<String, String>) {
    let (mut done, mut failed) = (0, vec![]);
    let mut made: HashMap<String, String> = HashMap::new();
    for step in &steps {
        match run(&st, guild, step, &made).await {
            Ok(Some((key, id))) => {
                remap(&mut draft, &key, &id);
                if let Some(n) = new_num(&key) {
                    draft.next = draft.next.max(n + 1);
                }
                made.insert(key, id);
                done += 1;
                // Without the new id in the store, the next push would create it again.
                if let Err(e) = save(&st, guild, &draft, user).await {
                    failed.push(format!("save the draft after {}: {e}", what(step)));
                    break;
                }
            }
            Ok(None) => done += 1,
            Err(e) => {
                failed.push(format!("{}: {e:#}", what(step)));
                break;
            }
        }
    }
    if failed.is_empty() {
        draft = Draft {
            next: draft.next,
            ..Default::default()
        };
    }
    if let Err(e) = save(&st, guild, &draft, user).await {
        failed.push(format!("save the draft: {e}"));
    }
    (done, failed, made)
}

/// One step in Discord; a create returns (draft key, new id).
async fn run(
    st: &AppState,
    guild: i64,
    step: &Step,
    made: &HashMap<String, String>,
) -> anyhow::Result<Option<(String, String)>> {
    let resolve = |k: &str| -> anyhow::Result<String> {
        if is_new(k) {
            made.get(k)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("its category was not created"))
        } else {
            Ok(k.into())
        }
    };
    let call = |m: Method, path: String, body: Option<Value>| async move {
        st.discord.call(m, &path, body).await
    };
    match step {
        Step::Create {
            key,
            kind,
            name,
            parent,
            position,
            overwrites,
        } => {
            let parent = parent.as_deref().map(resolve).transpose()?;
            let ows: Vec<Value> = overwrites
                .iter()
                .map(|o| {
                    let mut b = overwrite_body(o);
                    b["id"] = json!(o.target.to_string());
                    b
                })
                .collect();
            let r = call(
                Method::POST,
                format!("/guilds/{guild}/channels"),
                Some(json!({"name": name, "type": kind, "parent_id": parent, "position": position, "permission_overwrites": ows})),
            )
            .await?;
            let id = r["id"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("discord returned no id"))?;
            return Ok(Some((key.clone(), id.into())));
        }
        Step::Rename { id, name } => {
            call(
                Method::PATCH,
                format!("/channels/{id}"),
                Some(json!({"name": name})),
            )
            .await?;
        }
        Step::Positions(moves) => {
            let mut body = vec![];
            for m in moves {
                let mut e = json!({"id": m.id.to_string(), "position": m.position});
                if let Some(p) = &m.parent {
                    e["parent_id"] = json!(p.as_deref().map(resolve).transpose()?);
                }
                body.push(e);
            }
            call(
                Method::PATCH,
                format!("/guilds/{guild}/channels"),
                Some(json!(body)),
            )
            .await?;
        }
        Step::Overwrite { channel, ow } => {
            call(
                Method::PUT,
                format!("/channels/{channel}/permissions/{}", ow.target),
                Some(overwrite_body(ow)),
            )
            .await?;
        }
        Step::DropOverwrite { channel, target } => {
            call(
                Method::DELETE,
                format!("/channels/{channel}/permissions/{target}"),
                None,
            )
            .await?;
        }
        Step::Delete { id } => {
            call(Method::DELETE, format!("/channels/{id}"), None).await?;
        }
        Step::RoleCreate { key, body } => {
            let r = call(
                Method::POST,
                format!("/guilds/{guild}/roles"),
                Some(body.clone()),
            )
            .await?;
            let id = r["id"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("discord returned no id"))?;
            return Ok(Some((key.clone(), id.into())));
        }
        Step::RoleEdit { id, body } => {
            call(
                Method::PATCH,
                format!("/guilds/{guild}/roles/{id}"),
                Some(body.clone()),
            )
            .await?;
        }
        Step::RoleOrder(list) => {
            let mut body = vec![];
            for (k, position) in list {
                body.push(json!({"id": resolve(k)?, "position": position}));
            }
            call(
                Method::PATCH,
                format!("/guilds/{guild}/roles"),
                Some(json!(body)),
            )
            .await?;
        }
        Step::RoleDelete { id } => {
            call(Method::DELETE, format!("/guilds/{guild}/roles/{id}"), None).await?;
        }
        Step::Server(body) => {
            let g = call(
                Method::PATCH,
                format!("/guilds/{guild}"),
                Some(body.clone()),
            )
            .await?;
            // The layout keeps the icon's new hash. Discord answers 200 with no hash for image
            // data it cannot use (PITFALLS.md), so a new icon without one is a failure.
            if let Some(icon) = body.get("icon") {
                let hash = g["icon"].as_str().unwrap_or_default();
                if icon.is_string() && hash.is_empty() {
                    anyhow::bail!("Discord did not take the icon");
                }
                return Ok(Some((ICON.into(), hash.into())));
            }
        }
    }
    Ok(None)
}

#[cfg(test)]
mod db_tests {
    use crate::{auth::Sess, discord::Discord, AppState};
    use axum::{body::Body, http::Request, routing::get, Json, Router};
    use brim_antinuke::{ChannelImg, OverwriteImg};
    use serde_json::{json, Value};
    use std::sync::{Arc, Mutex};
    use tower::ServiceExt;

    fn ow(target: u64, allow: u64) -> OverwriteImg {
        OverwriteImg {
            target,
            is_role: true,
            allow,
            deny: 0,
        }
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres. Discord is a local mock.
    #[tokio::test]
    async fn draft_is_saved_discarded_and_pushed_only_when_safe() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_600_000_000 + std::process::id() as i64;
        let owner = 7_810_000_000 + std::process::id() as i64;
        let calls: Arc<Mutex<Vec<String>>> = Default::default();
        let log = |c: &Arc<Mutex<Vec<String>>>, s: String| c.lock().unwrap().push(s);
        let (c1, c2, c3, c4) = (calls.clone(), calls.clone(), calls.clone(), calls.clone());
        // A role overwrite that grants Manage Channels: Push must refuse until it is stripped.
        let channels = json!([{"id": "300", "name": "chat", "type": 0, "position": 0,
            "permission_overwrites": [{"id": "5", "type": 0, "allow": "16", "deny": "0"}]}]);
        let mock = Router::new()
            .route(
                "/guilds/{g}",
                get(move || async move { Json(json!({"owner_id": owner.to_string(), "mfa_level": 1})) }),
            )
            .route(
                "/guilds/{g}/roles",
                get(move || async move {
                    Json(json!([{"id": g.to_string(), "name": "@everyone", "permissions": "1024", "position": 0},
                        {"id": "5", "name": "Mods", "permissions": "0", "position": 1}]))
                }),
            )
            .route(
                "/guilds/{g}/channels",
                get(move || async move { Json(channels) }).post(move |Json(b): Json<Value>| async move {
                    log(&c1, format!("create {}", b["name"]));
                    Json(json!({"id": "301"}))
                }).patch(move |Json(b): Json<Value>| async move {
                    log(&c3, format!("positions {b}"));
                    Json(json!({}))
                }),
            )
            .route("/users/@me", get(|| async { Json(json!({"id": "7"})) }))
            .route(
                "/channels/{c}",
                axum::routing::patch(move |Json(b): Json<Value>| async move {
                    // "b" stands in for a rename Discord refuses.
                    if b["name"] == "b" {
                        return Err(axum::http::StatusCode::INTERNAL_SERVER_ERROR);
                    }
                    log(&c4, format!("rename {}", b["name"]));
                    Ok(Json(json!({})))
                }),
            )
            .route(
                "/guilds/{g}/members/{u}",
                get(|| async { Json(json!({"roles": []})) }),
            )
            .route(
                "/channels/{c}/permissions/{t}",
                axum::routing::put(move |axum::extract::Path((c, t)): axum::extract::Path<(String, String)>, Json(b): Json<Value>| async move {
                    log(&c2, format!("put {c} {t} {}", b["allow"]));
                    Json(json!({}))
                }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, mock).await });
        let st = AppState {
            db: db.clone(),
            discord: Discord {
                http: reqwest::Client::builder().no_proxy().build().unwrap(),
                client_id: "7".into(),
                client_secret: String::new(),
                bot_token: String::new(),
                redirect_uri: String::new(),
                api,
                memo: Default::default(),
                limits: Default::default(),
            },
            secure: false,
            rate: Default::default(),
            ips: Default::default(),
            vpn_logged: Default::default(),
        };
        let send = |m: &str, path: &str, user: i64, stepped_up: bool, body: Option<Value>| {
            let mut req = Request::builder()
                .method(m)
                .uri(format!("/api/guilds/{g}{path}"))
                .header("content-type", "application/json")
                .body(body.map_or(Body::empty(), |b| Body::from(b.to_string())))
                .unwrap();
            req.extensions_mut().insert(Sess {
                id: String::new(),
                user_id: user,
                username: "t".into(),
                access_token: String::new(),
                step_up_guild: Some(g),
                stepped_up,
                csrf: String::new(),
            });
            let app = crate::router(st.clone(), "/nonexistent");
            async move {
                let res = app.oneshot(req).await.unwrap();
                let code = res.status().as_u16();
                let b = axum::body::to_bytes(res.into_body(), 1 << 20)
                    .await
                    .unwrap();
                (
                    code,
                    serde_json::from_slice::<Value>(&b).unwrap_or(Value::Null),
                )
            }
        };
        let stored = || async {
            sqlx::query_scalar::<_, Value>("select draft from channel_drafts where guild_id = $1")
                .bind(g)
                .fetch_optional(&db)
                .await
                .unwrap()
        };
        let (code, r) = send("GET", "/channel-setup", owner, false, None).await;
        assert_eq!(code, 200, "{r}");
        assert_eq!(
            (r["changes"].as_i64(), r["can_unstaff"].as_bool()),
            (Some(0), Some(true))
        );
        assert_eq!(
            (&r["version"], &r["pickable_roles"]),
            (&json!(""), &json!(["5"]))
        );
        // An issue already on the server is the Overview's; it shows here once the draft touches it.
        assert_eq!(r["issues"], json!([]), "{r}");

        let new = json!({"draft": {"items": {"new-1": {"kind": 0, "name": "News Room"}, "300": {"name": "lobby"}}}});
        let (code, r) = send("PUT", "/channel-setup", owner, false, Some(new)).await;
        assert_eq!(code, 200, "{r}");
        assert_eq!(r["changes"], 2);
        assert_eq!(r["issues"][0]["id"], "overwrite_300_5");
        assert_eq!(r["tree"][0]["issues"][0]["fix"], json!({"strip": "5"}));
        assert_eq!(r["draft"]["items"]["new-1"]["name"], "news-room");
        assert!(stored().await.is_some());
        let bad = json!({"draft": {"items": {"300": {"perms": 8}}}});
        assert_eq!(
            send("PUT", "/channel-setup", owner, false, Some(bad))
                .await
                .0,
            400
        );
        let other = json!({"draft": {"items": {}}});
        assert_eq!(
            send("PUT", "/channel-setup", owner + 1, false, Some(other))
                .await
                .0,
            403
        );

        let (code, r) = send("POST", "/channel-setup/push", owner, false, Some(json!({}))).await;
        assert_eq!((code, r["error"].as_str()), (403, Some("step_up_required")));
        let (code, r) = send("POST", "/channel-setup/push", owner, true, Some(json!({}))).await;
        assert_eq!(code, 409, "no version: {r}");
        let v = send("GET", "/channel-setup", owner, false, None).await.1["version"].clone();
        let (code, r) = send(
            "POST",
            "/channel-setup/push",
            owner,
            true,
            Some(json!({ "version": v })),
        )
        .await;
        assert_eq!(code, 409, "{r}");
        assert_eq!(r["issues"][0]["id"], "overwrite_300_5");
        assert!(calls.lock().unwrap().is_empty(), "nothing ran");

        let fixed = json!({"draft": {"items": {"new-1": {"kind": 0, "name": "news"}, "300": {"name": "lobby", "strip": ["5"]}}}});
        let (code, r) = send("PUT", "/channel-setup", owner, false, Some(fixed)).await;
        assert_eq!(code, 200, "{r}");
        // A push of a version the user did not review is refused.
        let (code, _) = send(
            "POST",
            "/channel-setup/push",
            owner,
            true,
            Some(json!({ "version": v })),
        )
        .await;
        assert_eq!(code, 409);
        // A saved server layout: the push lands in it as v2.
        let saved = brim_antinuke::Image {
            guild: g as u64,
            channels: vec![ChannelImg {
                id: 300,
                name: "chat".into(),
                kind: 0,
                parent: None,
                position: 0,
                topic: None,
                nsfw: false,
                overwrites: vec![ow(5, 16)],
            }],
            ..Default::default()
        };
        sqlx::query("insert into server_layouts (guild_id, version, image, source, created_by) values ($1, 1, $2, 'import', $3)")
            .bind(g)
            .bind(sqlx::types::Json(&saved))
            .bind(owner)
            .execute(&db)
            .await
            .unwrap();
        let push = Some(json!({ "version": r["version"] }));
        let (code, r) = send("POST", "/channel-setup/push", owner, true, push).await;
        assert_eq!(code, 200, "{r}");
        assert_eq!(
            (r["done"].as_i64(), r["failed"].as_array().map(Vec::len)),
            (Some(4), Some(0))
        );
        assert!(r["backup"].is_i64());
        assert_eq!(r["layout"], json!({"version": 2}), "{r}");
        let layout = || async {
            sqlx::query_as::<_, (i32, sqlx::types::Json<brim_antinuke::Image>, String)>(
                "select version, image, source from server_layouts where guild_id = $1 order by version desc limit 1",
            )
            .bind(g)
            .fetch_one(&db)
            .await
            .unwrap()
        };
        let (_, sqlx::types::Json(img), source) = layout().await;
        assert_eq!(source, "dashboard push");
        let names: Vec<(u64, &str, Vec<OverwriteImg>)> = img
            .channels
            .iter()
            .map(|c| (c.id, c.name.as_str(), c.overwrites.clone()))
            .collect();
        assert_eq!(
            names,
            [(300, "lobby", vec![ow(5, 0)]), (301, "news", vec![])],
            "renamed, stripped and made, with the new id"
        );
        assert_eq!(
            *calls.lock().unwrap(),
            [
                "create \"news\"",
                "rename \"lobby\"",
                "positions [{\"id\":\"300\",\"position\":0}]",
                "put 300 5 \"0\""
            ]
        );
        assert_eq!(
            stored().await,
            Some(json!({"items": {}, "next": 2})),
            "a full push empties the draft and keeps the used keys"
        );
        // A stale tab sends new-1 again: it was created, so it is refused.
        let stale = json!({"draft": {"items": {"new-1": {"kind": 0, "name": "news"}}}});
        assert_eq!(
            send("PUT", "/channel-setup", owner, false, Some(stale))
                .await
                .0,
            409
        );

        // The rename fails: the push stops there.
        calls.lock().unwrap().clear();
        let two = json!({"draft": {"items": {"new-2": {"kind": 0, "name": "a"}, "300": {"name": "b", "strip": ["5"]}}}});
        let (code, r) = send("PUT", "/channel-setup", owner, false, Some(two)).await;
        assert_eq!(code, 200, "{r}");
        let push = Some(json!({ "version": r["version"] }));
        let (code, r) = send("POST", "/channel-setup/push", owner, true, push).await;
        assert_eq!(code, 200, "{r}");
        assert_eq!(
            (r["done"].as_i64(), r["failed"].as_array().map(Vec::len)),
            (Some(1), Some(1))
        );
        assert_eq!(
            *calls.lock().unwrap(),
            ["create \"a\""],
            "no step after the failure"
        );
        let left = stored().await.unwrap();
        assert_eq!(
            (&left["next"], left["items"].get("301").is_some()),
            (&json!(3), true)
        );
        assert_eq!(
            r["layout"],
            Value::Null,
            "a push that stopped saves no layout"
        );
        assert_eq!(layout().await.0, 2);
        // History lists the versions; only the Owner or an EO rolls back, and not onto the newest.
        let (code, r) = send("GET", "/layout/versions", owner, false, None).await;
        assert_eq!(code, 200, "{r}");
        assert_eq!(
            (
                r["versions"][0]["version"].as_i64(),
                r["versions"][1]["source"].as_str(),
                r["can_roll_back"].as_bool()
            ),
            (Some(2), Some("import"), Some(true))
        );
        let back = |v: i64| Some(json!({"expected_version": v}));
        assert_eq!(
            send("POST", "/layout/1/rollback", owner + 1, true, back(2))
                .await
                .0,
            403
        );
        assert_eq!(
            send("POST", "/layout/2/rollback", owner, true, back(2))
                .await
                .0,
            400
        );
        assert_eq!(
            send("POST", "/layout/1/rollback", owner, true, back(1))
                .await
                .0,
            409
        );
        // v1 holds the role overwrite that grants Manage Channels: not saved as correct.
        let (code, r) = send("POST", "/layout/1/rollback", owner, true, back(2)).await;
        assert_eq!((code, &r["saved"]), (200, &json!(false)), "{r}");
        assert_eq!(layout().await.0, 2);

        // While a push holds the lock, PUT and DELETE are refused.
        let mut tx = db.begin().await.unwrap();
        sqlx::query("select pg_advisory_xact_lock(hashtextextended('channel_drafts:' || $1, 0))")
            .bind(g)
            .execute(&mut *tx)
            .await
            .unwrap();
        let empty = json!({"draft": {"items": {}}});
        assert_eq!(
            send("PUT", "/channel-setup", owner, false, Some(empty))
                .await
                .0,
            409
        );
        assert_eq!(
            send("DELETE", "/channel-setup", owner, false, None).await.0,
            409
        );
        tx.rollback().await.unwrap();

        let again = json!({"draft": {"items": {"new-3": {"kind": 4, "name": "x"}}}});
        assert_eq!(
            send("PUT", "/channel-setup", owner, false, Some(again))
                .await
                .0,
            200
        );
        let (code, r) = send("DELETE", "/channel-setup", owner, false, None).await;
        assert_eq!((code, &r["draft"]), (200, &json!({"items": {}, "next": 3})));
        for t in ["backups", "channel_drafts", "server_layouts"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "delete from {t} where guild_id = $1"
            )))
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        }
    }

    /// Roles and Server tabs end to end on a scratch Postgres (DATABASE_URL), Discord mocked.
    #[tokio::test]
    async fn roles_and_server_settings_push_in_order_and_locked_roles_stay() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_700_000_000 + std::process::id() as i64;
        let owner = 7_900_000_000 + std::process::id() as i64;
        let calls: Arc<Mutex<Vec<String>>> = Default::default();
        let log = |c: &Arc<Mutex<Vec<String>>>, s: String| c.lock().unwrap().push(s);
        let (c1, c2, c3, c4, c5) = (
            calls.clone(),
            calls.clone(),
            calls.clone(),
            calls.clone(),
            calls.clone(),
        );
        // 9 is above Brim's role 8; 5 and 6 are below it.
        let roles = json!([{"id": g.to_string(), "name": "@everyone", "permissions": "1024", "position": 0},
            {"id": "5", "name": "Mods", "permissions": "8", "position": 1},
            {"id": "6", "name": "Fans", "permissions": "0", "position": 2},
            {"id": "8", "name": "Brim", "permissions": "8", "position": 3, "managed": true},
            {"id": "9", "name": "Owner", "permissions": "8", "position": 4}]);
        let channels = json!([{"id": "300", "name": "chat", "type": 0, "position": 0, "permission_overwrites": []}]);
        use axum::routing::{delete, patch};
        let mock = Router::new()
            .route(
                "/guilds/{g}",
                get(move || async move { Json(json!({"owner_id": owner.to_string(), "mfa_level": 1, "name": "Home", "verification_level": 2, "afk_timeout": 300})) })
                    .patch(move |Json(b): Json<Value>| async move {
                        log(&c5, format!("server {b}"));
                        Json(json!({"icon": null}))
                    }),
            )
            .route(
                "/guilds/{g}/roles",
                get(move || async move { Json(roles) })
                    .post(move |Json(b): Json<Value>| async move {
                        log(&c1, format!("create {}", b["name"]));
                        Json(json!({"id": "700"}))
                    })
                    .patch(move |Json(b): Json<Value>| async move {
                        log(&c2, format!("order {b}"));
                        Json(json!([]))
                    }),
            )
            .route(
                "/guilds/{g}/roles/{r}",
                patch(move |axum::extract::Path((_, r)): axum::extract::Path<(String, String)>, Json(b): Json<Value>| async move {
                    log(&c3, format!("edit {r} {b}"));
                    Json(json!({}))
                })
                .merge(delete(move |axum::extract::Path((_, r)): axum::extract::Path<(String, String)>| async move {
                    log(&c4, format!("delete {r}"));
                    axum::http::StatusCode::NO_CONTENT
                })),
            )
            .route("/guilds/{g}/channels", get(move || async move { Json(channels) }))
            .route("/users/@me", get(|| async { Json(json!({"id": "7"})) }))
            .route(
                "/guilds/{g}/members/{u}",
                get(|| async { Json(json!({"roles": ["8"]})) }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, mock).await });
        let st = AppState {
            db: db.clone(),
            discord: Discord {
                http: reqwest::Client::builder().no_proxy().build().unwrap(),
                client_id: "7".into(),
                client_secret: String::new(),
                bot_token: String::new(),
                redirect_uri: String::new(),
                api,
                memo: Default::default(),
                limits: Default::default(),
            },
            secure: false,
            rate: Default::default(),
            ips: Default::default(),
            vpn_logged: Default::default(),
        };
        let send = |m: &str, path: &str, stepped_up: bool, body: Option<Value>| {
            let mut req = Request::builder()
                .method(m)
                .uri(format!("/api/guilds/{g}{path}"))
                .header("content-type", "application/json")
                .body(body.map_or(Body::empty(), |b| Body::from(b.to_string())))
                .unwrap();
            req.extensions_mut().insert(Sess {
                id: String::new(),
                user_id: owner,
                username: "t".into(),
                access_token: String::new(),
                step_up_guild: Some(g),
                stepped_up,
                csrf: String::new(),
            });
            let app = crate::router(st.clone(), "/nonexistent");
            async move {
                let res = app.oneshot(req).await.unwrap();
                let code = res.status().as_u16();
                let b = axum::body::to_bytes(res.into_body(), 1 << 20)
                    .await
                    .unwrap();
                (
                    code,
                    serde_json::from_slice::<Value>(&b).unwrap_or(Value::Null),
                )
            }
        };
        let (code, r) = send("GET", "/channel-setup", false, None).await;
        assert_eq!(code, 200, "{r}");
        let ids: Vec<&str> = r["roles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, ["9", "8", "6", "5", &g.to_string()]);
        assert!(r["roles"][0]["locked"].is_string() && r["roles"][0]["movable"] == false);
        assert_eq!(r["roles"][1]["tag"], "Bot");
        // Locked roles and dangerous Discord permissions are refused, whatever the page sends.
        for bad in [
            json!({"roles": {"9": {"name": "x"}}}),
            json!({"roles": {"8": {"color": 1}}}),
            json!({"roles": {g.to_string(): {"permissions": 0}}}),
            json!({"roles": {"6": {"permissions": 8}}}),
            json!({"roles": {"5": {"permissions": 0}}}),
            json!({"role_order": ["9", "6", "5"]}),
            json!({"server": {"verification": 9}}),
            json!({"server": {"afk_channel": "300"}}),
        ] {
            let (code, r) = send(
                "PUT",
                "/channel-setup",
                false,
                Some(json!({"draft": bad.clone()})),
            )
            .await;
            assert_eq!(code, 400, "{bad} {r}");
        }
        let d = json!({"draft": {
            "roles": {"5": {"name": "Moderators", "permissions": 8 | (1 << 15)}, "6": {"delete": true}, "new-1": {"name": "Helpers"}},
            "role_order": ["new-1", "5", "6"],
            "server": {"name": "Home Base"},
        }});
        let (code, r) = send("PUT", "/channel-setup", false, Some(d)).await;
        assert_eq!(code, 200, "{r}");
        assert_eq!(r["changes"], 4, "{r}");
        // Push needs the 2FA step-up, like every Channel Setup push.
        let v = json!({"version": r["version"]});
        assert_eq!(
            send("POST", "/channel-setup/push", false, Some(v.clone()))
                .await
                .0,
            403
        );
        let (code, r) = send("POST", "/channel-setup/push", true, Some(v)).await;
        assert_eq!((code, &r["failed"]), (200, &json!([])), "{r}");
        let got = calls.lock().unwrap().clone();
        assert_eq!(
            got,
            [
                "create \"Helpers\"".to_string(),
                format!(
                    "edit 5 {}",
                    json!({"name": "Moderators", "permissions": (8u64 | (1 << 15)).to_string()})
                ),
                format!(
                    "order {}",
                    json!([{"id": "700", "position": 3}, {"id": "5", "position": 2}, {"id": "6", "position": 1}])
                ),
                format!("server {}", json!({"name": "Home Base"})),
                "delete 6".to_string(),
            ]
        );
        // The draft is empty again, its numbers kept.
        let (_, r) = send("GET", "/channel-setup", false, None).await;
        assert_eq!(r["draft"], json!({"items": {}, "next": 2}));
        for t in [
            "backups",
            "channel_drafts",
            "server_layouts",
            "dashboard_audit",
        ] {
            let _ = sqlx::query(sqlx::AssertSqlSafe(format!(
                "delete from {t} where guild_id = $1"
            )))
            .bind(g)
            .execute(&db)
            .await;
        }
    }
}
