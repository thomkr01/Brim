//! Channel Setup: a per-guild draft of channel changes (create, rename, move, delete, who can see
//! it). Nothing reaches Discord until Push, which checks the result with the security score's
//! rules and queues the push for the bot (`push_queue`), which takes a backup and runs the steps.
use crate::{
    access::Level,
    api::{log_by, log_change, require, Res},
    auth::Sess,
    ops,
    push_queue::{self, Pressed},
    store, ApiError, AppState,
};
use axum::{
    extract::{Path, Query, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use brim_antinuke::{security, ChannelImg};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

pub use brim_core::push::channels::*;

/// The page title of a config section, for the texts that name one.
pub(crate) fn section_title(key: &str) -> Option<String> {
    crate::schema::schema()
        .iter()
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
        .route(
            "/api/guilds/{guild}/channel-setup/push/cancel",
            post(cancel),
        )
        .route("/api/guilds/{guild}/channel-setup/push/stop", post(stop))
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
pub(crate) async fn world_live(st: &AppState, guild: i64) -> Result<(World, ops::Live), ApiError> {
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
pub(crate) async fn load(st: &AppState, guild: i64) -> Result<(Draft, String), ApiError> {
    let row: Option<(Value, String)> =
        sqlx::query_as("SELECT draft, updated_at::text FROM channel_drafts WHERE guild_id = $1")
            .bind(guild)
            .fetch_optional(&st.db)
            .await?;
    Ok(row
        .map(|(v, t)| (serde_json::from_value(v).unwrap_or_default(), t))
        .unwrap_or_default())
}

/// [`load`] in `tx`, locking the draft's row until it ends: the bot writes the ids a push makes
/// into the same row, so a save never overwrites one (`run::update`).
async fn load_locked(tx: &mut sqlx::PgConnection, guild: i64) -> sqlx::Result<Draft> {
    let row: Option<Value> =
        sqlx::query_scalar("SELECT draft FROM channel_drafts WHERE guild_id = $1 FOR UPDATE")
            .bind(guild)
            .fetch_optional(tx)
            .await?;
    Ok(row
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default())
}

/// Stores the draft and returns its new version; an empty one without a `next` is deleted, unless
/// a push waits or runs (its row holds the push).
pub(crate) async fn save(
    tx: &mut sqlx::PgConnection,
    guild: i64,
    draft: &Draft,
    user: i64,
) -> sqlx::Result<String> {
    if draft.is_empty() && draft.next == 0 {
        let gone = sqlx::query(
            "DELETE FROM channel_drafts d WHERE guild_id = $1 AND pushing IS NULL
               AND NOT EXISTS (SELECT 1 FROM scheduled_jobs j
                               WHERE j.guild_id = d.guild_id AND j.kind = $2)",
        )
        .bind(guild)
        .bind(brim_core::push::run::KIND)
        .execute(&mut *tx)
        .await?;
        if gone.rows_affected() > 0 {
            return Ok(String::new());
        }
    }
    sqlx::query_scalar(
        "INSERT INTO channel_drafts (guild_id, draft, updated_by) VALUES ($1, $2, $3)
         ON CONFLICT (guild_id) DO UPDATE SET draft = $2, updated_by = $3, updated_at = now()
         RETURNING updated_at::text",
    )
    .bind(guild)
    .bind(sqlx::types::Json(draft))
    .bind(user)
    .fetch_one(tx)
    .await
}

/// The guild's draft lock, held until the transaction ends (also when it is dropped or the process
/// dies), by the dashboard actions that go before a push: Staff role off and "+ New channel" alone,
/// Auto Setup's channel steps shared. The bot's push pauses while anyone holds it. Edits do not
/// take it (each would pause the push); they lock the draft's row (`load_locked`).
/// Every holder ends it with `release` before answering: a dropped transaction only queues its
/// ROLLBACK, so the lock outlives the request and the next try-lock is refused (PITFALLS.md).
async fn lock(
    st: &AppState,
    guild: i64,
    alone: bool,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, ApiError> {
    let mut tx = st.db.begin().await?;
    let sql = if alone {
        "SELECT pg_try_advisory_xact_lock(hashtextextended('channel_drafts:' || $1, 0))"
    } else {
        "SELECT pg_try_advisory_xact_lock_shared(hashtextextended('channel_drafts:' || $1, 0))"
    };
    let ok: bool = sqlx::query_scalar(sql)
        .bind(guild)
        .fetch_one(&mut *tx)
        .await?;
    if !ok {
        return Err(ApiError::Busy(
            "another Channel Setup change is running; try again in a moment",
        ));
    }
    Ok(tx)
}

/// Pauses a Channel Setup push and holds off Auto Setup and "+ New channel" (the draft lock,
/// alone) until [`release_pushes`]: turning the Staff role off.
pub(crate) async fn hold_pushes(
    st: &AppState,
    guild: i64,
) -> Result<sqlx::Transaction<'static, sqlx::Postgres>, ApiError> {
    lock(st, guild, true).await
}

/// The draft lock, shared: Auto Setup's channel steps, so the Staff role cannot be turned off
/// between its read and its overwrites. A push pauses meanwhile.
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
    let w = world(st, guild).await?;
    let Some(role) = w.ctx.staff_role else {
        return Ok(0);
    };
    let mut tx = st.db.begin().await?;
    let n = {
        let mut draft = load_locked(&mut tx, guild).await?;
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
        let mut queued = None;
        if n > 0 {
            save(&mut tx, guild, &draft, user).await?;
            queued = push_queue::edited(&mut tx, guild, user, &draft).await?;
        }
        (n, queued)
    };
    tx.commit().await?;
    if let Some(line) = n.1 {
        log_change(
            st,
            guild,
            user,
            &w.config,
            None,
            format!("{} {line}", brim_core::people::person(user)),
        )
        .await;
    }
    Ok(n.0)
}

/// The Overview's row for an unpushed draft that Push would refuse, by Channel Setup's own rules.
pub(crate) async fn overview_check(
    st: &AppState,
    guild: i64,
    config: &Value,
    l: &ops::Live,
) -> Result<Option<security::Check>, ApiError> {
    let (draft, _) = load(st, guild).await?;
    if draft.items.is_empty()
        && draft.roles.is_empty()
        && draft.role_order.is_none()
        && draft.server.is_none()
    {
        return Ok(None);
    }
    // The score's own read: Discord is not asked twice. Push's own checks, with the role and
    // server edits too (W10).
    let w = world_of(st, guild, config.clone(), l).await?;
    let why = match brim_core::push::run::check(&st.db, &w, l, draft, section_title).await? {
        Ok(_) => return Ok(None),
        Err(r) => r.text(),
    };
    Ok(Some(security::Check {
        id: "channel_setup_draft".into(),
        severity: security::Severity::Warn,
        title: "Channel Setup draft is not safe",
        detail: format!("Push refuses the unpushed Channel Setup draft: {why}."),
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
            id if w.temp.voice.contains(&id) => Some("Temporary"),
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
        "verified": !w.ctx.setup.main_roles.is_empty(),
        // A lock, panic or nuke revert is on: the Advanced switches wait for its end.
        "locked": w.ctx.locked,
    });
    (tree, issues, reply)
}

/// The answer of every route: the tree with its issues and the push state.
async fn reply(
    st: &AppState,
    guild: i64,
    w: &World,
    draft: &Draft,
    level: Level,
    version: &str,
) -> Res {
    let mut r = view(w, draft, level, version).2;
    r["push"] = push_queue::page(&st.db, guild, draft).await?;
    Ok(Json(r))
}

async fn get_draft(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    let level = require(&st, &s, guild, Level::Admin, false).await?;
    let w = world_keep(&st, guild).await?;
    let (mut draft, version) = load(&st, guild).await?;
    prune(&mut draft, &w.channels);
    crate::roles::prune(&mut draft, &w.ctx.roles);
    reply(&st, guild, &w, &draft, level, &version).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PutBody {
    draft: Draft,
    /// The draft as the page last read it from the server. With it the save is a merge: what the
    /// page changed goes in, what another tab saved meanwhile stays.
    #[serde(default)]
    base: Option<Draft>,
}

/// Saves an edit. Allowed while a push waits or runs: it joins the waiting push or queues the
/// next one by itself (`push_queue::edited`).
async fn put_draft(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Value>,
) -> Res {
    // Access first, so someone without it learns nothing about the draft's shape.
    let level = require(&st, &s, guild, Level::Owner, false).await?;
    crate::discord_edit::not_on(&st, guild).await?;
    let body = serde_json::from_value::<PutBody>(b)
        .map_err(|e| ApiError::BadRequest(format!("invalid draft: {e}")))?;
    let (mut draft, base) = (body.draft, body.base);
    // What the page already held: only a change of its own can be "left out".
    let held: HashMap<String, Option<u64>> = base
        .iter()
        .flat_map(|b| b.roles.iter().map(|(k, r)| (k.clone(), r.permissions)))
        .collect();
    let w = world_edit(&st, guild).await?;
    let asked: Vec<(String, Option<u64>)> = draft
        .roles
        .iter()
        .map(|(k, r)| (k.clone(), r.permissions))
        .collect();
    let mut tx = st.db.begin().await?;
    let mut before = load_locked(&mut tx, guild).await?;
    if let Some(base) = base {
        draft = merged(&before, &base, &draft)?;
    }
    prune(&mut draft, &w.channels);
    crate::roles::prune(&mut draft, &w.ctx.roles);
    hold_fixed(&mut draft, &w);
    // The draft's own key means nothing to the person who typed the name.
    validate(&mut draft, &w.channels, &w.ctx)
        .and_then(|_| {
            crate::roles::validate(&mut draft, &w.channels, &w.config, &w.rc(), section_title)
        })
        .map_err(|e| ApiError::BadRequest(e.replace("new-0: ", "")))?;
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
    // Strong permissions are never set here: say so when the page asked for one.
    let left_out = asked.iter().any(|(k, p)| {
        if held.get(k) == Some(p) {
            return false;
        }
        let was = p.unwrap_or(0);
        let now = draft
            .roles
            .get(k)
            .and_then(|r| r.permissions)
            .unwrap_or(was);
        (was ^ now) & !brim_core::push::roles::EDITABLE != 0
    });
    let version = save(&mut tx, guild, &draft, s.user_id).await?;
    let queued = push_queue::edited(&mut tx, guild, s.user_id, &draft).await?;
    tx.commit().await?;
    if let Some(line) = queued {
        log_by(&st, &s, guild, &w.config, None, line).await;
    }
    let mut r = reply(&st, guild, &w, &draft, level, &version).await?;
    if left_out {
        r.0["notice"] = json!("Brim left out some permissions. Strong ones (like Administrator) are set with permits, not here. They stay as they are in Discord.");
    }
    Ok(r)
}

/// `mine` merged onto the stored draft `current`, both made from `base` (`push::merge`).
fn merged(current: &Draft, base: &Draft, mine: &Draft) -> Result<Draft, ApiError> {
    let as_value = |d: &Draft| serde_json::to_value(d).ok();
    let (c, b, m) = (as_value(current), as_value(base), as_value(mine));
    brim_core::push::merge::merge(c.as_ref(), b.as_ref(), m.as_ref())
        .and_then(|v| serde_json::from_value(v).ok())
        .ok_or(ApiError::Busy(
            "the draft changed in another tab; reload the page",
        ))
}

/// Discard: drops the changes a running push does not send, and cancels a waiting push. The
/// running push is never touched.
///
/// The page names the version it showed (`?version=`): a draft another tab saved since is not
/// dropped, the page reads it again first.
async fn discard(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Query(q): Query<HashMap<String, String>>,
) -> Res {
    let level = require(&st, &s, guild, Level::Owner, false).await?;
    let w = world_edit(&st, guild).await?;
    let mut tx = st.db.begin().await?;
    let next = load_locked(&mut tx, guild).await?.next;
    if let Some(shown) = q.get("version") {
        let now: Option<String> =
            sqlx::query_scalar("SELECT updated_at::text FROM channel_drafts WHERE guild_id = $1")
                .bind(guild)
                .fetch_optional(&mut *tx)
                .await?;
        if now.unwrap_or_default() != *shown {
            return Err(ApiError::Busy(
                "the draft changed in another tab; reload the page",
            ));
        }
    }
    let q = push_queue::locked(&mut tx, guild).await?;
    let mut kept = q.sending.unwrap_or_default();
    kept.next = kept.next.max(next);
    let cancelled = push_queue::cancel(&mut tx, guild).await?;
    let version = save(&mut tx, guild, &kept, s.user_id).await?;
    push_queue::edited(&mut tx, guild, s.user_id, &kept).await?;
    tx.commit().await?;
    if cancelled {
        log_by(
            &st,
            &s,
            guild,
            &w.config,
            None,
            "cancelled the waiting channel setup push (Discard)",
        )
        .await;
    }
    reply(&st, guild, &w, &kept, level, &version).await
}

/// Push: the same checks as before the queue, then the push is queued for the bot and the answer
/// comes at once. Needs the Owner or an Extra Owner, by Discord user
/// id, with a fresh 2FA step-up; the payload holds only that session's id and stored 2FA times.
async fn push(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Value>,
) -> Result<Response, ApiError> {
    require(&st, &s, guild, Level::Owner, true).await?;
    crate::discord_edit::not_on(&st, guild).await?;
    let (w, l) = world_live(&st, guild).await?;
    let (draft, version) = load(&st, guild).await?;
    // Push queues exactly the draft the user reviewed.
    let stale =
        || ApiError::Busy("the draft changed since you looked at it; check it again, then push");
    if b["version"].as_str() != Some(version.as_str()) {
        return Err(stale());
    }
    use brim_core::push::run::{check, Ready, Refused};
    let ready = check(&st.db, &w, &l, draft.clone(), section_title).await?;
    let Ready { steps, .. } = match ready {
        Ok(r) => r,
        Err(Refused::Issues(issues)) => {
            let body = json!({"error": "the draft is not safe yet", "issues": issues});
            return Ok((StatusCode::CONFLICT, Json(body)).into_response());
        }
        Err(Refused::Text(t)) => return Err(ApiError::BadRequest(t)),
    };
    let mut tx = st.db.begin().await?;
    let now: Option<String> = sqlx::query_scalar(
        "SELECT updated_at::text FROM channel_drafts WHERE guild_id = $1 FOR UPDATE",
    )
    .bind(guild)
    .fetch_optional(&mut *tx)
    .await?;
    if now.unwrap_or_default() != version {
        return Err(stale());
    }
    let idle = push_queue::locked(&mut tx, guild).await?;
    let pressed = if steps.is_empty() && idle.sending.is_none() && idle.waiting.is_none() {
        // Discord already looks like the draft: nothing to send, the draft empties.
        let empty = Draft {
            next: draft.next,
            ..Default::default()
        };
        save(&mut tx, guild, &empty, s.user_id).await?;
        push_queue::edited(&mut tx, guild, s.user_id, &empty).await?;
        Pressed::Nothing
    } else {
        // The step-up is under STEP_UP_MINUTES old: its start is the 2FA time, or that long ago.
        let floor = chrono::Utc::now().timestamp() - crate::auth::STEP_UP_MINUTES * 60;
        let twofa = push_queue::twofa_at(&mut tx, guild, &[s.user_id])
            .await?
            .max(floor);
        push_queue::press(&mut tx, guild, s.user_id, twofa, &draft).await?
    };
    tx.commit().await?;
    if pressed == Pressed::Waiting {
        log_by(
            &st,
            &s,
            guild,
            &w.config,
            None,
            "queued a channel setup push: it starts when the push before it ends",
        )
        .await;
    }
    let queued = match pressed {
        Pressed::Nothing => Value::Null,
        Pressed::Pushing => json!("pushing"),
        Pressed::Joined | Pressed::Waiting => json!("waiting"),
    };
    let page = push_queue::page(&st.db, guild, &draft).await?;
    Ok(
        Json(json!({"queued": queued, "push": page, "done": 0, "failed": [], "backup": null}))
            .into_response(),
    )
}

/// Cancel: the waiting push goes; its changes stay as changes.
async fn cancel(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Owner, false).await?;
    let mut tx = st.db.begin().await?;
    let done = push_queue::cancel(&mut tx, guild).await?;
    tx.commit().await?;
    if done {
        let (_, config) = store::current(&st.db, guild).await?;
        log_by(
            &st,
            &s,
            guild,
            &config,
            None,
            "cancelled the waiting channel setup push",
        )
        .await;
    }
    Ok(Json(json!({"cancelled": done})))
}

/// Stop: the running push ends after its current step; sent steps stay in Discord, the rest stays
/// as changes, and a waiting push is cancelled too.
async fn stop(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Owner, false).await?;
    let mut tx = st.db.begin().await?;
    let done = push_queue::stop(&mut tx, guild, &s.username).await?;
    tx.commit().await?;
    if done {
        let (_, config) = store::current(&st.db, guild).await?;
        log_by(
            &st,
            &s,
            guild,
            &config,
            None,
            "stopped the channel setup push: what was sent stays, the rest stays as changes",
        )
        .await;
    }
    Ok(Json(json!({"stopped": done})))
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
    crate::sections::not_protecting(&st, guild).await?;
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
                "this server made {} channels from Custom messages in the last {}: the limit is {}. Make it in Channel Setup, or wait",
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
                    let at = brim_core::post_here::Channel {
                        id: c.id as i64,
                        kind: None,
                        up: &[],
                    };
                    c.parent == Some(p) && brim_core::post_here::own(&w.config, &at, true).is_some()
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
        let note = format!("Custom messages: new channel #{name}");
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
                "made the channel <#{id}> from Custom messages ({}){}",
                if staff_only { "only staff" } else { "everyone" },
                layout.log_text()
            ),
        )
        .await;
        Ok(id)
    }
}

