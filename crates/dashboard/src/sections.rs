use crate::{
    access::{self, Level},
    api::{self, Res},
    auth::Sess,
    channel_access, schema, store, way_in, ApiError, AppState,
};
use axum::{
    extract::{Path, Query, State},
    routing::{get, post},
    Json, Router,
};
use brim_antinuke::security::{log_overwrites, synced_children, LOG_LOCK};
use brim_core::make::{self, Access};
use brim_logging::LogEvent;
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/guilds/{guild}/schema", get(schema_route))
        .route("/api/guilds/{guild}/antinuke/coverage", get(coverage_route))
        .route("/api/guilds/{guild}/discord", get(discord_route))
        .route("/api/guilds/{guild}/members", get(members_route))
        .route(
            "/api/guilds/{guild}/logging/setup",
            get(log_setup_todo).post(log_setup),
        )
        .route(
            "/api/guilds/{guild}/wizard/discord-settings",
            get(discord_weaker),
        )
        .route(
            "/api/guilds/{guild}/verification/captcha-preview",
            post(captcha_preview),
        )
        .route("/api/guilds/{guild}/catch/setup", post(catch_channel))
        .route("/api/guilds/{guild}/catch/count", get(catch_count))
        .route("/api/guilds/{guild}/tickets/setup", post(tickets_setup))
        .route(
            "/api/guilds/{guild}/tickets/log/{channel}/{message}",
            get(ticket_log),
        )
        .route(
            "/api/guilds/{guild}/tickets/panels/publish",
            post(crate::tickets::publish),
        )
        .route(
            "/api/guilds/{guild}/tickets/preview",
            post(crate::tickets::preview).layer(axum::extract::DefaultBodyLimit::max(256 * 1024)),
        )
        .route(
            "/api/guilds/{guild}/tickets/panels/posts",
            get(crate::tickets::posts),
        )
        .route(
            "/api/guilds/{guild}/tickets/panels/posts/{message}/delete",
            post(crate::tickets::unpost),
        )
        .route(
            "/api/guilds/{guild}/tickets/cases",
            get(crate::tickets::cases),
        )
        .route(
            "/api/guilds/{guild}/tickets/stats",
            get(crate::tickets::stats),
        )
}

async fn schema_route(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    let mut all = json!(schema::schema());
    let (_, config) = store::current(&st.db, guild).await?;
    if crate::verify::keys().is_none() && config["verification"]["mode"] != "Web" {
        no_website(&mut all);
    }
    Ok(Json(all))
}

/// Without captcha keys nobody could verify on the website: it is not offered. A server that has it
/// set keeps the choice, so its page shows what is saved.
pub(crate) fn no_website(schema: &mut Value) {
    let fields = |s: &'_ mut Value| s["fields"].as_array_mut().map(std::mem::take);
    for s in schema.as_array_mut().into_iter().flatten() {
        let mine = s["name"] == "verification";
        let Some(mut list) = fields(s) else {
            continue;
        };
        for f in list.iter_mut().filter(|f| mine && f["path"] == "mode") {
            if let Some(o) = f["options"].as_array_mut() {
                o.retain(|o| o != "Web");
            }
        }
        s["fields"] = json!(list);
    }
}

/// The anti-nuke Rule coverage table; read like the settings it summarises (`get_config`).
async fn coverage_route(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    let (_, config) = store::current(&st.db, guild).await?;
    let permits = store::read_permits(&mut *st.db.acquire().await?, guild).await?;
    Ok(Json(coverage(&config, &permits)))
}

/// One row per anti-nuke action: what the bot watches, at which limit, and which permits exempt it.
fn coverage(config: &Value, permits: &Value) -> Value {
    use brim_antinuke::Action;
    use brim_core::{permits::Level as Permit, sections::AntinukeCfg};
    // An unreadable section is read as the bot reads it: the defaults (off).
    let cfg: AntinukeCfg = serde_json::from_value(config["antinuke"].clone()).unwrap_or_default();
    let held: Vec<(Value, Permit)> = permits["custom"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|c| {
            let wl = store::strs(&c["whitelist"]);
            (
                c["name"].clone(),
                Permit::Custom {
                    rank: 0,
                    perms: vec![],
                    whitelist: wl,
                    limits: Default::default(),
                },
            )
        })
        .collect();
    let rows: Vec<Value> = Action::ALL
        .into_iter()
        .map(|a| {
            let key = format!("{a:?}");
            let (label, note) = match a {
                Action::Kick => ("Kicks", "Counts on the Kicks & Bans card."),
                Action::Prune => ("Member prunes", "No card: on with \"Detect and react to member prunes\"."),
                Action::RoleRemove => (
                    "Role removals from members",
                    "Heat only: counts when Panic Mode and its heat option are on.",
                ),
                Action::BotAdd => ("Bot additions", "No count. A bot whose own role has dangerous permissions is always stopped unless an Owner, Extra Owner or Trusted Admin adds it."),
                _ => (
                    schema::NUKE_CARDS.iter().find(|c| c.0 == key).map_or("", |c| c.1),
                    "",
                ),
            };
            let limit = cfg.limit(a);
            let caps = limit.filter(|_| !a.heat_only());
            let state = match limit {
                Some(_) => "on",
                None if a.opt_in() && !cfg.limits.contains_key(&a.card()) => "opt_in",
                None => "off",
            };
            let exempt: Vec<&Value> = held
                .iter()
                .filter(|(_, p)| p.whitelisted(a.whitelist_flag()))
                .map(|(n, _)| n)
                .collect();
            json!({
                "action": key, "label": label, "note": note, "state": state,
                "per_minute": caps.map(|l| l.0.per_minute), "per_hour": caps.map(|l| l.0.per_hour),
                "heat": limit.map(|l| l.1).filter(|h| *h > 0),
                "undo": a.undo(), "permits": exempt,
            })
        })
        .collect();
    json!({"enabled": cfg.enabled, "rows": rows})
}

/// Discord's order: channels without a category first, then each category with its channels. Inside a
/// group the text channels come before the voice ones, as Channel Setup lists them.
pub(crate) fn discord_order(raw: &mut [Value]) {
    let cat_pos: std::collections::HashMap<String, i64> = raw
        .iter()
        .filter(|c| c["type"] == 4)
        .map(|c| {
            (
                c["id"].as_str().unwrap_or("").to_string(),
                c["position"].as_i64().unwrap_or(0),
            )
        })
        .collect();
    raw.sort_by_key(|c| {
        let pos = c["position"].as_i64().unwrap_or(0);
        let is_cat = c["type"] == 4;
        let (group, group_pos) = match c["parent_id"].as_str() {
            Some(p) => (1, cat_pos.get(p).copied().unwrap_or(0)),
            None if is_cat => (1, pos),
            None => (0, 0),
        };
        (
            group,
            group_pos,
            !is_cat,
            c["type"] == 2,
            pos,
            c["id"].as_str().unwrap_or("").to_string(),
        )
    });
}

async fn discord_route(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    let list = |v: Value| v.as_array().cloned().unwrap_or_default();
    // The three reads go out at once. The last read: every page lists channels and roles, so a
    // page load never waits for Discord. The member count and the bot's own roles (the wizard's
    // score checks them) never fail the page.
    let count_path = format!("/guilds/{guild}?with_counts=true");
    let bot_id = st.discord.client_id.clone();
    let (read, info, bot_roles) = tokio::join!(
        crate::ops::reads_cached(&st, guild, false),
        st.discord.call(Method::GET, &count_path, None),
        st.discord.member_roles(guild, &bot_id),
    );
    let (r, _) = read?;
    let (info, bot_roles) = (info.unwrap_or_default(), bot_roles.unwrap_or_default());
    let mut raw = list(r.channels);
    let fresh = as_discord_made(&raw);
    discord_order(&mut raw);
    let channels = raw
        .into_iter()
        .filter_map(|c| {
            let kind = match c["type"].as_i64()? {
                0 => "text",
                4 => "category",
                5 => "announcement",
                // Only the voice pickers list these (`items(.., "voices")` in the web app).
                2 => "voice",
                _ => return None,
            };
            Some(json!({"id": c["id"], "name": c["name"], "kind": kind}))
        })
        .collect::<Vec<_>>();
    // Discord's role order: the highest role first, @everyone last.
    let mut raw_roles = list(r.roles);
    raw_roles.sort_by_key(|r| std::cmp::Reverse(r["position"].as_i64().unwrap_or(0)));
    let roles = raw_roles.into_iter()
        .map(|r| json!({"id": r["id"], "name": r["name"], "managed": r["managed"], "position": r["position"], "permissions": r["permissions"], "color": r["color"]}))
        .collect::<Vec<_>>();
    Ok(Json(
        json!({"channels": channels, "roles": roles, "members": info["approximate_member_count"], "bot_roles": bot_roles,
               "system_channel": r.g["system_channel_id"], "fresh": fresh}),
    ))
}

/// No channels beyond the ones Discord makes for a new server: at most one text channel, one voice
/// channel and the two categories over them. Counted by type, since Discord translates the names.
fn as_discord_made(channels: &[Value]) -> bool {
    let count = |t: i64| channels.iter().filter(|c| c["type"] == t).count();
    let (text, voice, categories) = (count(0), count(2), count(4));
    text <= 1 && voice <= 1 && categories <= 2 && text + voice + categories == channels.len()
}

#[derive(Deserialize)]
struct MemberQ {
    /// Name to search for.
    #[serde(default)]
    q: String,
    /// Or: comma-separated user ids to show by name.
    #[serde(default)]
    ids: String,
}

/// The user picker: members matching `q`, or the members behind `ids` (at most 25, unknown ids left out).
async fn members_route(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Query(m): Query<MemberQ>,
) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    let found = if m.q.trim().is_empty() {
        // Digits only: the id becomes part of the Discord path.
        let ids = m
            .ids
            .split(',')
            .filter(|i| !i.is_empty() && i.bytes().all(|b| b.is_ascii_digit()));
        // All at once, in the order asked: the page waits for these names before it shows rows.
        let asked: Vec<_> = ids
            .take(25)
            .map(|id| {
                let (discord, id) = (st.discord.clone(), id.to_string());
                tokio::spawn(async move { discord.known_member(guild, &id).await })
            })
            .collect();
        let mut found = vec![];
        for one in asked {
            if let Ok(Ok(x)) = one.await {
                if !x.is_null() {
                    found.push(x);
                }
            }
        }
        found
    } else {
        let q = crate::discord::urlencode(m.q.trim());
        st.discord
            .call(
                Method::GET,
                &format!("/guilds/{guild}/members/search?limit=10&query={q}"),
                None,
            )
            .await?
            .as_array()
            .cloned()
            .unwrap_or_default()
    };
    let list = found
        .iter()
        .filter(|m| m["user"]["id"].is_string())
        .map(|m| {
            let u = &m["user"];
            let name = m["nick"]
                .as_str()
                .or(u["global_name"].as_str())
                .or(u["username"].as_str());
            json!({"id": u["id"], "name": name.unwrap_or_default()})
        })
        .collect::<Vec<_>>();
    Ok(Json(json!(list)))
}

#[derive(Deserialize, serde::Serialize, Default)]
pub(crate) struct Setup {
    pub(crate) expected_version: i32,
    /// Log channels to create besides the essential two; absent means only those two.
    pub(crate) logs: Option<Vec<String>>,
    /// Name of the main role (default "Member"): the made one, or the first main role renamed.
    #[serde(default)]
    pub(crate) member_name: Option<String>,
    /// Custom only: the optional Admin-only and Owner-only chats in the Staff category.
    #[serde(default)]
    pub(crate) admin_chat: bool,
    #[serde(default)]
    pub(crate) owner_chat: bool,
    /// #staff-chat and Staff Voice in the Staff category, for all staff; on unless turned off.
    #[serde(default = "yes")]
    pub(crate) staff_chat: bool,
    /// Auto Setup: move the channels outside a category into Text Channels and Voice Channels.
    /// Not given: the run first asks when there are any (owner decision 2026-12-09, question 10).
    #[serde(default)]
    pub(crate) move_loose: Option<bool>,
    /// Auto Setup: whether the golden channel ends up on. Not given: as saved, on when never saved.
    #[serde(default)]
    pub(crate) golden: Option<bool>,
    /// The settings picked in the setup, as (dot path, value): saved with the run's own changes.
    /// Not given: the page saves them itself.
    #[serde(default)]
    pub(crate) set: Option<Vec<(String, Value)>>,
    /// Raise Discord's own server settings that are weaker than Brim's.
    #[serde(default)]
    pub(crate) discord: bool,
    /// As [`After::chosen`].
    #[serde(default)]
    pub(crate) chosen: serde_json::Map<String, Value>,
    /// Go on with roles above Brim's.
    #[serde(default)]
    pub(crate) skip_above: bool,
}

fn yes() -> bool {
    true
}

/// Default staff permits, made with a role each when a server has none:
/// (name, rank, perms, whitelist). Admins are created first so they sit above Moderators.
const STAFF: [(&str, i32, &[&str], &[&str]); 2] = [
    (
        "Admins",
        2,
        &[
            "cases",
            "ban",
            "kick",
            "timeout",
            "warn",
            "slowmode",
            "purge",
            "sanitize",
            "reports",
            "tickets",
            "tags",
            "lock_channels",
            "lock_joins",
        ],
        &["automod", "reports", "words"],
    ),
    (
        "Moderators",
        1,
        &[
            "cases",
            "kick",
            "timeout",
            "warn",
            "slowmode",
            "purge",
            "sanitize",
            "reports",
            "tickets",
            "tags",
            "lock_channels",
        ],
        &["automod", "reports", "words"],
    ),
];

/// Auto Setup's staff roles with what the permits were before it: saved by [`Self::save`] when the
/// roles exist.
#[derive(serde::Serialize, Deserialize, Clone, Default)]
pub(crate) struct Staff {
    pub made: StaffRoles,
    before: Value,
    /// The server had no permits: the run makes the default Admins and Moderators ones.
    fresh: bool,
}

/// Makes or takes the staff roles of a setup.
pub(crate) async fn staff_setup(st: &AppState, guild: i64) -> Result<Staff, ApiError> {
    let before = store::read_permits(&mut *st.db.acquire().await?, guild).await?;
    let fresh = no_custom(&before);
    let made = staff_roles(st, guild, &before, fresh).await?;
    Ok(Staff {
        made,
        before,
        fresh,
    })
}

fn no_custom(p: &Value) -> bool {
    p["custom"].as_array().is_none_or(Vec::is_empty)
}

impl Staff {
    /// The roles of every level above the one of `key` in [`STAFF_ROLES`], as they were saved
    /// before the setup: the level roles, and all roles of the permits with a higher rank.
    fn above(&self, key: &str) -> Vec<&str> {
        let levels = match key {
            "owner" => vec![],
            "trusted_admin" => vec!["owner"],
            _ => vec!["owner", "trusted_admin"],
        };
        let custom = || self.before["custom"].as_array().into_iter().flatten();
        let rank = custom().find(|p| p["name"] == key);
        let rank = rank.and_then(|p| p["rank"].as_i64());
        custom()
            .filter(|p| rank.is_some_and(|r| p["rank"].as_i64() > Some(r)))
            .flat_map(|p| p["roles"].as_array().into_iter().flatten())
            .chain(levels.iter().map(|l| &self.before["levels"][*l]))
            .filter_map(Value::as_str)
            .collect()
    }

    /// The setup's own ticket staff, before [`Self::save`] stores them: the level roles, and the
    /// roles whose default permit holds Manage Tickets when the setup makes the permits.
    fn tickets(&self) -> Vec<String> {
        let permits = STAFF
            .iter()
            .filter(|(_, _, perms, _)| self.fresh && perms.contains(&"tickets"))
            .map(|(name, ..)| *name);
        permits
            .chain(brim_core::permits::ROLE_LEVELS)
            .filter_map(|name| self.made.of(name).cloned())
            .collect()
    }

    /// Stores the level roles and the default permits, in the transaction that saves the settings.
    /// Default permits only while there are still none: ones saved meanwhile are kept. True when
    /// something changed.
    pub(crate) async fn save(
        &self,
        tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
        guild: i64,
        user: i64,
    ) -> Result<bool, ApiError> {
        let mut permits = store::read_permits(tx, guild).await?;
        let now = permits["levels"].clone();
        let levels = new_levels(&self.before["levels"], &now, &self.made.levels());
        let mut changed = false;
        if levels != now {
            store::write_levels(tx, guild, &levels).await?;
            changed = true;
        }
        let fresh = self.fresh && no_custom(&permits);
        if staff_permits(&mut permits, &self.made, fresh) {
            store::write_permits(tx, guild, &permits, user).await?;
            changed = true;
        }
        Ok(changed)
    }
}

/// The staff role ids that get the staff channels: Auto Setup's staff roles, and the Staff role
/// while it is on.
pub(crate) async fn staff_ids(
    st: &AppState,
    guild: i64,
    made: &StaffRoles,
) -> Result<Vec<u64>, ApiError> {
    let mut ids: Vec<u64> = made
        .0
        .iter()
        .flatten()
        .filter_map(|r| r.parse().ok())
        .collect();
    // The one staff list: roles of a permit at or above Moderators that Auto Setup did not make.
    ids.extend(
        brim_core::permits::staff_roles(&st.db, guild)
            .await?
            .into_iter()
            .map(|r| r as u64),
    );
    // The Staff role, while on, opens the Staff channels too (next to the permit roles).
    if let Some((r, _)) = brim_core::permits::staff_role(&st.db, guild).await? {
        ids.push(r as u64);
    }
    ids.sort_unstable();
    ids.dedup();
    Ok(ids)
}

/// The level roles to store: `now` (read under the config lock), with Auto Setup's role only for a
/// level nobody changed since `before` (read before its Discord calls), so an Owner's change made
/// meanwhile is kept.
fn new_levels(before: &Value, now: &Value, made: &Value) -> Value {
    let mut out = now.as_object().cloned().unwrap_or_default();
    for (level, role) in made.as_object().into_iter().flatten() {
        if before.get(level) == now.get(level) {
            out.insert(level.clone(), role.clone());
        }
    }
    Value::Object(out)
}

/// Sets on `latest` every field that differs from `before` to `after` (arrays whole), so Auto
/// Setup's changes go onto the newest version instead of failing on a save made meanwhile.
pub(crate) fn put_changes(latest: &mut Value, before: &Value, after: &Value) {
    for c in crate::diff::diff(before, after) {
        let keys: Vec<&str> = c.path.split('/').skip(1).collect();
        let Some((last, parents)) = keys.split_last() else {
            continue;
        };
        let mut v = &mut *latest;
        for k in parents {
            if !v[*k].is_object() {
                v[*k] = json!({});
            }
            v = &mut v[*k];
        }
        let Some(obj) = v.as_object_mut() else {
            continue;
        };
        match c.new {
            Some(n) => obj.insert(last.to_string(), n),
            None => obj.remove(*last),
        };
    }
}

/// Auto Setup's standard set on open channels, when verification is on and gives a main role.
/// A member without it loses the channels (owner decision 2026-11-17: not verified, no access): the
/// first time verification is on, the bot gives every member there the role first, and later the
/// bot's `verify_sweep` gives the rest the time limit ([`start_limits`], the caller's part, once
/// the channels are Member-only). `{"failed": n}` when it ran,
/// `{"skipped": why}` when not. Callers check [`channel_access::blocked`] first.
pub(crate) async fn open_channels(
    st: &AppState,
    guild: i64,
    config: &Value,
    staff: &[u64],
) -> Value {
    // A failed list (often Discord's rate limit) is no refused channel: say so.
    let Ok(info) = channel_access::info_access(st, guild, config, staff).await else {
        return json!({"skipped": "Discord did not answer in time. Wait a minute"});
    };
    match channel_access::standard_access(st, guild, config).await {
        Some((n, _)) => json!({"failed": n.len() + info.len()}),
        None => json!({"skipped": "Brim could not list the channels"}),
    }
}

/// Has the bot give members without the verified roles the time limit (`verify_sweep`), after
/// channels became Member-only. Best effort.
pub(crate) async fn start_limits(st: &AppState, guild: i64) {
    // Later, so the bot's first-time pass (every member there gets the role) runs first.
    let at = chrono::Utc::now().timestamp() + 600;
    if let Err(e) = brim_core::jobs::enqueue_once(&st.db, guild, "verify_sweep", at).await {
        tracing::warn!(?e, guild, "queueing the verification time limits failed");
    }
}

/// Auto Setup's staff roles, highest first: (permit or level, role name, colour). The Owner role
/// is for the server owner and every Extra Owner (owner decision 2026-11-16). Each holds only Mention
/// @everyone (Moderators and up may, owner decision 2026-11-16); a role gives no power by itself.
const STAFF_ROLES: [(&str, &str, u32); 4] = [
    ("owner", "Owner", 0xE74C3C),
    ("trusted_admin", "Trusted Admin", 0xE67E22),
    ("Admins", "Admins", 0xF1C40F),
    ("Moderators", "Moderators", 0x3498DB),
];
const MENTION_EVERYONE: u64 = 1 << 17;

/// The body Auto Setup makes the role of a level (`owner`, `trusted_admin`) with.
pub(crate) fn level_role_body(level: &str) -> Option<Value> {
    let (_, name, colour) = STAFF_ROLES.iter().find(|(k, ..)| *k == level)?;
    Some(staff_body(name, *colour))
}

fn staff_body(name: &str, colour: u32) -> Value {
    make::role(
        name,
        MENTION_EVERYONE,
        json!({"color": colour, "hoist": true}),
    )
}

/// The role id Auto Setup made or reused for each entry of [`STAFF_ROLES`], same order.
#[derive(serde::Serialize, Deserialize, Clone, Default)]
pub(crate) struct StaffRoles(pub(crate) Vec<Option<String>>);

impl StaffRoles {
    pub(crate) fn of(&self, key: &str) -> Option<&String> {
        let i = STAFF_ROLES.iter().position(|(k, ..)| *k == key)?;
        self.0.get(i)?.as_ref()
    }
    /// The `permits.levels` value for [`store::write_levels`].
    fn levels(&self) -> Value {
        let mut out = serde_json::Map::new();
        for level in brim_core::permits::ROLE_LEVELS {
            if let Some(id) = self.of(level) {
                out.insert(level.into(), json!(id));
            }
        }
        Value::Object(out)
    }
}

/// Makes or reuses the staff roles. Reused (owner decision 2026-11-16, "Reuse and update"): the level's
/// role, and the first role of the Admins or Moderators permit; each gets the colour and Mention
/// @everyone, keeping its other permissions (the security score still flags dangerous ones). A
/// permit role is made only for an Admins or Moderators permit that exists, or that Auto Setup
/// makes (`new_permits`: the server has no permits yet). One Brim made in a run that could not
/// save it is taken by its name, so no second one is made.
async fn staff_roles(
    st: &AppState,
    guild: i64,
    permits: &Value,
    new_permits: bool,
) -> Result<StaffRoles, ApiError> {
    let roles = st
        .discord
        .call(Method::GET, &format!("/guilds/{guild}/roles"), None)
        .await?;
    let roles = roles.as_array().cloned().unwrap_or_default();
    let alive = |id: &str| roles.iter().find(|r| r["id"].as_str() == Some(id));
    let custom = permits["custom"].as_array().cloned().unwrap_or_default();
    let mine = crate::auto_setup::made(&st.db, guild).await?.roles;
    let mut out = vec![];
    for (key, name, colour) in STAFF_ROLES {
        let level = brim_core::permits::ROLE_LEVELS.contains(&key);
        let permit = custom.iter().find(|p| p["name"] == key);
        if !level && permit.is_none() && !new_permits {
            out.push(None);
            continue;
        }
        let existing = if level {
            permits["levels"][key].as_str().and_then(alive)
        } else {
            permit
                .and_then(|p| p["roles"].as_array())
                .into_iter()
                .flatten()
                .find_map(|r| r.as_str().and_then(alive))
        };
        let used = permits.to_string();
        let free = |r: &&Value| {
            let id = r["id"].as_str().unwrap_or_default();
            mine.contains(id) && r["name"] == name && !used.contains(&format!("\"{id}\""))
        };
        let existing = existing.or_else(|| roles.iter().find(free));
        let id = match existing {
            // A role the server made itself keeps its look (owner decision 2026-12-09, question 10).
            Some(r) if !r["id"].as_str().is_some_and(|id| mine.contains(id)) => {
                r["id"].as_str().unwrap_or_default().to_string()
            }
            Some(r) => {
                let id = r["id"].as_str().unwrap_or_default().to_string();
                let perms = r["permissions"]
                    .as_str()
                    .and_then(|p| p.parse::<u64>().ok())
                    .unwrap_or(0);
                // Hoisted: each staff role is its own group in the member list (owner decision 2026-11-17).
                let body = json!({"color": colour, "hoist": true, "permissions": (perms | MENTION_EVERYONE).to_string()});
                // A role above the bot cannot be changed; it is still the staff role.
                let r = st
                    .discord
                    .call(
                        Method::PATCH,
                        &format!("/guilds/{guild}/roles/{id}"),
                        Some(body),
                    )
                    .await;
                if let Err(e) = r {
                    tracing::warn!(?e, guild, role = id, "updating a staff role failed");
                }
                id
            }
            None => create(st, guild, None, "roles", staff_body(name, colour)).await?,
        };
        out.push(Some(id));
    }
    Ok(StaffRoles(out))
}

/// Puts the roles below the bot in one order (owner decision 2026-11-17), top to bottom: Quarantine, the
/// Brim colour role, the staff roles (Owner highest), the other roles as they were, and the
/// first main role at the bottom, also a reused one. Staff sit above the other roles, so they can
/// moderate members who hold them. Only roles Brim made (`mine`) move, and a staff role goes below
/// the server's own roles of a higher level. Returns why the roles stay as they were, for the Roles
/// step.
pub(crate) async fn order_roles(
    st: &AppState,
    guild: i64,
    staff: &Staff,
    config: &Value,
    display: Option<&str>,
    mine: &std::collections::HashSet<String>,
) -> Option<String> {
    // The server's own roles keep their place (question 10).
    let brim = |id: &&str| mine.contains(*id) || Some(*id) == display;
    let main = config["lockdown"]["main_roles"][0].as_str().filter(brim);
    let quarantine = config["antinuke"]["quarantine_role"].as_str();
    let made = STAFF_ROLES.iter().filter_map(|(key, ..)| {
        let id = staff.made.of(key)?.as_str();
        Some((id, staff.above(key)))
    });
    let first: Vec<(&str, Vec<&str>)> = [quarantine, display]
        .into_iter()
        .flatten()
        .map(|id| (id, vec![]))
        .chain(made)
        .filter(|(id, _)| brim(id))
        .collect();
    place_roles(st, guild, quarantine, &first, main).await
}

/// Puts the quarantine role that Brim made right under the bot, as a setup does. Best effort: the
/// Overview has a row while it stands lower.
pub(crate) async fn lift_quarantine(st: &AppState, guild: i64, role: &str) {
    let first = [(role, vec![])];
    if let Some(why) = place_roles(st, guild, Some(role), &first, None).await {
        tracing::warn!(
            guild,
            "the quarantine role was not put under the bot's role: {why}"
        );
    }
}

/// Puts the roles `first` right under the bot's highest role, each below the roles named with it
/// too, and `last` at the bottom; the others keep their order. A `quarantine` role that is not in
/// `first` and stands right below the bot (the rule of its Overview row) stays above them. No call
/// when they stand so already. Returns why they could not be placed.
async fn place_roles(
    st: &AppState,
    guild: i64,
    quarantine: Option<&str>,
    first: &[(&str, Vec<&str>)],
    last: Option<&str>,
) -> Option<String> {
    use brim_core::roles::{below, order, order_body, refused, top_of, Order};
    let read = async {
        let path = format!("/guilds/{guild}/roles");
        let roles = st.discord.call(Method::GET, &path, None).await?;
        let me = st.discord.bot_id().await?;
        anyhow::Ok((roles, st.discord.member_roles(guild, &me).await?))
    };
    let Ok((roles, mine)) = read.await else {
        return Some("Brim could not read the roles from Discord".into());
    };
    let id = |v: &str| v.parse::<u64>().unwrap_or(0);
    let raw: std::collections::HashMap<u64, i64> = roles
        .as_array()
        .into_iter()
        .flatten()
        .map(|r| {
            (
                id(r["id"].as_str().unwrap_or_default()),
                r["position"].as_i64().unwrap_or(0),
            )
        })
        .collect();
    let everyone = guild as u64;
    let mine: Vec<u64> = mine.iter().map(|r| id(r)).collect();
    let top = top_of(&raw, everyone, &mine);
    let now = below(&raw, everyone, top);
    let last = last.map(id).filter(|r| now.contains(r));
    let moves =
        |r: &u64| now.contains(r) && (Some(*r) == last || first.iter().any(|f| id(f.0) == *r));
    let mut want: Vec<u64> = now.iter().copied().filter(|r| !moves(r)).collect();
    let img = crate::recovery::live_image(guild, &roles, &Value::Null).roles;
    // Where the next role goes at the highest.
    let mut at = 0;
    if let Some(i) = want.iter().position(|r| Some(*r) == quarantine.map(id)) {
        let stay: Vec<_> = img.iter().filter(|r| !moves(&r.id)).cloned().collect();
        let q = stay.iter().find(|r| r.id == want[i]);
        let right = |q| brim_antinuke::security::between_bot_and(&stay, q, 0, &mine).is_empty();
        if q.is_some_and(right) {
            at = i + 1;
        }
    }
    for (r, above) in first {
        let r = id(r);
        if !now.contains(&r) || want.contains(&r) || Some(r) == last {
            continue;
        }
        let under = |a: &&str| want.iter().position(|w| *w == id(a)).map(|i| i + 1);
        at = above.iter().filter_map(under).fold(at, usize::max);
        want.insert(at, r);
        at += 1;
    }
    want.extend(last);
    let list = match order(&raw, everyone, top, &want) {
        Order::Right => return None,
        // A planned run places them when they are all made, by Discord's numbers of that moment.
        _ if crate::plan::want_roles(&want) => return None,
        Order::Send(l) => l,
    };
    let path = format!("/guilds/{guild}/roles");
    let sent = st
        .discord
        .call(Method::PATCH, &path, Some(order_body(&list)))
        .await;
    let e = sent.err()?;
    tracing::warn!(guild, ?e, "ordering the roles under the bot failed");
    if let Some(wait) = crate::discord::asked_to_wait(&e) {
        return Some(crate::discord::wait_text(wait));
    }
    let status = e.downcast_ref::<reqwest::Error>().and_then(|e| e.status());
    Some(match status.map_or(500, |s| s.as_u16()) {
        403 => refused(brim_antinuke::reach::bot_base(&img, everyone, &mine)).into(),
        s => crate::plan::plain(s, &Value::Null),
    })
}

/// Puts the staff roles on the Admins and Moderators permits: makes both permits when
/// `new_permits`, else adds the role to one that has none of it. Returns whether anything changed.
fn staff_permits(permits: &mut Value, made: &StaffRoles, new_permits: bool) -> bool {
    if new_permits {
        let custom: Vec<Value> = STAFF
            .iter()
            .map(|(name, rank, perms, whitelist)| {
                let roles: Vec<&String> = made.of(name).into_iter().collect();
                json!({"name": name, "rank": rank, "perms": perms, "whitelist": whitelist, "roles": roles})
            })
            .collect();
        permits["custom"] = json!(custom);
        return true;
    }
    let mut changed = false;
    for p in permits["custom"].as_array_mut().into_iter().flatten() {
        // Only these two: a permit named like a level must not get the level's role.
        let name = p["name"]
            .as_str()
            .filter(|n| matches!(*n, "Admins" | "Moderators"));
        let Some(id) = name.and_then(|n| made.of(n)).cloned() else {
            continue;
        };
        let roles = p["roles"].as_array().cloned().unwrap_or_default();
        if !roles.iter().any(|r| r.as_str() == Some(&id)) {
            let mut roles = roles;
            roles.push(json!(id));
            p["roles"] = json!(roles);
            changed = true;
        }
    }
    changed
}

/// Lockdown and verification need a main role; members get "Member" when they verify. Makes it
/// (or takes over a fit role with that name) and sets it, and the verification roles when empty,
/// in `config` when no main role is set. Verification with a role of its own gives the main role
/// instead. Ids of roles deleted in Discord are dropped first.
pub(crate) async fn member_role(
    st: &AppState,
    guild: i64,
    config: &mut Value,
) -> Result<Option<String>, ApiError> {
    member_role_named(st, guild, config, None, &[]).await
}

/// Brim's colour in the member list: the dashboard's main brand violet.
const BOT_COLOUR: u32 = 0x9B7BFF;
/// The Member role's colour (owner decision 2026-11-18), green next to the staff roles' red, orange,
/// yellow and blue. Given only to a Member role without a colour: a colour set by hand stays.
pub(crate) const MEMBER_COLOUR: u32 = 0x2ECC71;

/// Shows the bot as its own group in the member list in [`BOT_COLOUR`] (owner decision 2026-11-17).
/// Discord refuses a bot any change to its own role, so it gets a second role with its name and
/// no permissions: a member is listed under their highest hoisted role and coloured by their
/// highest coloured one. It goes right under the bot's role, or under the quarantine role, which
/// must stay right under the bot. Best effort.
pub(crate) async fn show_bot(
    st: &AppState,
    guild: i64,
    config: &Value,
) -> Result<String, ApiError> {
    let id = bot_colour(st, guild).await?;
    let quarantine = own(&config["antinuke"]["quarantine_role"]);
    let quarantine = quarantine.as_deref();
    // One that the server made keeps its place, as in a setup.
    let made = crate::auto_setup::made(&st.db, guild).await?.roles;
    let ours = quarantine.filter(|q| made.contains(*q));
    let first: Vec<_> = ours.into_iter().chain([&*id]).collect();
    let first: Vec<_> = first.into_iter().map(|r| (r, vec![])).collect();
    if let Some(why) = place_roles(st, guild, quarantine, &first, None).await {
        tracing::warn!(
            guild,
            "the Brim role was not put under the bot's role: {why}"
        );
    }
    Ok(id)
}