/// One step in Discord; a create returns (draft key, new id).
async fn run(
    st: &AppState,
    guild: i64,
    step: &Step,
    made: &HashMap<String, String>,
) -> anyhow::Result<Option<(String, String)>> {
    let r = brim_core::push::run::request(guild, step, made)?;
    let method = Method::from_bytes(r.method.as_bytes())?;
    let answer = st
        .discord
        .call(method, &format!("/{}", r.path), r.body)
        .await?;
    brim_core::push::run::made(step, &answer)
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
        let new_again = new.clone();
        let (code, r) = send("PUT", "/channel-setup", owner, false, Some(new)).await;
        assert_eq!(code, 200, "{r}");
        assert_eq!(r["changes"], 2);
        assert_eq!(r["issues"][0]["id"], "overwrite_300_5");
        assert_eq!(r["tree"][0]["issues"][0]["fix"], json!({"strip": "5"}));
        assert_eq!(r["draft"]["items"]["new-1"]["name"], "news-room");
        assert!(stored().await.is_some());
        // Two tabs: a save made from an older draft merges with what the other tab saved first.
        let base = r["draft"].clone();
        let version = r["version"].clone();
        let mut b = base.clone();
        b["items"]["new-1"]["name"] = json!("news");
        let (code, _) = send(
            "PUT",
            "/channel-setup",
            owner,
            false,
            Some(json!({"draft": b})),
        )
        .await;
        assert_eq!(code, 200);
        let mut a = base.clone();
        a["items"]["300"]["name"] = json!("hall");
        let (code, r) = send(
            "PUT",
            "/channel-setup",
            owner,
            false,
            Some(json!({"draft": a, "base": base})),
        )
        .await;
        assert_eq!(code, 200, "{r}");
        assert_eq!(r["draft"]["items"]["new-1"]["name"], "news", "{r}");
        assert_eq!(r["draft"]["items"]["300"]["name"], "hall", "{r}");
        // Discard of a draft the page did not see is refused; the draft stays.
        let old = version
            .as_str()
            .unwrap()
            .replace(' ', "%20")
            .replace('+', "%2B");
        let (code, _) = send(
            "DELETE",
            &format!("/channel-setup?version={old}"),
            owner,
            false,
            None,
        )
        .await;
        assert_eq!(code, 409);
        assert!(stored().await.is_some());
        let (code, _) = send("PUT", "/channel-setup", owner, false, Some(new_again)).await;
        assert_eq!(code, 200);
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
        // A saved server layout: Layout Guard shows no differences while the push runs.
        let saved = brim_antinuke::Image {
            guild: g as u64,
            channels: vec![ChannelImg {
                more: Default::default(),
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
        let mut fixed_img = saved.clone();
        fixed_img.channels[0].overwrites = vec![ow(5, 0)];
        for (v, img, source) in [(1, &saved, "import"), (2, &fixed_img, "dashboard push")] {
            sqlx::query("insert into server_layouts (guild_id, version, image, source, created_by) values ($1, $2, $3, $4, $5)")
                .bind(g)
                .bind(v)
                .bind(sqlx::types::Json(img))
                .bind(source)
                .bind(owner)
                .execute(&db)
                .await
                .unwrap();
        }
        // Push queues the bot's job at once; the dashboard sends nothing to Discord.
        let push = Some(json!({ "version": r["version"] }));
        let (code, r) = send("POST", "/channel-setup/push", owner, true, push.clone()).await;
        assert_eq!((code, &r["queued"]), (200, &json!("pushing")), "{r}");
        assert!(calls.lock().unwrap().is_empty(), "the bot runs the steps");
        let job: (i64, Value) = sqlx::query_as(
            "select id, payload from scheduled_jobs where guild_id = $1 and kind = 'channel_push'",
        )
        .bind(g)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(job.1["by"], owner.to_string());
        let now = chrono::Utc::now().timestamp();
        assert!(
            job.1["twofa_at"].as_i64().unwrap() >= now - 610,
            "{}",
            job.1
        );
        // The same press again adds nothing.
        let (code, r) = send("POST", "/channel-setup/push", owner, true, push).await;
        assert_eq!((code, &r["queued"]), (200, &Value::Null), "{r}");
        // The bot starts it. An edit then reads Discord again: the stored read is from before.
        assert_eq!(crate::ops::stored_mark(&st, g).as_deref(), Some(":false"));
        brim_core::push::run::take(&db, g, job.0).await.unwrap();
        // Refused after the read: the AFK channel must be a voice channel.
        let bad = json!({"draft": {"server": {"afk_channel": "300"}}});
        assert_eq!(
            send("PUT", "/channel-setup", owner, false, Some(bad.clone()))
                .await
                .0,
            400
        );
        let running = format!("{}:true", job.0);
        assert_eq!(crate::ops::stored_mark(&st, g), Some(running));
        let (code, r) = send("GET", "/layout", owner, false, None).await;
        assert_eq!(
            (code, &r["pushing"], &r["differences"]),
            (200, &json!(true), &json!([])),
            "{r}"
        );
        let (_, r) = send("GET", "/channel-setup", owner, false, None).await;
        assert_eq!(
            (&r["push"]["running"], &r["push"]["queued"]),
            (&json!(true), &json!(0)),
            "{r}"
        );
        // The bot made new-1: a stale tab that sends new-1 again is refused.
        brim_core::push::run::swap(&db, g, "new-1", "301")
            .await
            .unwrap();
        let stale = json!({"draft": {"items": {"new-1": {"kind": 0, "name": "news"}}}});
        assert_eq!(
            send("PUT", "/channel-setup", owner, false, Some(stale))
                .await
                .0,
            409
        );
        // Stop ends it; the changes stay.
        let (code, r) = send("POST", "/channel-setup/push/stop", owner, false, None).await;
        assert_eq!((code, &r["stopped"]), (200, &json!(true)), "{r}");
        let (_, r) = send("POST", "/channel-setup/push/cancel", owner, false, None).await;
        assert_eq!(r["cancelled"], false, "nothing waits");
        // The read taken while it ran is not used after it ended.
        assert_eq!(
            send("PUT", "/channel-setup", owner, false, Some(bad))
                .await
                .0,
            400
        );
        let ended = format!("{}:false", job.0);
        assert_eq!(crate::ops::stored_mark(&st, g), Some(ended));
        let left = stored().await.unwrap();
        assert_eq!(
            (&left["next"], left["items"].get("301").is_some()),
            (&json!(2), true)
        );
        sqlx::query("delete from scheduled_jobs where guild_id = $1")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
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

        // Edits do not take the draft lock, so a priority action that holds it (it pauses the
        // push) never refuses them.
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
            200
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
        assert_eq!((code, &r["draft"]), (200, &json!({"items": {}, "next": 2})));
        for t in [
            "backups",
            "channel_drafts",
            "server_layouts",
            "scheduled_jobs",
            "dashboard_audit",
        ] {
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
        // A number that differs from live in a dangerous bit is not refused: those bits stay live.
        let (code, r) = send(
            "PUT",
            "/channel-setup",
            false,
            Some(json!({"draft": {"roles": {"6": {"permissions": 8}}}})),
        )
        .await;
        assert_eq!(code, 200, "{r}");
        assert_eq!(r["draft"]["roles"]["6"]["permissions"], 0, "{r}");
        assert!(
            r["notice"].as_str().is_some_and(|n| n.contains("left out")),
            "{r}"
        );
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
        assert_eq!((code, &r["queued"]), (200, &json!("pushing")), "{r}");
        assert!(calls.lock().unwrap().is_empty(), "the bot runs the steps");
        // The steps the bot sends for this draft, in order: roles first, the delete last. 5 and 6
        // share a place, where the older one stands higher.
        let (w, l) = super::world_live(&st, g).await.unwrap();
        let (draft, _) = super::load(&st, g).await.unwrap();
        let ready = brim_core::push::run::check(&db, &w, &l, draft, super::section_title)
            .await
            .unwrap()
            .unwrap();
        let made = std::collections::HashMap::from([("new-1".to_string(), "700".to_string())]);
        let live_roles = || {
            let of = |r: &Value| {
                let id = r["id"].as_str().unwrap().parse::<u64>().unwrap();
                let at = r["position"].as_i64().unwrap();
                (id, if id == g as u64 { 0 } else { at + 1 })
            };
            l.roles.as_array().unwrap().iter().map(of).collect()
        };
        let got: Vec<String> = ready
            .steps
            .iter()
            .map(|s| {
                let r = match s {
                    brim_core::push::channels::Step::RoleOrder(want) => {
                        // As Discord has them after the create: the new role at the bottom.
                        let mut raw: std::collections::HashMap<u64, i64> = live_roles();
                        raw.insert(700, 1);
                        let mine = &l.setup.bot_roles;
                        brim_core::push::run::role_order(g, want, &made, &raw, mine)
                            .unwrap()
                            .unwrap()
                    }
                    _ => brim_core::push::run::request(g, s, &made).unwrap(),
                };
                format!("{} {} {}", r.method, r.path, r.body.unwrap_or_default())
            })
            .collect();
        assert_eq!(
            got,
            [
                format!(
                    "POST guilds/{g}/roles {}",
                    json!({"color": 0, "hoist": false, "mentionable": false, "name": "Helpers", "permissions": "0"})
                ),
                format!(
                    "PATCH guilds/{g}/roles/5 {}",
                    json!({"name": "Moderators", "permissions": (8u64 | (1 << 15)).to_string()})
                ),
                format!(
                    "PATCH guilds/{g}/roles {}",
                    json!([{"id": "6", "position": 1}, {"id": "5", "position": 1}, {"id": "700", "position": 2}])
                ),
                format!("PATCH guilds/{g} {}", json!({"name": "Home Base"})),
                format!("DELETE guilds/{g}/roles/6 null"),
            ]
        );
        for t in [
            "backups",
            "channel_drafts",
            "server_layouts",
            "dashboard_audit",
            "scheduled_jobs",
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