/// The role of [`show_bot`]: one the bot already holds is reused.
pub(crate) async fn bot_colour(st: &AppState, guild: i64) -> Result<String, ApiError> {
    let me = st.discord.client_id.as_str();
    let path = format!("/guilds/{guild}/roles");
    let roles = st.discord.call(Method::GET, &path, None).await?;
    let roles = roles.as_array().cloned().unwrap_or_default();
    let mine = st.discord.member_roles(guild, me).await?;
    let held = |r: &&Value| {
        r["id"]
            .as_str()
            .is_some_and(|id| mine.iter().any(|m| m == id))
    };
    let bot_role = roles.iter().filter(held).find(|r| r["managed"] == true);
    let name = bot_role
        .and_then(|r| r["name"].as_str())
        .unwrap_or("Brim")
        .to_string();
    let candidates: Vec<String> = roles
        .iter()
        .filter(held)
        .filter(|r| r["managed"] != true && r["name"] == name.as_str() && r["permissions"] == "0")
        .filter_map(|r| r["id"].as_str().map(String::from))
        .collect();
    // The one a setup made for this and saved is Brim's own: no look at the members is needed.
    let ours = crate::auto_setup::made(&st.db, guild).await?.roles;
    let ours = candidates.iter().find(|id| ours.contains(*id)).cloned();
    // Never one a member holds too: it is lifted above staff, who could then not moderate them.
    // Members not all read, or the read failed: none is reused.
    // shortcut: above 20,000 members every run makes a new role, fine until such servers use it.
    let mut others = std::collections::HashSet::new();
    let more = match candidates.is_empty() || ours.is_some() {
        true => false,
        false => crate::ops::member_pages(st, guild, |m| {
            if m["user"]["id"].as_str() != Some(me) {
                let ids = m["roles"].as_array().into_iter().flatten();
                others.extend(ids.filter_map(|r| r.as_str().map(String::from)));
            }
        })
        .await
        .unwrap_or(true),
    };
    let mut free = candidates.into_iter();
    let free = free.find(|id| !more && !others.contains(id));
    let id = match ours.or(free) {
        Some(id) => {
            let at = format!("/guilds/{guild}/roles/{id}");
            let body = json!({"color": BOT_COLOUR, "hoist": true});
            st.discord.call(Method::PATCH, &at, Some(body)).await?;
            id
        }
        None => {
            let body = make::role(&name, 0, json!({"color": BOT_COLOUR, "hoist": true}));
            let id = create(st, guild, None, "roles", body).await?;
            let at = format!("/guilds/{guild}/members/{me}/roles/{id}");
            if let Err(e) = st.discord.call(Method::PUT, &at, None).await {
                // A role the bot does not hold is never reused: removed, so a retry makes no second.
                let gone = format!("/guilds/{guild}/roles/{id}");
                let _ = st.discord.call(Method::DELETE, &gone, None).await;
                return Err(e.into());
            }
            id
        }
    };
    Ok(id)
}

/// [`member_role`] with the name Auto Setup's Custom gave (owner decision 2026-11-16: changeable, "Member"
/// by default). With a name and a main role already set, the first main role is renamed. A main or
/// verification role that Brim made is put right ([`member_role_perms`]): one with dangerous
/// permissions (Discord filled in those of @everyone) loses them, and one that lets members do
/// nothing, because a setup emptied @everyone, gets what a member needs. One the server made is
/// never changed. `not`: roles that are never taken over.
pub(crate) async fn member_role_named(
    st: &AppState,
    guild: i64,
    config: &mut Value,
    name: Option<&str>,
    not: &[String],
) -> Result<Option<String>, ApiError> {
    let empty = |v: &Value| v.as_array().is_none_or(Vec::is_empty);
    // Ids of roles deleted in Discord stay in the config: drop them first, or a saved but dead
    // main role stops the Member role from being made (owner decision 2026-11-17).
    let (roles, brims) = crate::ops::roles_and_mine(st, guild).await?;
    let bot_pos = crate::ops::top_of(&roles, &brims);
    let alive = |id: &Value| roles.iter().any(|r| id.as_str() == Some(r.id.as_str()));
    let had_verify = !empty(&config["verification"]["roles"]);
    for (s, k) in [("lockdown", "main_roles"), ("verification", "roles")] {
        if let Some(ids) = config[s][k].as_array_mut() {
            ids.retain(alive);
        }
    }
    let g = guild as u64;
    let safe =
        |r: &crate::ops::Role| brim_antinuke::security::stripped(g, g, (&[], &[]), r.perms());
    let mine = crate::auto_setup::made(&st.db, guild).await?.roles;
    let all: Vec<_> = roles.iter().map(|r| (r.id.clone(), r.perms())).collect();
    let members = way_in::Members::load(&st.db, guild, &all, &brims).await?;
    let right = |r: &crate::ops::Role| members.right(Some(r.perms()));
    let first = config["lockdown"]["main_roles"][0].clone();
    let ids: Vec<Value> = [("lockdown", "main_roles"), ("verification", "roles")]
        .iter()
        .flat_map(|(s, k)| config[*s][*k].as_array().cloned().unwrap_or_default())
        .collect();
    for r in roles.iter().filter(|r| first != *r.id && members.made(r)) {
        if ids.iter().any(|i| *i == *r.id) && right(r) != r.perms() {
            let body = json!({"permissions": right(r).to_string()});
            let at = format!("/guilds/{guild}/roles/{}", r.id);
            st.discord.call(Method::PATCH, &at, Some(body)).await?;
        }
    }
    if let Some(main) = first.as_str().map(String::from) {
        let role = roles.iter().find(|r| r.id == main);
        let mut body = json!({});
        if let Some(n) = name {
            body["name"] = json!(n);
        }
        // A Member role Brim made without a colour gets one; a role the server made keeps its look.
        if let Some(r) = role.filter(|r| members.made(r)) {
            if r.color == 0 {
                body["color"] = json!(MEMBER_COLOUR);
            }
            if right(r) != r.perms() {
                body["permissions"] = json!(right(r).to_string());
            }
        }
        if body != json!({}) {
            let at = format!("/guilds/{guild}/roles/{main}");
            // A main role above the bot keeps its name; the rest of the setup still runs.
            if let Err(e) = st.discord.call(Method::PATCH, &at, Some(body)).await {
                tracing::warn!(?e, guild, role = main, "renaming the main role failed");
            }
        }
        // Verification with no role does nothing: one whose roles were all deleted gets the main role.
        if had_verify && empty(&config["verification"]["roles"]) {
            config["verification"]["roles"] = json!([main]);
        }
        return Ok(None);
    }
    // Verification gives a role of its own: that is the members' role. A new one beside it would be a
    // role that nobody gets.
    let mut own_roles = vec![];
    if crate::overview::on(config, "verification") {
        for r in config["verification"]["roles"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let id = r.as_str().and_then(|r| r.parse().ok());
            let Some(id) = id.filter(|id| *id != g) else {
                continue;
            };
            let unfit = crate::give_role::unfit(st, guild, config, &[id]).await?;
            if unfit.is_empty() {
                own_roles.push(r.clone());
            }
        }
    }
    if !own_roles.is_empty() {
        config["lockdown"]["main_roles"] = json!(own_roles);
        return Ok(None);
    }
    let name = name.unwrap_or("Member");
    // A role with that name is taken over instead of made twice (owner decision 2026-11-17), when it is
    // fit: not @everyone, not managed, below the bot, without what a main role must not hold (the
    // @everyone rule of `stripped`), and not a permit or level role, as staff roles are.
    let permits = store::read_permits(&mut *st.db.acquire().await?, guild)
        .await?
        .to_string();
    let named = roles.iter().filter(|r| {
        r.name == name
            && r.unfit(guild, bot_pos).is_none()
            && (safe(r) == r.perms() || mine.contains(&r.id))
            && !not.contains(&r.id)
            && !permits.contains(&format!("\"{}\"", r.id))
    });
    // A role taken over is the server's own: it keeps its look (question 10).
    let id = match oldest_unused(named.map(|r| r.id.as_str()), config) {
        Some(id) => {
            let r = roles.iter().find(|r| r.id == id && mine.contains(&r.id));
            if let Some(r) = r.filter(|r| right(r) != r.perms()) {
                let body = json!({"permissions": right(r).to_string()});
                let at = format!("/guilds/{guild}/roles/{id}");
                st.discord.call(Method::PATCH, &at, Some(body)).await?;
            }
            id.to_string()
        }
        None => {
            let body = make::role(name, members.right(None), json!({"color": MEMBER_COLOUR}));
            create(st, guild, None, "roles", body).await?
        }
    };
    config["lockdown"]["main_roles"] = json!([id]);
    if empty(&config["verification"]["roles"]) {
        config["verification"]["roles"] = json!([id]);
    }
    Ok(Some(id))
}

/// A sample captcha drawn from the (unsaved) settings on the Verification page, with the bot's
/// own drawing code. Only the image goes back, never its answer.
async fn captcha_preview(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Value>,
) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    let cfg: brim_automod::join::CaptchaCfg = serde_json::from_value(b)
        .map_err(|e| ApiError::BadRequest(format!("captcha settings: {e}")))?;
    let png = tokio::task::spawn_blocking(move || brim_automod::captcha::new_captcha(&cfg).1)
        .await
        .map_err(|e| ApiError::Internal(e.into()))?;
    use base64::Engine as _;
    Ok(Json(
        json!({"png": base64::engine::general_purpose::STANDARD.encode(png)}),
    ))
}

/// Records that the server went through setup, so Overview stops asking for the wizard.
pub(crate) async fn mark_setup_done(
    db: impl sqlx::PgExecutor<'_>,
    guild: i64,
    user: i64,
) -> Result<(), ApiError> {
    sqlx::query(
        "insert into guild_setup_done (guild_id, done_by) values ($1, $2) on conflict do nothing",
    )
    .bind(guild)
    .bind(user)
    .execute(db)
    .await?;
    Ok(())
}

/// The Discord settings the wizard would raise: the ones weaker than Brim's values now. Empty when
/// Discord already has them (the step then says "Already set").
async fn discord_weaker(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    let keys: Vec<String> = weaker_settings(&st, guild).await?.keys().cloned().collect();
    Ok(Json(json!({"weaker": keys})))
}

/// The three server settings the Overview rows check (`setting_fix`), for each one Discord has
/// weaker now: Discord's key and Brim's value. A stricter value the owner chose is not in it.
pub(crate) async fn weaker_settings(
    st: &AppState,
    guild: i64,
) -> Result<serde_json::Map<String, Value>, ApiError> {
    let path = format!("/guilds/{guild}");
    Ok(weaker_in(&st.discord.call(Method::GET, &path, None).await?))
}

/// [`weaker_settings`] of a server that was read already (`now`).
pub(crate) fn weaker_in(now: &Value) -> serde_json::Map<String, Value> {
    let n = |k: &str| now[k].as_u64().unwrap_or(0);
    let mut body = serde_json::Map::new();
    for (setting, weaker) in [
        ("verification_level", n("verification_level") < 2),
        ("content_filter", n("explicit_content_filter") < 2),
        ("notifications", n("default_message_notifications") == 0),
    ] {
        if let (true, Some((key, value))) = (weaker, brim_antinuke::security::setting_fix(setting))
        {
            body.insert(key.into(), json!(value));
        }
    }
    body
}

/// The golden channel's topic. The warning post (the bot's `reply.catch.warning`, pinned) names
/// what writing there does; the topic must stay true for every action, so it names none.
const CATCH_TOPIC: &str =
    "Do not write here: Brim acts on anyone who writes. Account hacked? Change your password.";

/// Makes the golden channel (`config`'s one is reused while it exists) and turns it on; the bot
/// then posts and pins the warning. Also used by Auto Setup and the Overview fix for a deleted golden channel. The
/// caller holds [`catch_lock`] until its commit.
pub(crate) async fn make_catch(
    st: &AppState,
    guild: i64,
    config: &mut Value,
) -> Result<(), ApiError> {
    let existing = own(&config["catch"]["channel"]);
    let fresh = existing.is_none();
    // At the bottom of Information when Auto Setup made it: only verified members see it there.
    let body = match channel_access::new_catch_place(st, guild, config).await? {
        Some((parent, overwrites)) => make::channel(
            brim_antinuke::security::GOLDEN_CHANNEL,
            0,
            Access::Own(overwrites),
            json!({"parent_id": parent, "topic": CATCH_TOPIC}),
        ),
        None => {
            // @everyone: View, Send, History, Attach Files (a picture-only spam bot is caught too);
            // no reactions or embeds. The bot also deletes and pins.
            use channel_access::{BOT_CATCH, CATCH_ALLOW, CATCH_DENY};
            let overwrites = vec![
                json!({"id": guild.to_string(), "type": 0, "allow": CATCH_ALLOW.to_string(), "deny": CATCH_DENY.to_string()}),
                json!({"id": st.discord.client_id, "type": 1, "allow": BOT_CATCH.to_string()}),
            ];
            make::channel(
                brim_antinuke::security::GOLDEN_CHANNEL,
                0,
                Access::Own(overwrites),
                json!({"position": 0, "topic": CATCH_TOPIC}),
            )
        }
    };
    let channel = create(st, guild, existing, "channels", body).await?;
    config["catch"]["channel"] = json!(channel);
    config["catch"]["enabled"] = json!(true);
    // A golden channel made to run: its module goes on too (the callers ask the module bar).
    if config["modules"]["protection"] == false {
        config["modules"]["protection"] = json!(true);
    }
    if fresh {
        config["catch"]["keep_top"] = json!(true);
    }
    Ok(())
}

/// [`make_catch`] turns the Protection module on: a person who saves it asks that switch first, so
/// Discord gets no channel for one who may not.
pub(crate) async fn may_switch_on_catch(
    st: &AppState,
    s: &Sess,
    guild: i64,
    config: &Value,
) -> Result<(), ApiError> {
    if config["modules"]["protection"] != false {
        return Ok(());
    }
    let mut on = config.clone();
    on["modules"]["protection"] = json!(true);
    let (min, step_up) = access::config_bar(config, &on);
    api::require(st, s, guild, min, step_up).await?;
    Ok(())
}

/// One golden channel setup at a time per server: two at once made two channels. Held until the
/// caller's commit, then ended with [`Held::done`]. The version is read again under the lock: a
/// setup that ended after the caller's read would get a second channel.
pub(crate) async fn catch_lock(st: &AppState, guild: i64, expected: i32) -> Result<Held, ApiError> {
    let mut held = Held(Some(st.db.begin().await?));
    let locked = async {
        held.golden(guild).await?;
        held.unchanged(st, guild, expected).await
    }
    .await;
    held.or_done(locked).await
}

/// The golden channel: at the bottom of the Information category when Auto Setup made one, else
/// on top of the list (uncategorized channels sit above every category); members may only read
/// and write plain text. Turns the golden channel on; an already set
/// channel is reused.
async fn catch_channel(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Setup>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, true).await?;
    crate::sections::not_protecting(&st, guild).await?;
    let (cur, mut config) = store::current(&st.db, guild).await?;
    if cur != b.expected_version {
        return Err(ApiError::Conflict(cur));
    }
    may_switch_on_catch(&st, &s, guild, &config).await?;
    let held = catch_lock(&st, guild, cur).await?;
    let (made, t) = crate::discord::recording(make_catch(&st, guild, &mut config)).await;
    let saved = async {
        made?;
        let mut tx = st.db.begin().await?;
        let v = store::commit(&mut tx, guild, b.expected_version, &config, s.user_id).await?;
        tx.commit().await?;
        Ok::<_, ApiError>(v)
    }
    .await;
    held.done().await;
    // Also after a failed save: the channel Brim made stays.
    crate::layout::record_own(&st, guild, s.user_id, "golden channel setup", &t).await;
    let version = saved?;
    api::log_by(
        &st,
        &s,
        guild,
        &config,
        Some(version),
        "set up the golden channel",
    )
    .await;
    let channel = &config["catch"]["channel"];
    Ok(Json(json!({"version": version, "channel": channel})))
}

/// How many members the golden channel caught in this server (counted since 2026-11-25).
async fn catch_count(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    let n = brim_core::stats::caught_total(&st.db, guild).await?;
    Ok(Json(json!({"count": n})))
}

/// One click: a private "Tickets" category with #ticket-logs. Channels already set are reused.
async fn tickets_setup(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Setup>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, true).await?;
    crate::sections::not_protecting(&st, guild).await?;
    let (cur, mut config) = store::current(&st.db, guild).await?;
    if cur != b.expected_version {
        return Err(ApiError::Conflict(cur));
    }
    let held = hold(&st, guild, Some(cur), false, true).await?;
    let (log, touched) = crate::discord::recording(ticket_channels(&st, guild, &mut config)).await;
    let saved = async {
        let log = log?;
        let mut tx = st.db.begin().await?;
        let version = store::commit(&mut tx, guild, cur, &config, s.user_id).await?;
        tx.commit().await?;
        Ok::<_, ApiError>((version, log))
    }
    .await;
    held.done().await;
    crate::layout::record_own(&st, guild, s.user_id, "Tickets setup", &touched).await;
    let (version, log) = saved?;
    api::log_by(&st, &s, guild, &config, Some(version), "set up tickets").await;
    Ok(Json(json!({"version": version, "channel": log})))
}

/// Makes the Tickets category and #ticket-logs (each only when unset) and turns Tickets on in
/// `config`. Returns the log channel.
pub(crate) async fn ticket_channels(
    st: &AppState,
    guild: i64,
    config: &mut Value,
) -> Result<String, ApiError> {
    ticket_channels_for(st, guild, config, vec![]).await
}

/// [`ticket_channels`], also for the staff roles `more` that are not saved yet.
async fn ticket_channels_for(
    st: &AppState,
    guild: i64,
    config: &mut Value,
    more: Vec<String>,
) -> Result<String, ApiError> {
    let mut staff: Vec<String> = brim_core::permits::ticket_staff_roles(&st.db, guild)
        .await?
        .iter()
        .map(i64::to_string)
        .collect();
    // Discord refuses a channel with an overwrite for a deleted role. A failed read keeps them all.
    let roles = format!("/guilds/{guild}/roles");
    if let Ok(Value::Array(live)) = st.discord.call(Method::GET, &roles, None).await {
        staff.retain(|r| live.iter().any(|l| l["id"] == r.as_str()));
    }
    staff.extend(more);
    staff.sort_unstable();
    staff.dedup();
    // One rule with the bot's maker (`brim_core::push::access::ticket_category`).
    let ids: Vec<u64> = staff.iter().filter_map(|r| r.parse().ok()).collect();
    let bot: u64 = st.discord.client_id.parse().unwrap_or(0);
    let hidden: Vec<Value> = brim_core::push::access::ticket_category(guild as u64, bot, &ids)
        .iter()
        .map(crate::ops::with_id)
        .collect();
    let t = config["tickets"].clone();
    let category = create(
        st,
        guild,
        own(&t["category"]),
        "channels",
        make::channel("Tickets", 4, Access::Own(hidden.clone()), json!({})),
    )
    .await?;
    // The log goes with the other logs, in the one shared Logs category, made when missing (owner decision 11-15).
    let (parent, follow) = if own(&t["log_channel"]).is_some() {
        (None, false)
    } else {
        let channels = st
            .discord
            .call(Method::GET, &format!("/guilds/{guild}/channels"), None)
            .await?;
        let main: Vec<u64> = config["lockdown"]["main_roles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r.as_str()?.parse().ok())
            .collect();
        let logs = self::category(
            st,
            guild,
            &channels,
            brim_antinuke::security::LOGS_CATEGORY,
            &main,
        )
        .await?;
        let img = crate::recovery::live_image(guild, &json!([]), &channels);
        let ids: Vec<u64> = staff.iter().filter_map(|r| r.parse().ok()).collect();
        let follow = img
            .channels
            .iter()
            .find(|c| c.id.to_string() == logs)
            .is_some_and(|c| brim_antinuke::security::ticket_log_follows(c, &ids));
        (Some(logs), follow)
    };
    let parent = parent.unwrap_or_else(|| category.clone());
    // No overwrites given: it takes the Logs category's, lock included (owner decision 2026-11-18).
    let access = match follow {
        true => Access::Category,
        false => Access::Own(locked(&hidden, guild, &st.discord.client_id)),
    };
    let body = make::channel("ticket-logs", 0, access, json!({"parent_id": parent}));
    let log = create(st, guild, own(&t["log_channel"]), "channels", body).await?;
    if !config["tickets"].is_object() {
        config["tickets"] = json!({});
    }
    let tickets = &mut config["tickets"];
    tickets["enabled"] = json!(true);
    tickets["category"] = json!(category);
    tickets["log_channel"] = json!(log);
    // One set up before the rule sits elsewhere, often in Tickets. Best effort.
    let mut moves = vec![];
    match logs_back(st, guild, config, &mut moves).await {
        // A refusal is logged; the Overview row "Ticket log not with the other logs" shows it.
        Ok(()) => {
            channel_access::send_moves(st, guild, moves).await;
        }
        Err(e) => tracing::warn!(?e, guild, "moving the ticket log into Logs failed"),
    }
    Ok(log)
}

/// Turning Temporary voice channels on with no create channel: makes the "Voice" category and one
/// "Join to create" channel in it (each only when unset), and puts both in `config`.
pub(crate) async fn voice_channels(
    st: &AppState,
    guild: i64,
    config: &mut Value,
) -> Result<(), ApiError> {
    let v = config["voice"].clone();
    // Both are made with the standard set, so no unverified member sees them for a moment.
    let ows = channel_access::new_open(st, guild, config).await;
    let category = create(
        st,
        guild,
        own(&v["category"]),
        "channels",
        make::channel("Voice", 4, Access::Own(ows.clone()), json!({})),
    )
    .await?;
    let channel = create(
        st,
        guild,
        None,
        "channels",
        make::channel(
            VOICE_CREATOR,
            2,
            Access::Own(ows),
            json!({"parent_id": category}),
        ),
    )
    .await?;
    config["voice"]["category"] = json!(category);
    config["voice"]["creators"] = json!([{"channel": channel}]);
    config["voice"]["made"] = json!(true);
    config["voice"]["made_channel"] = json!(channel);
    Ok(())
}

/// The locks of [`module_channels`], held until the config is saved. `done` ends them: a dropped
/// transaction keeps its advisory locks until its ROLLBACK runs later (pitfalls/data/lock-key-or-scope-wrong.md).
pub(crate) struct Held(Option<sqlx::Transaction<'static, sqlx::Postgres>>);

impl Held {
    /// Channel Setup's draft lock, shared: a running push waits, other setups do not.
    async fn drafts(&mut self, guild: i64) -> Result<(), ApiError> {
        let Some(tx) = self.0.as_mut() else {
            return Ok(());
        };
        let shared = "select pg_try_advisory_xact_lock_shared(hashtextextended($1, 0))";
        match try_lock(tx, shared, &format!("channel_drafts:{guild}")).await? {
            true => Ok(()),
            false => Err(ApiError::Busy(
                "another Channel Setup change is running; try again in a moment",
            )),
        }
    }

    async fn log(&mut self, guild: i64) -> Result<(), ApiError> {
        let busy = "the log channels are being made already; reload in a moment";
        self.alone(format!("log_setup:{guild}"), busy).await
    }

    async fn golden(&mut self, guild: i64) -> Result<(), ApiError> {
        let busy = "the golden channel is being set up already; reload in a moment";
        self.alone(format!("catch_setup:{guild}"), busy).await
    }

    /// The bot takes this lock too, when it makes the channel at a join (`verify::ensure_channel`).
    async fn verification(&mut self, guild: i64) -> Result<(), ApiError> {
        let busy = "the verification channel is being set up already; reload in a moment";
        self.alone(brim_core::setup_run::verification_lock(guild as u64), busy)
            .await
    }

    async fn alone(&mut self, key: String, busy: &'static str) -> Result<(), ApiError> {
        let Some(tx) = self.0.as_mut() else {
            return Ok(());
        };
        let alone = "select pg_try_advisory_xact_lock(hashtextextended($1, 0))";
        match try_lock(tx, alone, &key).await? {
            true => Ok(()),
            false => Err(ApiError::Busy(busy)),
        }
    }

    /// Refuses a config that another save replaced since the caller read `expected`.
    async fn unchanged(&self, st: &AppState, guild: i64, expected: i32) -> Result<(), ApiError> {
        match store::current(&st.db, guild).await?.0 {
            cur if cur == expected => Ok(()),
            cur => Err(ApiError::Conflict(cur)),
        }
    }

    /// Ends the locks when `r` failed; else gives them back to hold until the commit.
    async fn or_done(self, r: Result<(), ApiError>) -> Result<Held, ApiError> {
        match r {
            Ok(()) => Ok(self),
            Err(e) => {
                self.done().await;
                Err(e)
            }
        }
    }

    pub(crate) async fn done(self) {
        if let Some(tx) = self.0 {
            if let Err(e) = tx.rollback().await {
                tracing::warn!("module channel lock release failed: {e}");
            }
        }
    }
}

/// Refuses a write while Brim protects the server (protection first, owner decision 2026-12-05):
/// every Fix, setup and Discord write of the dashboard asks this first (`brim_core::protect`).
pub(crate) async fn not_protecting(st: &AppState, guild: i64) -> Result<(), ApiError> {
    match brim_core::protect::why(&st.db, guild).await? {
        Some(why) => Err(ApiError::BadRequest(brim_core::protect::refusal(why))),
        None => Ok(()),
    }
}

/// The channels a part needs when it goes on, made by the one code of a section save and a
/// settings import: Tickets (category and #ticket-logs) and Temporary voice (Voice category and one
/// create channel). Turning Temporary voice off removes what Brim made. `stored` is the saved
/// config at `expected`, `config` the one to save. Refused while Brim protects the server. Holds
/// the Channel Setup draft lock shared (a running push pauses) and one setup lock per part, so a
/// second tab makes no second set; the caller ends them with [`Held::done`] after its commit.
pub(crate) async fn module_channels(
    st: &AppState,
    guild: i64,
    expected: i32,
    stored: &Value,
    config: &mut Value,
) -> Result<Held, ApiError> {
    let parts = Parts::of(stored, config);
    if !parts.any() {
        return Ok(Held(None));
    }
    let voice = parts.voice || parts.cleanup;
    let held = hold(st, guild, Some(expected), voice, parts.tickets).await?;
    let made = async {
        if parts.off {
            voice_cleanup(st, guild, stored, config).await;
        }
        if parts.voice {
            voice_channels(st, guild, config).await?;
        }
        if parts.tickets {
            ticket_channels(st, guild, config).await?;
        }
        if parts.quarantine {
            quarantine_moved(st, guild, stored, config).await?;
        }
        Ok(())
    }
    .await;
    held.or_done(made).await
}

/// [`module_channels`] with what it wrote, for [`crate::layout::record_own`] after the save. When it fails
/// part way, the saved layout takes what it made by then here.
pub(crate) async fn module_channels_recorded(
    st: &AppState,
    guild: i64,
    user: i64,
    note: &str,
    expected: i32,
    stored: &Value,
    config: &mut Value,
) -> Result<(Held, crate::discord::Touched), ApiError> {
    let (held, touched) =
        crate::discord::recording(module_channels(st, guild, expected, stored, config)).await;
    match held {
        Ok(held) => Ok((held, touched)),
        Err(e) => {
            crate::layout::record_own(st, guild, user, note, &touched).await;
            Err(e)
        }
    }
}

/// What [`module_channels`] makes or removes between two configs.
#[derive(Clone, Copy)]
pub(crate) struct Parts {
    pub tickets: bool,
    pub voice: bool,
    /// Temporary voice went off; `cleanup` when Brim made its channels.
    pub off: bool,
    pub cleanup: bool,
    /// Another quarantine channel is picked.
    pub quarantine: bool,
}

impl Parts {
    pub(crate) fn of(stored: &Value, config: &Value) -> Parts {
        let unset = |v: &Value| v.as_str().is_none_or(str::is_empty);
        let changed = |c: &Value, k: &str| c[k] != stored[k];
        let t = &config["tickets"];
        let tickets = changed(config, "tickets")
            && t["enabled"] == true
            && (unset(&t["category"]) || unset(&t["log_channel"]));
        let v = &config["voice"];
        let on = v["enabled"] == true;
        let voice =
            changed(config, "voice") && on && v["creators"].as_array().is_none_or(Vec::is_empty);
        let off = stored["voice"]["enabled"] == true && !on;
        let cleanup = off && stored["voice"]["made"] == true;
        // A new quarantine channel gets its shape at once, and the one before it the full deny.
        let qc = |c: &Value| own(&c["antinuke"]["quarantine_channel"]);
        let quarantine =
            qc(config) != qc(stored) && own(&config["antinuke"]["quarantine_role"]).is_some();
        Parts {
            tickets,
            voice,
            off,
            cleanup,
            quarantine,
        }
    }

    fn any(self) -> bool {
        self.tickets || self.voice || self.cleanup || self.quarantine
    }
}

/// A planned setup's part of [`module_channels`], one part at a time: `tickets`, `voice` or
/// `antinuke`. The run holds the locks itself ([`run_locks`]).
pub(crate) async fn module_part(
    st: &AppState,
    guild: i64,
    part: &str,
    stored: &Value,
    config: &mut Value,
    staff: &Staff,
) -> Result<(), ApiError> {
    let parts = Parts::of(stored, config);
    match part {
        "tickets" if parts.tickets => {
            ticket_channels_for(st, guild, config, staff.tickets()).await?;
        }
        "voice" if parts.voice => voice_channels(st, guild, config).await?,
        "voice" if parts.off => voice_cleanup(st, guild, stored, config).await,
        "antinuke" if parts.quarantine => quarantine_moved(st, guild, stored, config).await?,
        _ => {}
    }
    Ok(())
}

/// Every lock a setup run needs until its settings are saved: Channel Setup's draft lock, so a push
/// waits, and the setup locks of the parts, of the log channels, of the golden channel and of the
/// verification channel, so no other tab and not the bot makes a second set.
/// `expected`: the config version the plan was made on.
pub(crate) async fn run_locks(
    st: &AppState,
    guild: i64,
    expected: Option<i32>,
) -> Result<Held, ApiError> {
    let mut held = hold(st, guild, expected, true, true).await?;
    let alone = async {
        held.log(guild).await?;
        held.verification(guild).await?;
        held.golden(guild).await
    }
    .await;
    held.or_done(alone).await
}

const SAME_CHANNEL: &str =
    "The verification channel cannot be the quarantine channel too. Pick another channel.";

/// The verification channel and the quarantine channel are two channels. A change that makes them
/// one is refused from both sides; a pair that is stored so already stays.
pub(crate) fn channels_apart(new: &Value, old: &Value) -> Result<(), ApiError> {
    let pair = |c: &Value| {
        (
            own(&c["verification"]["channel"]),
            own(&c["antinuke"]["quarantine_channel"]),
        )
    };
    let (verification, quarantine) = pair(new);
    if verification.is_some() && verification == quarantine && pair(new) != pair(old) {
        return Err(ApiError::BadRequest(SAME_CHANNEL.into()));
    }
    Ok(())
}

/// The quarantine channel changed: the new one must be a text channel of this server and not the
/// verification channel. It gets its shape and at least [`QCHAN_SLOWMODE`] seconds of slowmode,
/// and the channel before it gets the full deny (a deleted one is skipped).
///
/// [`QCHAN_SLOWMODE`]: brim_core::sections::QCHAN_SLOWMODE
async fn quarantine_moved(
    st: &AppState,
    guild: i64,
    stored: &Value,
    config: &Value,
) -> Result<(), ApiError> {
    let qc = |c: &Value| own(&c["antinuke"]["quarantine_channel"]);
    let Some(role) = own(&config["antinuke"]["quarantine_role"]) else {
        return Ok(());
    };
    if let Some(new) = qc(config) {
        if own(&config["verification"]["channel"]).as_deref() == Some(new.as_str()) {
            return Err(ApiError::BadRequest(SAME_CHANNEL.into()));
        }
        let c = st
            .discord
            .call(Method::GET, &format!("/channels/{new}"), None)
            .await
            .map_err(|_| {
                ApiError::BadRequest(
                    "Brim could not read the quarantine channel from Discord. Pick it again."
                        .into(),
                )
            })?;
        if c["guild_id"].as_str() != Some(guild.to_string().as_str()) || c["type"] != 0 {
            return Err(ApiError::BadRequest(
                "The quarantine channel must be a text channel of this server.".into(),
            ));
        }
        quarantine_put(st, &role, &new, config).await?;
        let slow = brim_core::sections::QCHAN_SLOWMODE;
        if c["rate_limit_per_user"].as_u64().unwrap_or(0) < u64::from(slow) {
            let body = json!({"rate_limit_per_user": slow});
            st.discord
                .call(Method::PATCH, &format!("/channels/{new}"), Some(body))
                .await?;
        }
    }
    if let Some(old) = qc(stored).filter(|o| Some(o) != qc(config).as_ref()) {
        if let Err(e) = quarantine_put(st, &role, &old, config).await {
            tracing::warn!(
                ?e,
                channel = old,
                "denying the old quarantine channel failed"
            );
        }
    }
    Ok(())
}

/// The checks and locks before Brim makes or removes a part's channels: refused while Brim protects
/// the server; the Channel Setup draft lock shared (a running push pauses) and the part's own setup
/// lock (a second tab makes no second set), all in one transaction; then the version read again
/// under the locks, before any Discord call.
async fn hold(
    st: &AppState,
    guild: i64,
    expected: Option<i32>,
    voice: bool,
    tickets: bool,
) -> Result<Held, ApiError> {
    not_protecting(st, guild).await?;
    let mut held = Held(Some(st.db.begin().await?));
    let locked = async {
        held.drafts(guild).await?;
        let tx = held.0.as_mut().expect("just made");
        let alone = "select pg_try_advisory_xact_lock(hashtextextended($1, 0))";
        if voice && !try_lock(tx, alone, &format!("voice_setup:{guild}")).await? {
            return Err(ApiError::Busy(
                "Voice channels are being set up in another tab; reload in a moment",
            ));
        }
        if tickets && !try_lock(tx, alone, &format!("tickets_setup:{guild}")).await? {
            return Err(ApiError::Busy(
                "Tickets are being turned on in another tab; reload in a moment",
            ));
        }
        match expected {
            Some(e) => held.unchanged(st, guild, e).await,
            None => Ok(()),
        }
    }
    .await;
    held.or_done(locked).await
}

/// One log channel setup at a time per server: two at once made each channel twice. A Channel Setup
/// push waits, or it would put back the access of a log category made private. The version is read
/// again under the locks, before any Discord call. Held until the caller's commit, then ended with
/// [`Held::done`].
pub(crate) async fn log_lock(st: &AppState, guild: i64, expected: i32) -> Result<Held, ApiError> {
    let mut held = Held(Some(st.db.begin().await?));
    let locked = async {
        held.drafts(guild).await?;
        held.log(guild).await?;
        held.unchanged(st, guild, expected).await
    }
    .await;
    held.or_done(locked).await
}

async fn try_lock(
    tx: &mut sqlx::Transaction<'static, sqlx::Postgres>,
    sql: &'static str,
    key: &str,
) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar(sql)
        .bind(key)
        .fetch_one(&mut **tx)
        .await?)
}

/// Turning Temporary voice channels off: the create channel and the category Brim made go, when no
/// temporary channel is open. Only what Brim made: a create channel the owner added stays, and the
/// category stays while any other channel is in it, so none comes loose. `stored` is the saved
/// config, never the submitted one. Best effort; a refusal leaves them.
pub(crate) async fn voice_cleanup(st: &AppState, guild: i64, stored: &Value, config: &mut Value) {
    let v = &stored["voice"];
    let (true, Some(category)) = (v["made"] == true, own(&v["category"])) else {
        return;
    };
    if brim_core::temp_voice::open_count(&st.db, guild)
        .await
        .unwrap_or(1)
        > 0
    {
        return;
    }
    let Ok(all) = st
        .discord
        .call(Method::GET, &format!("/guilds/{guild}/channels"), None)
        .await
    else {
        return;
    };
    let all = all.as_array().cloned().unwrap_or_default();
    let remove = brim_made_voice(v, &category, &all);
    let left: Vec<Value> = v["creators"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| own(&c["channel"]).is_none_or(|id| !remove.contains(&id)))
        .cloned()
        .collect();
    let mut gone = remove.clone();
    let others = all.iter().any(|c| {
        c["parent_id"].as_str() == Some(category.as_str())
            && c["id"]
                .as_str()
                .is_some_and(|id| !remove.iter().any(|r| r == id))
    });
    if !others
        && all
            .iter()
            .any(|c| c["id"].as_str() == Some(category.as_str()))
    {
        gone.push(category.clone());
    }
    for id in &gone {
        if let Err(e) = st
            .discord
            .call(Method::DELETE, &format!("/channels/{id}"), None)
            .await
        {
            if !crate::discord::not_found(&e) {
                tracing::warn!(?e, guild, "removing a voice create channel failed");
                return;
            }
        }
    }
    let category_gone = gone.contains(&category);
    config["voice"]["category"] = if category_gone {
        Value::Null
    } else {
        json!(category)
    };
    config["voice"]["creators"] = json!(left);
    config["voice"]["made"] = json!(!category_gone);
    config["voice"]["made_channel"] = Value::Null;
}

/// The create channel Brim made in its Voice category (`made_channel`; a config from before that
/// field: a create channel still named "Join to create" there).
fn brim_made_voice(v: &Value, category: &str, all: &[Value]) -> Vec<String> {
    // The key set (also to null after a cleanup) means a config that knows what Brim made; only
    // an older config without it falls back to the name.
    let legacy = v.get("made_channel").is_none();
    let made = own(&v["made_channel"]);
    v["creators"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| own(&c["channel"]))
        .filter(|id| {
            all.iter().any(|c| {
                c["id"].as_str() == Some(id.as_str())
                    && c["type"] == 2
                    && c["parent_id"].as_str() == Some(category)
                    && match &made {
                        Some(m) => m == id,
                        None => legacy && c["name"] == VOICE_CREATOR,
                    }
            })
        })
        .collect()
}

const VOICE_CREATOR: &str = "Join to create";

/// The verification channel while verification ends up on: a set one that lives is kept, else one
/// Brim made that no setting uses, else a new one. It is made whole, with the shape the bot makes.
pub(crate) async fn verification_channel(
    st: &AppState,
    guild: i64,
    config: &mut Value,
) -> Result<(), ApiError> {
    let on =
        config["verification"]["enabled"] == true && config["modules"]["server_joins"] != false;
    if !on {
        return Ok(());
    }
    if let Some(id) = own(&config["verification"]["channel"]) {
        if lives(st, guild, "channels", &id).await? {
            return Ok(());
        }
    }
    let path = format!("/guilds/{guild}/channels");
    let all = st.discord.call(Method::GET, &path, None).await?;
    let mine = crate::auto_setup::made(&st.db, guild).await?.channels;
    let name = brim_core::shapes::VERIFY_NAME;
    let left = all
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["type"] == 0 && c["name"] == name)
        .filter_map(|c| c["id"].as_str())
        .filter(|id| mine.contains(*id));
    let id = match oldest_unused(left, config).map(String::from) {
        Some(id) => id,
        None => {
            let ids = |v: &[Value]| -> Vec<u64> {
                v.iter().filter_map(|r| r.as_str()?.parse().ok()).collect()
            };
            let body = brim_core::shapes::verification_body(
                guild as u64,
                st.discord.client_id.parse().unwrap_or_default(),
                &ids(brim_automod::join::verify_roles_of(config)),
                own(&config["antinuke"]["quarantine_role"]).and_then(|q| q.parse().ok()),
                None,
            );
            create(st, guild, None, "channels", body).await?
        }
    };
    config["verification"]["channel"] = json!(id);
    Ok(())
}

/// The log channels that Brim made and that stand outside every category, as when somebody deleted
/// it in Discord, each with its category. One that somebody put into another category stays there.
pub(crate) async fn lost_logs(
    st: &AppState,
    guild: i64,
    config: &Value,
    chans: &[brim_antinuke::ChannelImg],
) -> Result<Vec<(u64, &'static str)>, ApiError> {
    let events = config["logging"]["events"].as_object();
    let events = events.into_iter().flat_map(|e| e.values());
    let logs = LOG_CHANNELS
        .iter()
        .map(|(p, n)| (at(config, p), log_home(n)));
    let mut out: Vec<(u64, &str)> = vec![];
    for (id, home) in logs.chain(events.map(|v| (v, log_home("discord-logs")))) {
        let Some(id) = own(id).and_then(|i| i.parse().ok()) else {
            continue;
        };
        let lost = chans.iter().any(|c| c.id == id && c.parent.is_none());
        if lost && !out.iter().any(|o| o.0 == id) {
            out.push((id, home));
        }
    }
    if !out.is_empty() {
        let made = crate::auto_setup::made(&st.db, guild).await?.channels;
        out.retain(|c| made.contains(&c.0.to_string()));
    }
    Ok(out)
}

/// Moves the log channels of [`lost_logs`] back into their category, made when missing, and the
/// ticket log into Logs with the other log channels (owner decision 2026-11-17). They keep their
/// own overwrites, which only staff let in.
pub(crate) async fn logs_back(
    st: &AppState,
    guild: i64,
    config: &Value,
    moves: &mut Vec<Value>,
) -> Result<(), ApiError> {
    let channels = st
        .discord
        .call(Method::GET, &format!("/guilds/{guild}/channels"), None)
        .await?;
    let img = crate::recovery::live_image(guild, &json!([]), &channels);
    let mut back = lost_logs(st, guild, config, &img.channels).await?;
    let log = own(&config["tickets"]["log_channel"]).and_then(|l| l.parse().ok());
    if let Some(log) =
        log.filter(|_| brim_antinuke::security::ticket_log_check(&img.channels, log, &[]).is_some())
    {
        back.retain(|c| c.0 != log);
        back.push((log, brim_antinuke::security::LOGS_CATEGORY));
    }
    if back.is_empty() {
        return Ok(());
    }
    let main: Vec<u64> = config["lockdown"]["main_roles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str()?.parse().ok())
        .collect();
    for home in ["Logs", "Staff"] {
        let here: Vec<u64> = back.iter().filter(|c| c.1 == home).map(|c| c.0).collect();
        if here.is_empty() {
            continue;
        }
        let to = category(st, guild, &channels, home, &main).await?;
        moves.extend(
            here.iter()
                .map(|c| json!({"id": c.to_string(), "parent_id": to, "lock_permissions": false})),
        );
    }
    Ok(())
}

/// Discord's upload limit for the bot; a ticket log file is never larger.
const TRANSCRIPT_MAX: u64 = 25 << 20;

/// The conversation file of a closed ticket, read from the ticket log message that holds it.
async fn ticket_log(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, channel, message)): Path<(i64, u64, u64)>,
) -> Res {
    // T-02: a transcript is private ticket content, so Viewer is not enough.
    api::staff(&st, &s, guild, &["tickets"]).await?;
    // Only a transcript recorded for this server, or a channel this server ever had as its
    // ticket log (older files), so no other bot file is served.
    let was_log: bool = sqlx::query_scalar(
        "select exists(select 1 from ticket_transcripts
                       where guild_id = $1 and log_channel_id = $3 and log_message_id = $4)
             or exists(select 1 from guild_config
                       where guild_id = $1 and config #>> '{tickets,log_channel}' = $2)",
    )
    .bind(guild)
    .bind(channel.to_string())
    .bind(channel as i64)
    .bind(message as i64)
    .fetch_one(&st.db)
    .await?;
    if !was_log {
        return Err(ApiError::NotFound);
    }
    // The bot token reads every server's channels, so only this server's files are served.
    let ch = st
        .discord
        .call(Method::GET, &format!("/channels/{channel}"), None)
        .await
        .map_err(|_| ApiError::NotFound)?;
    if ch["guild_id"].as_str() != Some(guild.to_string().as_str()) {
        return Err(ApiError::NotFound);
    }
    let m = st
        .discord
        .call(
            Method::GET,
            &format!("/channels/{channel}/messages/{message}"),
            None,
        )
        .await
        .map_err(|_| ApiError::NotFound)?;
    if m["author"]["id"].as_str() != Some(st.discord.client_id.as_str()) {
        return Err(ApiError::NotFound);
    }
    let file = m["attachments"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|a| {
            a["filename"]
                .as_str()
                .is_some_and(|f| f.starts_with("ticket_log_"))
        })
        .ok_or(ApiError::NotFound)?;
    // Fetched with the dashboard's client, so only Discord's file host and a size Discord upholds.
    let cdn = |u: &str| u.starts_with("https://cdn.discordapp.com/");
    let url = file["url"]
        .as_str()
        .filter(|u| cdn(u))
        .filter(|_| file["size"].as_u64().is_some_and(|n| n <= TRANSCRIPT_MAX))
        .ok_or(ApiError::NotFound)?;
    let r = st.discord.http.get(url).send().await?.error_for_status()?;
    // The shared client follows redirects, so the final address must still be Discord's.
    if !cdn(r.url().as_str()) {
        return Err(ApiError::NotFound);
    }
    let body = brim_automod::sites::read_capped(r, TRANSCRIPT_MAX as usize).await?;
    let text = String::from_utf8_lossy(&body);
    Ok(Json(json!({"file": file["filename"], "text": text})))
}

fn at<'a>(config: &'a Value, path: &[&str]) -> &'a Value {
    path.iter().fold(config, |v, k| &v[*k])
}

pub(crate) fn own(v: &Value) -> Option<String> {
    v.as_str().filter(|s| !s.is_empty()).map(String::from)
}

/// Of `ids`, the oldest (lowest snowflake) that `config` does not use. A setup takes it over
/// instead of making a second one with the same name, and never deletes it: it can be the
/// server's own channel or role with years of history (owner decision 11-17).
fn oldest_unused<'a>(ids: impl IntoIterator<Item = &'a str>, config: &Value) -> Option<&'a str> {
    let used = config.to_string();
    ids.into_iter()
        .filter(|id| !used.contains(&format!("\"{id}\"")))
        .min_by_key(|id| id.parse::<u64>().unwrap_or(u64::MAX))
}

/// The oldest text channel named `name` that `config` does not use ([`oldest_unused`]).
/// `brim-logs` also takes a `tommybot-logs` channel, made before the bot was renamed.
fn unused_channel(channels: &Value, config: &Value, name: &str) -> Option<String> {
    let old = (name == "brim-logs").then_some("tommybot-logs");
    let named = channels
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["type"] == 0 && (c["name"] == name || old.is_some_and(|o| c["name"] == o)))
        .filter_map(|c| c["id"].as_str());
    oldest_unused(named, config).map(String::from)
}

/// The quarantine role. A picked role is kept and stripped of every permission. With none picked,
/// the oldest unused role named Quarantine that no member holds is taken over the same way, and a
/// new one is made only when there is none. Other roles named Quarantine are left alone. A role that cannot be one
/// (@everyone, managed, not below the bot) is never used.
pub(crate) async fn quarantine_role(
    st: &AppState,
    guild: i64,
    config: &Value,
) -> Result<String, ApiError> {
    let (roles, bot_pos) = crate::ops::roles_and_bot_pos(st, guild).await?;
    let fit = |r: &crate::ops::Role| r.unfit(guild, bot_pos).is_none();
    let made = crate::auto_setup::made(&st.db, guild).await?.roles;
    let ours = |id: &str| made.contains(id);
    // One that is deleted in Discord is not in the list.
    let picked = own(&config["antinuke"]["quarantine_role"]);
    let picked = picked.filter(|id| roles.iter().any(|r| r.id == *id && fit(r)));
    let named: Vec<&str> = roles
        .iter()
        .filter(|r| r.name == "Quarantine" && fit(r))
        .map(|r| r.id.as_str())
        .collect();
    // Only a role nobody holds: a held one would lock its members out of every channel with no
    // quarantine row, case or release. Not every member read: none is taken over.
    // The picked role and one a setup made are Brim's own, so the members are not read for those.
    let saved = picked.is_some() || named.iter().any(|id| ours(id));
    let held = match named.is_empty() || saved {
        true => Some(vec![]),
        false => crate::ops::held_roles(st, guild).await?,
    };
    let free = named
        .into_iter()
        .filter(|id| !saved || ours(id))
        .filter(|id| held.as_ref().is_some_and(|h| !h.iter().any(|x| x == id)));
    let reuse = oldest_unused(free, config).map(String::from);
    for id in picked.into_iter().chain(reuse) {
        let r = st
            .discord
            .call(
                Method::PATCH,
                &format!("/guilds/{guild}/roles/{id}"),
                Some(json!({"permissions": "0"})),
            )
            .await;
        // A saved role someone deleted in Discord is made again below instead of failing the setup.
        match r {
            Ok(_) => return Ok(id),
            Err(e) if !crate::discord::not_found(&e) => return Err(e.into()),
            Err(_) => {}
        }
    }
    create(
        st,
        guild,
        None,
        "roles",
        make::role("Quarantine", 0, json!({})),
    )
    .await
}

/// Whether the role or channel (`path`: "roles" or "channels") still exists in Discord.
pub(crate) async fn lives(
    st: &AppState,
    guild: i64,
    path: &str,
    id: &str,
) -> Result<bool, ApiError> {
    let at = match path {
        "roles" => format!("/guilds/{guild}/roles/{id}"),
        _ => format!("/channels/{id}"),
    };
    match st.discord.call(Method::GET, &at, None).await {
        Ok(_) => Ok(true),
        Err(e) if !crate::discord::not_found(&e) => Err(e.into()),
        Err(_) => Ok(false),
    }
}

/// Whether Auto Setup makes the golden channel: it ends up on (`picked`, else as saved), and none
/// is set or the set one was deleted in Discord.
pub(crate) async fn catch_missing(
    st: &AppState,
    guild: i64,
    config: &Value,
    picked: Option<bool>,
) -> Result<bool, ApiError> {
    if !picked.unwrap_or(config["catch"]["enabled"] != false) {
        return Ok(false);
    }
    Ok(match own(&config["catch"]["channel"]) {
        Some(id) => !lives(st, guild, "channels", &id).await?,
        None => true,
    })
}

/// Returns `existing`, or creates the role or channel on Discord and returns its id.
pub(crate) async fn create(
    st: &AppState,
    guild: i64,
    existing: Option<String>,
    path: &str,
    body: Value,
) -> Result<String, ApiError> {
    // Reuse it only while it still exists; one deleted in Discord is made again.
    if let Some(id) = existing {
        if lives(st, guild, path, &id).await? {
            return Ok(id);
        }
    }
    let r = st
        .discord
        .call(Method::POST, &format!("/guilds/{guild}/{path}"), Some(body))
        .await?;
    Ok(r["id"]
        .as_str()
        .ok_or_else(|| anyhow::anyhow!("discord returned no id"))?
        .to_string())
}

/// Log types, each with its own channel: (config path, channel name).
const LOG_CHANNELS: [(&[&str], &str); 12] = [
    (&["logging", "fallback"], "brim-logs"),
    (&["logging", "routes", "mod_command"], "mod-logs"),
    (&["logging", "config_changes"], "config-logs"),
    (&["logging", "routes", "report"], "reports"),
    (&["appeals", "channel"], "appeals"),
    (&["logging", "routes", "auto_mod"], "automod-logs"),
    (&["logging", "routes", "anti_nuke"], "antinuke-logs"),
    (&["logging", "routes", "verification"], "verification-logs"),
    (&["logging", "routes", "join_gate"], "joingate-logs"),
    (&["logging", "routes", "join_raid"], "joinraid-logs"),
    (&["logging", "routes", "panic"], "panic-logs"),
    (&["logging", "routes", "server"], "server-logs"),
];

/// One click: the essential log channels plus the named ones (a channel per log type, "discord-logs"
/// for every Discord event without one), in private "Logs" and "Staff" categories. Set channels are kept.
pub(crate) async fn log_setup(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Setup>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, true).await?;
    crate::sections::not_protecting(&st, guild).await?;
    let held = log_lock(&st, guild, b.expected_version).await?;
    let mut touched = Default::default();
    let made = async {
        let (_, mut config) = store::current(&st.db, guild).await?;
        let before = config.clone();
        let (created, t) =
            crate::discord::recording(setup_logs(&st, guild, &mut config, b.logs)).await;
        touched = t;
        let created = created?;
        // A deleted channel of a quiet event only leaves the settings: that is saved too.
        if created.is_empty() && config == before {
            return Err(ApiError::BadRequest(
                "every log type already has a channel".into(),
            ));
        }
        let mut tx = st.db.begin().await?;
        let version = store::commit(&mut tx, guild, b.expected_version, &config, s.user_id).await?;
        tx.commit().await?;
        Ok((version, created, config))
    }
    .await;
    held.done().await;
    crate::layout::record_own(&st, guild, s.user_id, "log channel setup", &touched).await;
    let (version, created, config) = made?;
    api::log_by(
        &st,
        &s,
        guild,
        &config,
        Some(version),
        match created.is_empty() {
            true => GONE_TAKEN_OUT,
            false => "created the log channels",
        },
    )
    .await;
    Ok(Json(json!({"version": version, "created": created})))
}

/// The channels the quarantine role is let into, from the saved config (`QuarantineSpots`).
pub(crate) fn quarantine_spots(config: &Value) -> brim_core::sections::QuarantineSpots {
    let id = |v: &Value| own(v).and_then(|x| x.parse().ok());
    brim_core::sections::QuarantineSpots {
        verification: id(&config["verification"]["channel"]),
        open: id(&config["antinuke"]["quarantine_channel"]),
    }
}

/// Puts the quarantine role's overwrite from [`quarantine_spots`] on `channel`.
pub(crate) async fn quarantine_put(
    st: &AppState,
    role: &str,
    channel: &str,
    config: &Value,
) -> anyhow::Result<()> {
    let id = channel.parse().unwrap_or_default();
    let (allow, deny) = quarantine_spots(config).shape(id, false);
    let body = json!({"type": 0, "allow": allow.to_string(), "deny": deny.to_string()});
    let path = format!("/channels/{channel}/permissions/{role}");
    st.discord.call(Method::PUT, &path, Some(body)).await?;
    Ok(())
}

/// Sets the quarantine overwrite on every channel by [`quarantine_spots`] (the verification
/// channel gets the shape the join quarantine can read, the quarantine channel its plain text
/// shape) and returns how many it could not set (the bot lacks Manage Roles there); `None` when the
/// channels could not be listed. Runs after the commit, so a failure here loses no setup.
pub(crate) async fn quarantine_channels(
    st: &AppState,
    guild: i64,
    role: &str,
    config: &Value,
) -> Option<usize> {
    let channels = st
        .discord
        .call(Method::GET, &format!("/guilds/{guild}/channels"), None)
        .await
        .ok()?;
    let mut failed = 0;
    for id in channels.as_array()?.iter().filter_map(|c| c["id"].as_str()) {
        if quarantine_put(st, role, id, config).await.is_err() {
            failed += 1;
        }
    }
    Some(failed)
}

/// Essential logs, always created: the main log channel and the mod log.
const ESSENTIAL: [&str; 2] = ["brim-logs", "mod-logs"];

/// Made only by the Fix for a picked one that somebody deleted: who changed which setting shows on
/// the History page, so a server needs no channel for it.
const ONLY_AGAIN: &str = "config-logs";

/// The [`ESSENTIAL`] log channels plus the named ones.
fn essentials_and(only: Option<Vec<String>>) -> impl Fn(&str) -> bool {
    move |name| ESSENTIAL.contains(&name) || only.iter().flatten().any(|n| n == name)
}

/// The one log channel set at `path` (`logging.fallback` or a route), made as Auto Setup makes it.
pub(crate) async fn log_channel(
    st: &AppState,
    guild: i64,
    config: &mut Value,
    path: &[&str],
) -> Result<Vec<&'static str>, ApiError> {
    let name = LOG_CHANNELS
        .iter()
        .find(|(p, _)| *p == path)
        .map(|(_, n)| *n)
        .ok_or_else(|| ApiError::BadRequest("unknown log channel".into()))?;
    // An emptied field counts as unset, as the security score reads it.
    if let Some(v) = config.pointer_mut(&format!("/{}", path.join("/"))) {
        if v == "" {
            *v = Value::Null;
        }
    }
    log_channels(st, guild, config, |n| n == name).await
}

/// The Fix of "A setting points at something deleted" for log channels, the appeals channel and
/// Tickets: makes each deleted one again as Auto Setup does (W6). A Discord event log whose
/// channel was deleted goes to "discord-logs". Holds the Tickets setup lock while it runs.
/// Returns what it made.
pub(crate) async fn remake_gone(
    st: &AppState,
    guild: i64,
    cur: i32,
    config: &mut Value,
    alive: &(dyn Fn(&Value) -> bool + Sync),
) -> Result<Vec<String>, ApiError> {
    let gone = |v: &Value| gone(v, alive);
    // Appeals on with no channel set: the same Fix makes one (W5).
    let a = &mut config["appeals"];
    let appeals = a["enabled"] == true && (a["channel"].is_null() || a["channel"] == "");
    if appeals {
        // `log_channels` makes only what is null.
        a["channel"] = Value::Null;
    }
    let t = &config["tickets"];
    let tickets = t["enabled"] == true && (gone(&t["category"]) || gone(&t["log_channel"]));
    let held = hold(st, guild, Some(cur), false, tickets).await?;
    let made = async {
        let mut made: Vec<String> =
            log_channels_again(st, guild, config, alive, |n| appeals && n == "appeals")
                .await?
                .into_iter()
                .map(|n| format!("#{n}"))
                .collect();
        if tickets {
            ticket_channels(st, guild, config).await?;
            made.push("the Tickets category and log".into());
        }
        Ok::<_, ApiError>(made)
    }
    .await;
    held.done().await;
    made
}

/// The History line of a save that only dropped the id of a deleted log channel.
pub(crate) const GONE_TAKEN_OUT: &str = "took the deleted log channel out of the settings";

/// The ids saved in `section` that [`remake_gone`] makes again when they are deleted.
pub(crate) fn remade(config: &Value, section: &str) -> Vec<u64> {
    let logs = LOG_CHANNELS.iter().map(|(p, _)| p.to_vec());
    let parts = [["tickets", "category"], ["tickets", "log_channel"]];
    let events = config["logging"]["events"].as_object();
    logs.chain(parts.iter().map(|p| p.to_vec()))
        .filter(|p| p[0] == section)
        .map(|p| at(config, &p))
        .chain(
            events
                .filter(|_| section == "logging")
                .into_iter()
                .flat_map(|e| e.values()),
        )
        .filter_map(|v| v.as_str()?.parse().ok())
        .collect()
}

/// A saved id of something deleted in Discord.
fn gone(v: &Value, alive: &(dyn Fn(&Value) -> bool + Sync)) -> bool {
    !v.is_null() && v != "" && !alive(v)
}

/// [`log_channels`] for the `wanted` ones, and for every log channel that was deleted in Discord.
/// Events the owner left without a channel stay so, unless "discord-logs" is wanted.
async fn log_channels_again(
    st: &AppState,
    guild: i64,
    config: &mut Value,
    alive: &(dyn Fn(&Value) -> bool + Sync),
    wanted: impl Fn(&str) -> bool,
) -> Result<Vec<&'static str>, ApiError> {
    let mut names: Vec<&str> = vec![];
    for (p, name) in LOG_CHANNELS {
        if gone(at(config, p), alive) {
            if let Some(v) = config.pointer_mut(&format!("/{}", p.join("/"))) {
                *v = Value::Null;
            }
            names.push(name);
        }
    }
    // The page saves an event without a channel as a missing key: hold those, and the null ones,
    // so that only the deleted ones get the new channel.
    let mut quiet: Vec<(String, Option<Value>)> = vec![];
    // Not by index: that would add the missing keys, and a save compares the settings.
    let events = config.pointer_mut("/logging/events");
    if let Some(ev) = events.and_then(Value::as_object_mut) {
        if !wanted("discord-logs") {
            for e in LogEvent::ALL {
                let Ok(Value::String(k)) = serde_json::to_value(e) else {
                    continue;
                };
                if ev.get(&k).is_none_or(Value::is_null) {
                    let was = ev.insert(k.clone(), Value::Bool(false));
                    quiet.push((k, was));
                }
            }
        }
        for v in ev.values_mut() {
            if v.as_bool() != Some(false) && gone(v, alive) {
                *v = Value::Null;
                names.push("discord-logs");
            }
        }
    }
    let made = log_channels(st, guild, config, |n| wanted(n) || names.contains(&n)).await;
    let events = config.pointer_mut("/logging/events");
    if let Some(ev) = events.and_then(Value::as_object_mut) {
        for (k, was) in quiet {
            match was {
                Some(v) => ev.insert(k, v),
                None => ev.remove(&k),
            };
        }
    }
    made
}

/// The ids of the server's channels, read now. Empty is a server Brim could not read: then
/// nothing counts as deleted ([`lives_in`]).
async fn channel_ids(st: &AppState, guild: i64) -> Result<Vec<Value>, ApiError> {
    let list = st
        .discord
        .call(Method::GET, &format!("/guilds/{guild}/channels"), None)
        .await?;
    let ids = list.as_array().into_iter().flatten();
    Ok(ids.map(|c| c["id"].clone()).collect())
}

fn lives_in(ids: &[Value], v: &Value) -> bool {
    ids.is_empty() || ids.contains(v)
}

/// Whether a set log channel or event log channel was deleted in Discord.
fn log_gone(config: &Value, ids: &[Value]) -> bool {
    let alive = |v: &Value| lives_in(ids, v);
    let events = config["logging"]["events"].as_object();
    LOG_CHANNELS
        .iter()
        .map(|(p, _)| at(config, p))
        .chain(events.into_iter().flat_map(|e| e.values()))
        .any(|v| gone(v, &alive))
}

/// Auto Setup and `log_setup`: the essential log channels, the `picked` ones, and the set ones
/// that were deleted in Discord. Returns what it made.
pub(crate) async fn setup_logs(
    st: &AppState,
    guild: i64,
    config: &mut Value,
    picked: Option<Vec<String>>,
) -> Result<Vec<&'static str>, ApiError> {
    let ids = channel_ids(st, guild).await?;
    let alive = |v: &Value| lives_in(&ids, v);
    log_channels_again(st, guild, config, &alive, essentials_and(picked)).await
}

/// Staff-facing channels, kept in their own "Staff" category instead of "Logs".
const STAFF_CHANNELS: [&str; 2] = ["reports", "appeals"];

/// The category of the log channel `name`.
fn log_home(name: &str) -> &'static str {
    match STAFF_CHANNELS.contains(&name) {
        true => "Staff",
        false => "Logs",
    }
}

/// The overwrite PUTs, as (channel, target, body), that make the reused category `id` and its
/// synced channels private; none when it already is. The children get the same overwrites so they stay synced.
fn privatize(
    guild: i64,
    channels: &Value,
    id: &str,
    bot: &str,
    main: &[u64],
) -> Vec<(u64, u64, Value)> {
    let img = crate::recovery::live_image(guild, &json!([]), channels);
    let Some(cat) = img.channels.iter().find(|c| c.id.to_string() == id) else {
        return vec![];
    };
    let ows = log_overwrites(cat, guild as u64, bot.parse().unwrap_or_default(), main);
    std::iter::once(cat)
        .chain(synced_children(&img.channels, cat))
        .flat_map(|c| {
            ows.iter()
                .map(|o| (c.id, o.target, crate::ops::overwrite_body(o)))
        })
        .collect()
}

/// Log channel overwrites (`ows`, as Discord JSON) with the lock: @everyone denied
/// [`LOG_LOCK`] and every other allow of it dropped, the bot let in with it.
fn locked(ows: &[Value], guild: i64, bot: &str) -> Vec<Value> {
    let bits = |o: &Value, k: &str| {
        o[k].as_str()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0)
    };
    ows.iter()
        .map(|o| {
            let (mut allow, mut deny) = (bits(o, "allow"), bits(o, "deny"));
            if o["id"] == bot {
                allow |= LOG_LOCK;
            } else {
                allow &= !LOG_LOCK;
            }
            if o["id"].as_str() == Some(guild.to_string().as_str()) {
                deny |= LOG_LOCK;
            }
            json!({"id": o["id"], "type": o["type"], "allow": allow.to_string(), "deny": deny.to_string()})
        })
        .collect()
}

fn private_category(guild: i64, bot: &str) -> Vec<Value> {
    brim_antinuke::security::private_category(guild as u64, bot.parse().unwrap_or(0))
        .iter()
        .map(crate::ops::with_id)
        .collect()
}

/// The private category `name`: the existing one, so a later run adds to it, or a new one.
/// Hidden from @everyone (its role id is the guild id) and the main roles; the bot (its user id
/// is the app id) keeps View Channel, Send Messages and Embed Links. Staff see it through their
/// roles. A reused category that anyone can see is made private first.
pub(crate) async fn category(
    st: &AppState,
    guild: i64,
    channels: &Value,
    name: &str,
    main: &[u64],
) -> Result<String, ApiError> {
    let existing = channels
        .as_array()
        .into_iter()
        .flatten()
        .find_map(|c| (c["type"] == 4 && c["name"] == name).then(|| own(&c["id"]))?);
    if let Some(id) = &existing {
        for (ch, target, body) in privatize(guild, channels, id, &st.discord.client_id, main) {
            channel_access::not_locked(st, ch).await?;
            st.discord
                .call(
                    Method::PUT,
                    &format!("/channels/{ch}/permissions/{target}"),
                    Some(body),
                )
                .await?;
        }
    }
    create(
        st,
        guild,
        existing,
        "channels",
        make::channel(
            name,
            4,
            Access::Own(private_category(guild, &st.discord.client_id)),
            json!({}),
        ),
    )
    .await
}

/// Creates the missing log channels under "Logs" (reports and appeals under "Staff"), and
/// sets them in `config`. `wanted` picks the channel names to make ("discord-logs" for the
/// Discord events); Auto Setup makes just the [`ESSENTIAL`] ones. An unused text channel with the
/// same name is taken over instead of made. Returns the names of the channels it set; nothing
/// when all have one.
/// The log channels `wanted` that have no channel set, and the Discord events with none.
fn log_gaps(
    config: &Value,
    wanted: impl Fn(&str) -> bool,
) -> (Vec<(&'static [&'static str], &'static str)>, Vec<String>) {
    let missing: Vec<_> = LOG_CHANNELS
        .into_iter()
        .filter(|(p, name)| at(config, p).is_null() && wanted(name))
        .collect();
    let unset: Vec<String> = if wanted("discord-logs") {
        LogEvent::ALL
            .iter()
            // Event sign-ups stay off until a person picks a channel for them.
            .filter(|e| !e.quiet())
            .filter_map(|e| serde_json::to_value(e).ok()?.as_str().map(String::from))
            .filter(|e| config["logging"]["events"][e].is_null())
            .collect()
    } else {
        vec![]
    };
    (missing, unset)
}

/// Whether "Create a channel per log type" would make anything, so the page can hide the button.
async fn log_setup_todo(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    let (_, config) = store::current(&st.db, guild).await?;
    let (missing, unset) = log_gaps(&config, |n| n != ONLY_AGAIN);
    let todo = !missing.is_empty()
        || !unset.is_empty()
        // A failed read counts as no deleted channel.
        || log_gone(&config, &channel_ids(&st, guild).await.unwrap_or_default());
    Ok(Json(json!({"todo": todo})))
}

pub(crate) async fn log_channels(
    st: &AppState,
    guild: i64,
    config: &mut Value,
    wanted: impl Fn(&str) -> bool,
) -> Result<Vec<&'static str>, ApiError> {
    let (missing, unset) = log_gaps(config, wanted);
    if unset.is_empty() && missing.is_empty() {
        return Ok(vec![]);
    }
    let channels = st
        .discord
        .call(Method::GET, &format!("/guilds/{guild}/channels"), None)
        .await?;
    // `None` is the shared discord-logs channel for every unset Discord event.
    let todo: Vec<(Option<&[&str]>, &str)> = missing
        .into_iter()
        .map(|(path, name)| (Some(path), name))
        .chain((!unset.is_empty()).then_some((None, "discord-logs")))
        .collect();
    let main: Vec<u64> = config["lockdown"]["main_roles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str()?.parse().ok())
        .collect();
    let mut parents = vec![];
    for cat in ["Logs", "Staff"] {
        if todo.iter().any(|(_, name)| log_home(name) == cat) {
            parents.push((cat, category(st, guild, &channels, cat, &main).await?));
        }
    }
    let mut created = vec![];
    for (path, name) in todo {
        let parent = parents
            .iter()
            .find(|(c, _)| *c == log_home(name))
            .map(|(_, id)| id);
        let id = match unused_channel(&channels, config, name) {
            // Taken over: moved into the category with exactly the overwrites a new channel there
            // gets (the category's, read now), so no old allow keeps someone reading the logs.
            // Its messages stay.
            Some(id) => {
                let ows = match parent {
                    Some(p) => {
                        let cat = st
                            .discord
                            .call(Method::GET, &format!("/channels/{p}"), None)
                            .await?;
                        cat["permission_overwrites"].clone()
                    }
                    None => json!([]),
                };
                let body = json!({"parent_id": parent, "permission_overwrites": ows});
                st.discord
                    .call(Method::PATCH, &format!("/channels/{id}"), Some(body))
                    .await?;
                id
            }
            None => {
                let body = make::channel(name, 0, Access::Category, json!({"parent_id": parent}));
                create(st, guild, None, "channels", body).await?
            }
        };
        match path.and_then(|p| p.split_last()) {
            Some((last, parents)) => {
                parents.iter().fold(&mut *config, |v, k| &mut v[*k])[*last] = json!(id)
            }
            None => {
                for e in &unset {
                    config["logging"]["events"][e] = json!(id);
                }
            }
        }
        created.push(name);
    }
    Ok(created)
}

#[cfg(test)]
mod tests {
    #[test]
    fn log_gaps_empty_only_when_every_channel_is_set() {
        use serde_json::json;
        let mut c = json!({});
        assert!(!super::log_gaps(&c, |n| n != "discord-logs").0.is_empty());
        for (p, _) in super::LOG_CHANNELS {
            let mut v = &mut c;
            for k in p {
                v = &mut v[*k];
            }
            *v = json!("1");
        }
        let (missing, unset) = super::log_gaps(&c, |n| n != "discord-logs");
        assert!(missing.is_empty() && unset.is_empty());
        assert!(!super::log_gaps(&c, |_| true).1.is_empty());
    }

    #[test]
    fn log_channels_are_made_locked() {
        let ows = super::locked(
            &[
                json!({"id": "1", "type": 0, "deny": "1024"}),
                json!({"id": "7", "type": 1, "allow": "19456"}),
                json!({"id": "5", "type": 0, "allow": "8192"}),
            ],
            1,
            "7",
        );
        let lock = brim_antinuke::security::LOG_LOCK;
        assert_eq!(ows[0]["deny"], json!((1024 | lock).to_string()));
        assert_eq!(ows[1]["allow"], json!((19456 | lock).to_string()));
        assert_eq!(ows[2]["allow"], json!("0"));
    }

    use super::*;

    #[test]
    fn coverage_rows() {
        let config = json!({"antinuke": {"enabled": true, "limits": {"Ban": {"per_minute": 2}, "Unban": {}}}});
        let permits = json!({"custom": [
            {"name": "Mods", "whitelist": ["wl_kick_ban"]},
            {"name": "Bots", "whitelist": ["antinuke"]},
            {"name": "Chat", "whitelist": ["automod"]},
        ]});
        let c = coverage(&config, &permits);
        let rows = c["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 29);
        let row = |a: &str| rows.iter().find(|r| r["action"] == a).unwrap();
        // Kick reads the Ban card and its per-action flag.
        assert_eq!(row("Kick")["state"], "on");
        assert_eq!(row("Kick")["per_minute"], 2);
        assert_eq!(row("Kick")["per_hour"], 15);
        assert_eq!(row("Kick")["undo"], "no");
        assert_eq!(row("Timeout")["undo"], "yes");
        assert_eq!(row("Prune")["undo"], "no");
        assert_eq!(row("ChannelDelete")["undo"], "backup");
        assert_eq!(row("Ban")["undo"], "yes");
        assert_eq!(row("Ban")["permits"], json!(["Mods", "Bots"]));
        // Opt-in: a card saved is watched, one never saved is not set up.
        assert_eq!(row("Unban")["state"], "on");
        assert_eq!(row("Timeout")["state"], "opt_in");
        assert_eq!(row("Timeout")["per_minute"], Value::Null);
        // The blanket flag covers every row, a per-action flag only its own.
        assert!(rows
            .iter()
            .all(|r| r["permits"].as_array().unwrap().contains(&json!("Bots"))));
        assert_eq!(row("RoleDelete")["permits"], json!(["Bots"]));
        assert_eq!(row("Prune")["state"], "off");
        assert_eq!(row("BotAdd")["state"], "off");
        assert_eq!(row("ChannelDelete")["heat"], 25);
        assert_eq!(c["enabled"], true);
        // Unreadable section: the bot's defaults (off).
        assert_eq!(
            coverage(&json!({"antinuke": {"enabled": "yes"}}), &json!({}))["enabled"],
            false
        );
    }

    /// An [`AppState`] whose Discord API is `app`, with no database.
    async fn mock_state(app: axum::Router) -> AppState {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        AppState {
            db: sqlx::postgres::PgPoolOptions::new()
                .acquire_timeout(std::time::Duration::from_millis(200))
                .connect_lazy("postgres://x@127.0.0.1:1/x")
                .unwrap(),
            discord: crate::discord::Discord {
                http: reqwest::Client::builder().no_proxy().build().unwrap(),
                client_id: String::new(),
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
        }
    }

    /// While one request makes log channels, a second one is refused before any Discord call.
    #[tokio::test]
    async fn a_second_log_setup_waits_for_the_first() {
        let base = 9_100_000_900_000;
        let Some((st, mut s, g)) = crate::api::g3_handler_tests::setup(base).await else {
            return;
        };
        (s.stepped_up, s.step_up_guild) = (true, Some(g));
        let version = store::current(&st.db, g).await.unwrap().0;
        let first = log_lock(&st, g, version).await.unwrap();
        let b = serde_json::from_value(json!({"expected_version": version})).unwrap();
        let second = log_setup(State(st.clone()), s, Path(g), Json(b)).await;
        first.done().await;
        assert!(matches!(second, Err(ApiError::Busy(_))), "{second:?}");
    }

    #[tokio::test]
    async fn show_bot_gives_the_bot_a_coloured_hoisted_role_under_quarantine() {
        use axum::routing::{get, patch, put};
        // `held`: the bot's roles. Returns every changing call as "METHOD path" -> body.
        async fn run(held: Value) -> Vec<(String, Value)> {
            let seen: crate::Shared<String, Value> = Default::default();
            let (a, b, c, d) = (seen.clone(), seen.clone(), seen.clone(), seen.clone());
            let e = seen.clone();
            let roles = json!([
                {"id": "1", "name": "@everyone", "position": 0, "permissions": "0"},
                {"id": "9", "name": "Brim", "position": 6, "managed": true, "permissions": "8"},
                {"id": "8", "name": "Quarantine", "position": 5, "permissions": "0"},
                {"id": "60", "name": "Brim", "position": 1, "permissions": "0"},
                {"id": "61", "name": "Brim", "position": 2, "permissions": "8"},
                {"id": "62", "name": "Brim", "position": 3, "permissions": "0"}
            ]);
            let app = axum::Router::new()
                .route(
                    "/guilds/1/roles",
                    get(move || async move {
                        let mut roles = roles;
                        if e.lock().unwrap().contains_key("POST") {
                            let new = json!({"id": "70", "position": 1, "permissions": "0"});
                            roles.as_array_mut().unwrap().push(new);
                        }
                        Json(roles)
                    })
                    .patch(move |Json(v): Json<Value>| async move {
                        a.lock().unwrap().insert("PATCH roles".into(), v);
                        Json(json!([]))
                    })
                    .post(move |Json(v): Json<Value>| async move {
                        d.lock().unwrap().insert("POST".into(), v);
                        Json(json!({"id": "70"}))
                    }),
                )
                .route(
                    "/guilds/1/members",
                    get(|| async {
                        Json(json!([
                            {"user": {"id": "77"}, "roles": ["60", "62"]},
                            {"user": {"id": "5"}, "roles": ["62"]}
                        ]))
                    }),
                )
                .route(
                    "/guilds/1/members/77",
                    get(move || async move { Json(json!({"roles": held})) }),
                )
                .route("/users/@me", get(|| async { Json(json!({"id": "77"})) }))
                .route(
                    "/guilds/1/roles/{id}",
                    patch(
                        move |Path(id): Path<String>, Json(v): Json<Value>| async move {
                            b.lock().unwrap().insert(format!("PATCH {id}"), v);
                            Json(json!({}))
                        },
                    ),
                )
                .route(
                    "/guilds/1/members/77/roles/{id}",
                    put(move |Path(id): Path<String>| async move {
                        c.lock().unwrap().insert(format!("PUT {id}"), json!(null));
                        axum::http::StatusCode::NO_CONTENT
                    }),
                );
            let mut st = mock_state(app).await;
            st.discord.client_id = "77".into();
            // Which roles a setup made comes from the database.
            st.db = brim_core::db::connect(&brim_core::db::test_url().unwrap())
                .await
                .unwrap();
            let config = json!({"antinuke": {"quarantine_role": "8"}});
            show_bot(&st, 1, &config).await.unwrap();
            let mut v: Vec<(String, Value)> = seen.lock().unwrap().clone().into_iter().collect();
            v.sort_by(|x, y| x.0.cmp(&y.0));
            v
        }
        let places = |l: &[(&str, i64)]| -> Value {
            l.iter()
                .map(|(id, at)| json!({"id": id, "position": at}))
                .collect()
        };
        // The whole order goes in one list.
        // No display role yet: one is made with no permissions, given to the bot and moved right
        // under the quarantine role. 61 has permissions, so it is never taken over.
        let calls = run(json!(["9", "61"])).await;
        assert_eq!(
            calls,
            [
                (
                    "PATCH roles".to_string(),
                    places(&[("60", 1), ("61", 2), ("62", 3), ("70", 4), ("8", 5)])
                ),
                (
                    "POST".to_string(),
                    json!({"name": "Brim", "color": 0x9B7BFF, "hoist": true, "permissions": "0"})
                ),
                ("PUT 70".to_string(), json!(null)),
            ]
        );
        // The one only it holds is reused and only coloured, shown separately and moved; 62 is
        // held by a member too, so it is left alone.
        let calls = run(json!(["9", "62", "60"])).await;
        assert_eq!(
            calls,
            [
                (
                    "PATCH 60".to_string(),
                    json!({"color": 0x9B7BFF, "hoist": true})
                ),
                (
                    "PATCH roles".to_string(),
                    places(&[("61", 1), ("62", 2), ("60", 3), ("8", 4)])
                ),
            ]
        );
    }

    #[tokio::test]
    async fn order_roles_puts_quarantine_display_staff_others_then_member() {
        let seen: crate::Shared<String, Value> = Default::default();
        let (s2, s3) = (seen.clone(), seen.clone());
        // Today, top down: bot 9, other 40, member 50, staff 60 and 61, display 70, quarantine 80.
        let roles = json!([
            {"id": "1", "position": 0, "permissions": "0"},
            {"id": "9", "position": 8, "permissions": "0", "managed": true},
            {"id": "40", "position": 7, "permissions": "0"},
            {"id": "50", "position": 6, "permissions": "0"},
            {"id": "60", "position": 5, "permissions": "0"},
            {"id": "61", "position": 4, "permissions": "0"},
            {"id": "70", "position": 3, "permissions": "0"},
            {"id": "80", "position": 2, "permissions": "0"},
            {"id": "99", "position": 9, "permissions": "0"}
        ]);
        let app = axum::Router::new()
            .route(
                "/guilds/1/roles",
                axum::routing::get(move || async move { Json(roles) }).patch(
                    move |Json(b): Json<Value>| async move {
                        let mut s = s2.lock().unwrap();
                        let n = s.len();
                        s.insert(n.to_string(), b);
                        Json(json!([]))
                    },
                ),
            )
            .route(
                "/users/@me",
                axum::routing::get(|| async { Json(json!({"id": "77"})) }),
            )
            .route(
                "/guilds/1/members/77",
                axum::routing::get(|| async { Json(json!({"roles": ["9"]})) }),
            );
        let st = mock_state(app).await;
        // 61 is Owner, 60 Moderators (STAFF_ROLES is highest first).
        let made = Staff {
            made: StaffRoles(vec![Some("61".into()), None, None, Some("60".into())]),
            ..Default::default()
        };
        let config =
            json!({"lockdown": {"main_roles": ["50"]}, "antinuke": {"quarantine_role": "80"}});
        // Brim made all of these but 40, which keeps its place among the others.
        let mine = ["50", "60", "61", "80"].map(String::from).into();
        assert_eq!(
            order_roles(&st, 1, &made, &config, Some("70"), &mine).await,
            None
        );
        let first = seen.lock().unwrap().clone();
        // 99 above the bot is left alone.
        assert_eq!(
            first["0"],
            json!([
                {"id": "50", "position": 1},
                {"id": "40", "position": 2},
                {"id": "60", "position": 3},
                {"id": "61", "position": 4},
                {"id": "70", "position": 5},
                {"id": "80", "position": 6}
            ])
        );
        assert_eq!(first.len(), 1);
        // The server's own Member role (50) stays where it is: only Brim's roles move up.
        let mine = ["60", "61", "80"].map(String::from).into();
        assert_eq!(
            order_roles(&st, 1, &made, &config, Some("70"), &mine).await,
            None
        );
        let seen = s3.lock().unwrap();
        assert_eq!(
            seen["1"],
            json!([
                {"id": "50", "position": 1},
                {"id": "40", "position": 2},
                {"id": "60", "position": 3},
                {"id": "61", "position": 4},
                {"id": "70", "position": 5},
                {"id": "80", "position": 6}
            ])
        );
    }

    /// A new quarantine channel gets its shape and the slowmode, the one before it the full deny;
    /// the verification channel and a channel of another server are refused.
    #[tokio::test]
    async fn a_new_quarantine_channel_gets_its_shape_and_the_old_one_the_deny() {
        let seen: crate::Shared<String, Value> = Default::default();
        let (s2, s3) = (seen.clone(), seen.clone());
        let app = axum::Router::new()
            .route(
                "/channels/{id}",
                axum::routing::get(|Path(id): Path<String>| async move {
                    let guild = if id == "99" { "2" } else { "1" };
                    Json(json!({"id": id, "type": 0, "guild_id": guild, "rate_limit_per_user": 10}))
                })
                .patch(
                    move |Path(id): Path<String>, Json(b): Json<Value>| async move {
                        s2.lock().unwrap().insert(format!("patch {id}"), b);
                        Json(json!({}))
                    },
                ),
            )
            .route(
                "/channels/{id}/permissions/{role}",
                axum::routing::put(
                    move |Path((id, _)): Path<(String, String)>, Json(b): Json<Value>| async move {
                        s3.lock().unwrap().insert(format!("put {id}"), b);
                        axum::http::StatusCode::NO_CONTENT
                    },
                ),
            );
        let st = mock_state(app).await;
        let cfg = |c: &str| {
            json!({"antinuke": {"quarantine_role": "5", "quarantine_channel": c},
                   "verification": {"channel": "70"}})
        };
        quarantine_moved(&st, 1, &cfg("11"), &cfg("12"))
            .await
            .unwrap();
        let seen = seen.lock().unwrap().clone();
        let (allow, deny) = quarantine_spots(&cfg("12")).shape(12, false);
        assert_eq!(seen["put 12"]["allow"], json!(allow.to_string()));
        assert_eq!(seen["put 12"]["deny"], json!(deny.to_string()));
        let full = brim_core::sections::QUARANTINE_DENY.to_string();
        assert_eq!(
            seen["put 11"],
            json!({"type": 0, "allow": "0", "deny": full})
        );
        assert_eq!(seen["patch 12"], json!({"rate_limit_per_user": 120}));
        for bad in ["70", "99"] {
            let r = quarantine_moved(&st, 1, &cfg("11"), &cfg(bad)).await;
            assert!(matches!(r, Err(ApiError::BadRequest(_))), "{bad}");
        }
    }

    #[tokio::test]
    async fn auto_setup_makes_the_golden_channel_only_when_it_is_missing() {
        // Channel 5 lives, every other one was deleted.
        let app = axum::Router::new().fallback(|uri: axum::http::Uri| async move {
            match uri.path() {
                "/channels/5" => (axum::http::StatusCode::OK, "{}"),
                _ => (axum::http::StatusCode::NOT_FOUND, "{}"),
            }
        });
        let st = mock_state(app).await;
        let missing = |c: Value, picked| {
            let st = st.clone();
            async move { catch_missing(&st, 1, &c, picked).await.unwrap() }
        };
        assert!(missing(json!({}), None).await);
        assert!(missing(json!({}), Some(true)).await);
        assert!(!missing(json!({}), Some(false)).await);
        let off = json!({"catch": {"enabled": false}});
        assert!(!missing(off.clone(), None).await, "turned off stays off");
        assert!(missing(off, Some(true)).await, "turned on in setup");
        let on = |id: &str| json!({"catch": {"enabled": true, "channel": id}});
        assert!(!missing(on("5"), Some(true)).await);
        assert!(missing(on("6"), Some(true)).await, "deleted in Discord");
    }

    #[tokio::test]
    async fn the_log_channel_button_shows_for_a_deleted_channel() {
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_956_000_000).await else {
            return;
        };
        let app = axum::Router::new().route(
            "/guilds/{id}/channels",
            axum::routing::get(|| async { Json(json!([{"id": "5"}])) }),
        );
        st.discord.api = mock_state(app).await.discord.api;
        // Every log type and every event has channel 5, which lives.
        let mut c = json!({});
        for (p, _) in LOG_CHANNELS {
            *p.iter().fold(&mut c, |v, k| &mut v[*k]) = json!("5");
        }
        // Not picked, and the button does not make it: that is no missing channel.
        c["logging"]["config_changes"] = Value::Null;
        for e in log_gaps(&c, |_| true).1 {
            c["logging"]["events"][e] = json!("5");
        }
        for (reports, want) in [("5", false), ("6", true)] {
            c["logging"]["routes"]["report"] = json!(reports);
            let mut tx = st.db.begin().await.unwrap();
            let v = store::current(&st.db, g).await.unwrap().0;
            store::commit(&mut tx, g, v, &c, 7).await.unwrap();
            tx.commit().await.unwrap();
            let r = log_setup_todo(State(st.clone()), s.clone(), Path(g))
                .await
                .unwrap();
            assert_eq!(r.0["todo"], json!(want), "reports in {reports}");
        }
        assert!(!log_gone(&c, &[]), "no answer from Discord");
    }

    #[tokio::test]
    async fn setup_makes_deleted_log_channels_again() {
        // Channel 5 lives; a made channel gets its own name as id, so the config shows what went where.
        let app = axum::Router::new().route(
            "/guilds/1/channels",
            axum::routing::get(|| async { Json(json!([{"id": "5", "name": "x", "type": 0}])) })
                .post(|Json(b): Json<Value>| async move { Json(json!({"id": b["name"]})) }),
        );
        let st = mock_state(app).await;
        let mut c = json!({"logging": {
            "fallback": "5",
            "config_changes": "6",
            "routes": {"mod_command": "6", "auto_mod": "6", "panic": null},
            "events": {"message_delete": "6", "message_edit": null, "voice": "5"}
        }});
        // The page drops the key of an event without a channel.
        setup_logs(&st, 1, &mut c, Some(vec![])).await.unwrap();
        let l = &c["logging"];
        assert_eq!(l["fallback"], "5", "a living channel stays");
        assert_eq!(l["routes"]["mod_command"], "mod-logs");
        assert_eq!(
            l["routes"]["auto_mod"], "automod-logs",
            "deleted, not picked"
        );
        assert!(l["routes"]["panic"].is_null(), "never set, not picked");
        assert_eq!(l["config_changes"], "config-logs", "picked and deleted");
        assert_eq!(l["events"]["message_delete"], "discord-logs");
        assert!(l["events"]["message_edit"].is_null(), "left without one");
        assert_eq!(l["events"]["voice"], "5");
        let events = l["events"].as_object().unwrap();
        assert_eq!(events.len(), 3, "no other event gets a channel: {events:?}");
    }

    /// Who changed which setting shows on the dashboard: a server gets no channel for it.
    #[tokio::test]
    async fn setup_makes_no_config_changes_channel() {
        let app = axum::Router::new().route(
            "/guilds/1/channels",
            axum::routing::get(|| async { Json(json!([{"id": "5", "name": "x", "type": 0}])) })
                .post(|Json(b): Json<Value>| async move { Json(json!({"id": b["name"]})) }),
        );
        let st = mock_state(app).await;
        let mut c = json!({});
        let made = setup_logs(&st, 1, &mut c, Some(vec!["reports".into()])).await;
        assert_eq!(made.unwrap(), ["brim-logs", "mod-logs", "reports"]);
        assert!(c["logging"]["config_changes"].is_null());
        // One that is picked and lives stays.
        let mut c = json!({"logging": {"config_changes": "5"}});
        setup_logs(&st, 1, &mut c, None).await.unwrap();
        assert_eq!(c["logging"]["config_changes"], "5");
    }

    #[tokio::test]
    async fn quarantine_role_takes_over_the_oldest_fit_unheld_role_and_deletes_none() {
        let seen: crate::Shared<String, Value> = Default::default();
        let s2 = seen.clone();
        let roles = json!([
            {"id": "1", "name": "@everyone", "position": 0, "permissions": "0"},
            {"id": "9", "name": "Brim", "position": 5, "managed": true, "permissions": "8"},
            {"id": "20", "name": "Quarantine", "position": 6, "permissions": "0"},
            {"id": "30", "name": "Quarantine", "position": 1, "managed": true, "permissions": "0"},
            {"id": "50", "name": "Quarantine", "position": 3, "permissions": "8"},
            {"id": "40", "name": "Quarantine", "position": 2, "permissions": "8"}
        ]);
        let app = axum::Router::new()
            .route(
                "/guilds/1/roles",
                axum::routing::get(move || async move { Json(roles) }),
            )
            .route(
                "/users/@me",
                axum::routing::get(|| async { Json(json!({"id": "77"})) }),
            )
            .route(
                "/guilds/1/members",
                axum::routing::get(|| async {
                    Json(json!([{"user": {"id": "5"}, "roles": ["40"]}]))
                }),
            )
            .route(
                "/guilds/1/members/77",
                axum::routing::get(|| async { Json(json!({"roles": ["9"]})) }),
            )
            .route(
                "/guilds/1/roles/{id}",
                axum::routing::patch(move |Path(id): Path<String>| async move {
                    s2.lock().unwrap().insert(id, json!(true));
                    Json(json!({}))
                }),
            );
        let mut st = mock_state(app).await;
        // Which roles a setup made comes from the database.
        st.db = brim_core::db::connect(&brim_core::db::test_url().unwrap())
            .await
            .unwrap();
        // 20 is above the bot, 30 is managed and a member holds 40: 50 is the oldest that can be one.
        let role = quarantine_role(&st, 1, &json!({})).await.unwrap();
        assert_eq!(role, "50");
        let patched: Vec<String> = seen.lock().unwrap().keys().cloned().collect();
        assert_eq!(patched, ["50"], "only the taken-over role is changed");
    }

    #[tokio::test]
    async fn the_fix_turns_off_discords_join_line_where_brim_greets() {
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_955_000_000).await else {
            return;
        };
        let sent: crate::Shared<String, Value> = Default::default();
        let s2 = sent.clone();
        let server = json!({"id": g.to_string(), "owner_id": "7", "system_channel_id": "5",
            "system_channel_flags": 2});
        let app = axum::Router::new().route(
            "/guilds/{id}",
            axum::routing::get(move || async move { Json(server) }).patch(
                move |Json(b): Json<Value>| async move {
                    s2.lock().unwrap().insert("patch".into(), b);
                    Json(json!({}))
                },
            ),
        );
        st.discord.api = mock_state(app).await.discord.api;
        for (channel, want) in [
            ("6", Value::Null),
            ("5", json!({"system_channel_flags": 3})),
        ] {
            let c = json!({"greetings": {"enabled": true, "channel": channel}});
            let mut tx = st.db.begin().await.unwrap();
            let v = store::current(&st.db, g).await.unwrap().0;
            store::commit(&mut tx, g, v, &c, 7).await.unwrap();
            tx.commit().await.unwrap();
            st.discord.memo.lock().unwrap().clear();
            crate::greetings::fix(&st, &s, g, &c).await.unwrap();
            let got = sent.lock().unwrap().get("patch").cloned();
            assert_eq!(got.unwrap_or_default(), want, "greets in {channel}");
        }
    }

    /// A recorded transcript opens the gate even when no config version named its channel.
    #[tokio::test]
    async fn ticket_log_accepts_a_recorded_transcript() {
        use crate::tickets::tests::{cleanup, mock};
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_940_000_000).await else {
            return;
        };
        let (api, seen) = mock(g).await;
        st.discord.api = api;
        let read = || ticket_log(State(st.clone()), s.clone(), Path((g, 801, g as u64)));
        // The message id is the guild id, unique per test run (log_message_id is UNIQUE).
        assert!(matches!(read().await, Err(ApiError::NotFound)));
        assert!(
            seen.lock().unwrap().is_empty(),
            "Discord asked before the gate"
        );
        // The same message recorded for another server does not count.
        for (guild, number) in [(g + 1, 1), (g, 1)] {
            sqlx::query("insert into tickets (guild_id, number, user_id) values ($1, $2, 55)")
                .bind(guild)
                .bind(number)
                .execute(&st.db)
                .await
                .unwrap();
        }
        sqlx::query(
            "insert into ticket_transcripts (guild_id, number, log_channel_id, log_message_id, complete)
             values ($1, 1, 801, $2, true)",
        )
        .bind(g + 1)
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
        assert!(matches!(read().await, Err(ApiError::NotFound)));
        assert!(
            seen.lock().unwrap().is_empty(),
            "another server's transcript"
        );
        sqlx::query("update ticket_transcripts set guild_id = $1 where guild_id = $2")
            .bind(g)
            .bind(g + 1)
            .execute(&st.db)
            .await
            .unwrap();
        // Past the gate: the mock has no message route, so the read still ends in 404.
        assert!(matches!(read().await, Err(ApiError::NotFound)));
        assert!(seen.lock().unwrap().contains_key("GET 801"));
        cleanup(&st, g).await;
        cleanup(&st, g + 1).await;
    }

    #[test]
    fn log_channel_paths_are_real_log_routes() {
        let mut config = json!({});
        for (i, (path, _)) in LOG_CHANNELS.iter().enumerate() {
            let (last, parents) = path.split_last().unwrap();
            parents.iter().fold(&mut config, |v, k| &mut v[*k])[*last] = json!((i + 1).to_string());
        }
        let log: brim_logging::LogConfig =
            serde_json::from_value(config["logging"].clone()).unwrap();
        assert!(log.fallback.is_some());
        assert_eq!(log.routes.len(), 9);
        assert!(at(&config, &["appeals", "channel"]).is_string());
    }

    #[test]
    fn a_reused_public_category_and_its_synced_channels_turn_private() {
        let public = json!([
            {"id": "10", "name": "Logs", "type": 4, "permission_overwrites": [{"id": "99", "type": 0, "allow": "1024", "deny": "0"}]},
            {"id": "11", "name": "mod-logs", "type": 0, "parent_id": "10", "permission_overwrites": [{"id": "99", "type": 0, "allow": "1024", "deny": "0"}]},
            {"id": "12", "name": "chat", "type": 0, "parent_id": "10", "permission_overwrites": []}
        ]);
        let puts = privatize(1, &public, "10", "7", &[99]);
        let hit: Vec<_> = puts
            .iter()
            .map(|(c, t, b)| (*c, *t, b["deny"].as_str().unwrap()))
            .collect();
        // @everyone and the main role 99 lose View (@everyone also gets the delete lock), the bot is let in; the synced child follows, chat (not synced) does not.
        assert_eq!(
            hit,
            [
                (10, 1, "9232"),
                (10, 99, "1024"),
                (10, 7, "0"),
                (11, 1, "9232"),
                (11, 99, "1024"),
                (11, 7, "0")
            ]
        );
        // Private but not locked: only the lock goes on.
        let private = json!([{"id": "10", "name": "Logs", "type": 4, "permission_overwrites": [{"id": "1", "type": 0, "allow": "0", "deny": "1024"}]}]);
        assert_eq!(privatize(1, &private, "10", "7", &[99]).len(), 2);
        let locked = json!([{"id": "10", "name": "Logs", "type": 4, "permission_overwrites": [
            {"id": "1", "type": 0, "allow": "0", "deny": "9232"},
            {"id": "7", "type": 1, "allow": "27664", "deny": "0"}
        ]}]);
        assert!(privatize(1, &locked, "10", "7", &[99]).is_empty());
    }

    #[test]
    fn new_levels_keep_a_level_role_changed_during_the_run() {
        let before = json!({"trusted_admin": "1"});
        // The Owner removed the TA role and set an Owner role meanwhile.
        let now = json!({"owner": "8"});
        let made = json!({"trusted_admin": "1", "owner": "9"});
        assert_eq!(
            super::new_levels(&before, &now, &made),
            json!({"owner": "8"})
        );
        // Nothing changed meanwhile: the setup's roles go in.
        let made = json!({"trusted_admin": "2", "owner": "9"});
        assert_eq!(
            super::new_levels(&before, &before, &made),
            json!({"trusted_admin": "2", "owner": "9"})
        );
    }

    #[test]
    fn put_changes_keeps_a_save_made_meanwhile() {
        let before = json!({"antinuke": {"quarantine_role": "1"}, "misc": {"x": 1}});
        let after = json!({"antinuke": {"quarantine_role": "2"}, "misc": {"x": 1}, "logging": {"fallback": "9"}});
        let mut latest =
            json!({"antinuke": {"quarantine_role": "1", "punish": true}, "misc": {"x": 5}});
        super::put_changes(&mut latest, &before, &after);
        assert_eq!(
            latest,
            json!({"antinuke": {"quarantine_role": "2", "punish": true}, "misc": {"x": 5}, "logging": {"fallback": "9"}})
        );
    }

    #[test]
    fn unused_channel_takes_the_oldest_unused_text_channel() {
        let channels = json!([
            {"id": "30", "name": "reports", "type": 0},
            {"id": "2", "name": "reports", "type": 0},
            {"id": "9", "name": "reports", "type": 0},
            {"id": "3", "name": "reports", "type": 4},
            {"id": "4", "name": "appeals", "type": 0}
        ]);
        let config = json!({"logging": {"events": {"ban": "2"}}});
        assert_eq!(
            unused_channel(&channels, &config, "reports").as_deref(),
            Some("9")
        );
        assert_eq!(unused_channel(&channels, &config, "panic-logs"), None);
        let old = json!([{"id": "5", "name": "tommybot-logs", "type": 0}]);
        assert_eq!(
            unused_channel(&old, &json!({}), "brim-logs").as_deref(),
            Some("5")
        );
        let config = json!({"misc": {"quarantine_role": "6"}});
        assert_eq!(oldest_unused(["6", "50", "7"], &config), Some("7"));
        assert_eq!(oldest_unused(["6"], &config), None);
    }

    /// A new server's channels, in any language, and anything more.
    #[test]
    fn a_server_with_channels_of_its_own() {
        let of = |types: &[i64]| types.iter().map(|t| json!({"type": t})).collect::<Vec<_>>();
        assert!(super::as_discord_made(&of(&[4, 4, 0, 2])));
        assert!(super::as_discord_made(&[]));
        for more in [&[0, 0][..], &[2, 2], &[4, 4, 4], &[0, 15], &[5]] {
            assert!(!super::as_discord_made(&of(more)), "{more:?}");
        }
    }

    /// The Tickets category lets in the saved ticket staff and the ones the setup just made, and
    /// names no role that was deleted: Discord would refuse the channel.
    #[tokio::test]
    async fn the_ticket_category_lets_in_the_level_roles() {
        let Some((mut st, _, g)) = crate::api::g3_handler_tests::setup(9_967_000_000).await else {
            return;
        };
        let app = axum::Router::new()
            .route(
                "/guilds/{id}/roles",
                axum::routing::get(|| async { Json(json!([{"id": "21"}])) }),
            )
            .route(
                "/guilds/{id}/channels",
                axum::routing::post(|Json(b): Json<Value>| async move {
                    let mut roles: Vec<String> = b["permission_overwrites"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|o| o["type"] == 0 && o["allow"] != "0")
                        .filter_map(|o| Some(o["id"].as_str()?.to_string()))
                        .collect();
                    roles.sort();
                    Json(json!({"id": roles.join(" ")}))
                }),
            );
        st.discord.api = mock_state(app).await.discord.api;
        // 20 was deleted in Discord.
        sqlx::query("insert into level_roles (guild_id, level, role_id) values ($1, 'owner', 20), ($1, 'trusted_admin', 21)")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        let mut c = json!({"tickets": {"log_channel": "5"}});
        let made = ticket_channels_for(&st, g, &mut c, vec!["22".into()]).await;
        sqlx::query("delete from level_roles where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        made.unwrap();
        assert_eq!(c["tickets"]["category"], "21 22");
    }

    /// The golden channel setup turns Protection on, so it asks what that switch asks: with Panic
    /// Mode set up, only the owner or an Extra Owner moves it.
    #[tokio::test]
    async fn the_golden_channel_setup_asks_the_module_bar() {
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(9_861_000_000).await else {
            return;
        };
        sqlx::query("insert into trusted_admins (guild_id, user_id) values ($1, 32)")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        st.discord.memo.lock().unwrap().insert(
            format!("/guilds/{g}/members/32"),
            (std::time::Instant::now(), Some(json!({"roles": []}))),
        );
        let (version, _) = store::current(&st.db, g).await.unwrap();
        let off = json!({"modules": {"protection": false}, "panic": {"executors": 3}});
        let mut tx = st.db.begin().await.unwrap();
        let version = store::commit(&mut tx, g, version, &off, 7).await.unwrap();
        tx.commit().await.unwrap();
        let admin = Sess { user_id: 32, ..s };
        let b = serde_json::from_value(json!({"expected_version": version})).unwrap();
        let r = catch_channel(State(st.clone()), admin, Path(g), Json(b)).await;
        sqlx::query("delete from trusted_admins where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        assert!(
            matches!(r, Err(ApiError::Forbidden(_))),
            "{:?}",
            r.map(|r| r.0)
        );
    }

    /// A golden channel setup that read the settings before another one ended makes nothing.
    #[tokio::test]
    async fn the_golden_lock_refuses_settings_read_before_another_setup() {
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(9_861_100_000).await else {
            return;
        };
        let read = store::current(&st.db, g).await.unwrap().0;
        let mut tx = st.db.begin().await.unwrap();
        let after = store::commit(&mut tx, g, read, &json!({}), s.user_id)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let late = catch_lock(&st, g, read).await.map(drop);
        let ok = catch_lock(&st, g, after).await.unwrap();
        ok.done().await;
        brim_core::db::purge_guild(&st.db, g).await.unwrap();
        assert!(matches!(late, Err(ApiError::Conflict(_))), "{late:?}");
    }

    /// A Channel Setup push waits while the log channels are set up.
    #[tokio::test]
    async fn a_push_waits_for_the_log_channel_setup() {
        let Some((st, _, g)) = crate::api::g3_handler_tests::setup(9_968_000_000).await else {
            return;
        };
        let version = store::current(&st.db, g).await.unwrap().0;
        let held = log_lock(&st, g, version).await.unwrap();
        let push = crate::channels::hold_pushes(&st, g).await.map(drop);
        held.done().await;
        assert!(matches!(push, Err(ApiError::Busy(_))), "{push:?}");
    }

    /// Auto Setup and "Set up log channels" never make the log channels beside each other.
    #[tokio::test]
    async fn a_setup_run_and_the_log_button_wait_for_each_other() {
        let base = 9_963_000_000;
        let Some((st, mut s, g)) = crate::api::g3_handler_tests::setup(base).await else {
            return;
        };
        (s.stepped_up, s.step_up_guild) = (true, Some(g));
        let version = store::current(&st.db, g).await.unwrap().0;
        let run = run_locks(&st, g, Some(version)).await.unwrap();
        let b = serde_json::from_value(json!({"expected_version": version})).unwrap();
        let button = log_setup(State(st.clone()), s, Path(g), Json(b)).await;
        run.done().await;
        assert!(matches!(button, Err(ApiError::Busy(_))), "{button:?}");
        let button = log_lock(&st, g, version).await.unwrap();
        let run = run_locks(&st, g, Some(version)).await.map(drop);
        button.done().await;
        assert!(matches!(run, Err(ApiError::Busy(_))), "{run:?}");
    }

    /// The web app cannot call `module_of`: its `module_key` has the same arms.
    #[test]
    fn the_web_app_knows_every_module_of_a_part() {
        let arms = |src: &str, start: &str, name: &str| {
            let body = src.split(start).nth(1).expect(start);
            let body = body.split("\n}").next().unwrap_or_default();
            let body = body.replacen(&format!("match {name} {{"), "", 1);
            body.split_whitespace().collect::<String>()
        };
        let core = arms(
            include_str!("../../core/src/sections.rs"),
            "pub fn module_of(section: &str) -> Option<&'static str> {",
            "section",
        );
        let ui = arms(
            include_str!("../ui/src/modules.rs"),
            "pub fn module_key(part: &str) -> Option<&'static str> {",
            "part",
        );
        assert!(core.contains("server_joins"), "{core}");
        assert_eq!(ui, core, "ui/src/modules.rs module_key");
    }
}
