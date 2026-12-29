use crate::{
    access::{self, Facts, Level},
    auth::Sess,
    diff, store, ApiError, AppState,
};
use axum::{
    extract::{Path, Query, State},
    Json,
};
use brim_core::{limits, permits};
use serde::Deserialize;
use serde_json::{json, Value};

pub(crate) type Res = Result<Json<Value>, ApiError>;

/// Permit perms of the user's permit, held by user id (a role gives none), as the bot reads it.
pub(crate) async fn permit_perms(
    st: &AppState,
    s: &Sess,
    guild: i64,
) -> Result<Vec<String>, ApiError> {
    // Not in the server: no permit, as the bot reads it (a permit by id outlives no one).
    if st
        .discord
        .member(guild, &s.user_id.to_string())
        .await?
        .is_none()
    {
        return Ok(vec![]);
    }
    let top = brim_core::permits::top_permit(&st.db, guild, s.user_id).await?;
    Ok(top.map(|p| p.1).unwrap_or_default())
}

/// The bot owner (the Discord owner, or the account that claimed the rescue key:
/// `permits::bot_owner`), checked fresh against Discord and against what the bot recorded:
/// owner-only writes (Extra Owners, Keep, purge, rescue key) need the bot to have processed an
/// ownership change, so it has paused the previous owner's staff first.
pub(crate) async fn is_discord_owner(
    st: &AppState,
    s: &Sess,
    guild: i64,
) -> Result<bool, ApiError> {
    Ok(owner_state(st, s, guild, true).await? == Some(true))
}

/// None: not the owner. Some(true): the owner, and the bot's `guild_owners` agrees. Some(false):
/// Discord says this user is the owner, but the bot has not processed the change yet (a failed
/// `on_owner`); a retry is queued. Only the memoized owner is checked fresh, so other users cost
/// no Discord call.
async fn owner_state(
    st: &AppState,
    s: &Sess,
    guild: i64,
    always_fresh: bool,
) -> Result<Option<bool>, ApiError> {
    if bot_owner(st, guild, false).await? != Some(s.user_id) {
        return Ok(None);
    }
    // The memo is 30 s old at most, but the bot moves guild_owners and records the handover within
    // a second, so a stale memo never keeps the previous owner at Owner level.
    let (other_owner, was_owner): (bool, bool) = sqlx::query_as(
        "select exists(select 1 from guild_owners where guild_id = $1 and owner_id <> $2),
                exists(select 1 from owner_handovers where guild_id = $1 and old_owner = $2)",
    )
    .bind(guild)
    .bind(s.user_id)
    .fetch_one(&st.db)
    .await?;
    if was_owner {
        return Ok(None);
    }
    if !other_owner && !always_fresh {
        return Ok(Some(true));
    }
    // Fail closed: Discord must confirm it now, and a lookup error is "not the owner".
    if bot_owner(st, guild, true).await.ok().flatten() != Some(s.user_id) {
        return Ok(None);
    }
    if !other_owner {
        return Ok(Some(true));
    }
    // At most once an hour per server: a job dropped after its retries failed would otherwise come
    // back on every request and repeat its failure log (R-h3 round 3, 3). The bot's own guild
    // events still queue it at once.
    // shortcut: per process, so a dashboard restart may queue once more; fine for one instance.
    static QUEUED: std::sync::Mutex<std::collections::BTreeMap<i64, std::time::Instant>> =
        std::sync::Mutex::new(std::collections::BTreeMap::new());
    let due = {
        let mut q = QUEUED.lock().unwrap();
        let due = q
            .get(&guild)
            .is_none_or(|at| at.elapsed() > std::time::Duration::from_secs(3600));
        if due {
            q.insert(guild, std::time::Instant::now());
        }
        due
    };
    if due {
        brim_core::jobs::enqueue_once(&st.db, guild, "owner_check", chrono::Utc::now().timestamp())
            .await?;
    }
    Ok(Some(false))
}

/// The account holding the bot's Owner level (`permits::bot_owner`), from the memoized Discord
/// owner or, `fresh`, one at most 2 s old. None when Discord names no usable owner.
pub(crate) async fn bot_owner(
    st: &AppState,
    guild: i64,
    fresh: bool,
) -> Result<Option<i64>, ApiError> {
    let discord = if fresh {
        st.discord.guild_owner_fresh(guild).await?
    } else {
        st.discord.guild_owner(guild).await?
    };
    let Ok(discord) = discord.parse::<i64>() else {
        return Ok(None);
    };
    Ok(Some(
        brim_core::permits::bot_owner(&st.db, guild, discord).await?,
    ))
}

/// Re-resolved on every request, including writes (spec 3.1).
pub(crate) async fn level_of(st: &AppState, s: &Sess, guild: i64) -> Result<Level, ApiError> {
    Ok(access_of(st, s, guild).await?.0)
}

/// The level and, when the level came from permits, the permit perms it was read from (empty for
/// an Owner, Extra Owner or Trusted Admin: none were read).
async fn access_of(st: &AppState, s: &Sess, guild: i64) -> Result<(Level, Vec<String>), ApiError> {
    // The real owner keeps Owner level while the bot catches up on a change (R-h3 round 2, 3);
    // the owner-only writes still wait for it.
    let discord_owner = owner_state(st, s, guild, false).await?.is_some();
    let (mut extra_owner, mut trusted_admin): (bool, bool) = sqlx::query_as(
        "select exists(select 1 from extra_owners where guild_id = $1 and user_id = $2),
                exists(select 1 from trusted_admins where guild_id = $1 and user_id = $2)",
    )
    .bind(guild)
    .bind(s.user_id)
    .fetch_one(&st.db)
    .await?;
    // A banned or departed EO/TA keeps the table row, so the list alone never grants access.
    if !discord_owner
        && (extra_owner || trusted_admin)
        && st
            .discord
            .member(guild, &s.user_id.to_string())
            .await?
            .is_none()
    {
        (extra_owner, trusted_admin) = (false, false);
    }
    // A quarantined Trusted Admin has no permit power (owner decision 2026-11-15); an Extra Owner
    // stays (the bot's `permits::resolve` too).
    if trusted_admin && !extra_owner && !discord_owner {
        let held: bool = sqlx::query_scalar(
            "select exists(select 1 from quarantines where guild_id = $1 and user_id = $2)",
        )
        .bind(guild)
        .bind(s.user_id)
        .fetch_one(&st.db)
        .await?;
        trusted_admin = !held;
    }
    let perms = if discord_owner || extra_owner || trusted_admin {
        vec![]
    } else {
        permit_perms(st, s, guild).await?
    };
    let level = access::level(&Facts {
        discord_owner,
        extra_owner,
        trusted_admin,
        permit_perms: &perms,
    });
    Ok((level, perms))
}

pub(crate) async fn require(
    st: &AppState,
    s: &Sess,
    guild: i64,
    min: Level,
    step_up: bool,
) -> Result<Level, ApiError> {
    let l = level_of(st, s, guild).await?;
    if l < min {
        return Err(ApiError::Forbidden("insufficient dashboard access"));
    }
    if step_up && !s.stepped_up_for(guild) {
        return Err(ApiError::StepUp);
    }
    Ok(l)
}

/// Dashboard access plus one of the given permits (Admin and above skip the permit).
pub(crate) async fn staff(
    st: &AppState,
    s: &Sess,
    guild: i64,
    perms: &[&str],
) -> Result<Level, ApiError> {
    let (l, held) = access_of(st, s, guild).await?;
    if l < Level::Viewer {
        return Err(ApiError::Forbidden("insufficient dashboard access"));
    }
    // The perms `access_of` read go on: a second read in the same request could only disagree.
    if l >= Level::Admin || held.iter().any(|p| perms.contains(&p.as_str())) {
        Ok(l)
    } else {
        Err(ApiError::Forbidden("needs a permit for this page"))
    }
}

/// The sample messages the bot saved at startup, for the previews and the public front page (no login); empty before its first start.
pub async fn previews(State(st): State<AppState>) -> Res {
    let m: Option<Value> = sqlx::query_scalar("select messages from bot_previews")
        .fetch_optional(&st.db)
        .await?;
    Ok(Json(m.unwrap_or_else(|| json!({}))))
}

/// The command list the bot saved with the previews, for the public Commands page (no login).
pub async fn commands(State(st): State<AppState>) -> Res {
    let m = sqlx::query_scalar::<_, Option<Value>>("select messages->'commands' from bot_previews")
        .fetch_optional(&st.db)
        .await?
        .flatten();
    Ok(Json(m.unwrap_or_else(|| json!({}))))
}

/// The Terms and the Privacy Policy of the running version, for the public pages (no login). A
/// self-hosted copy shows its own texts, not the newest ones on GitHub.
pub async fn legal(Path(doc): Path<String>) -> Res {
    let text = match doc.as_str() {
        "privacy" => include_str!("../../../PRIVACY.md"),
        "terms" => include_str!("../../../TERMS.md"),
        _ => return Err(ApiError::NotFound),
    };
    Ok(Json(json!({ "text": text })))
}

const MAX_WARN_ACTIONS: usize = 5;

/// The length limits of the lists the dashboard adds to with "+", from the constants the saves
/// check, so the UI's "3 / 10" counters never drift from the server.
pub async fn limits(_: Sess) -> Json<Value> {
    use brim_core::sections as c;
    Json(json!({
        "messages": crate::embeds::MAX_MESSAGES,
        "per_message": crate::msgrules::MAX_RULES,
        "mcp_tokens": crate::mcp::MAX_TOKENS,
        "ticket_panels": c::MAX_PANELS,
        "panel_fields": c::MAX_PANEL_FIELDS,
        "appeal_fields": c::MAX_APPEAL_FIELDS,
        "warn_actions": MAX_WARN_ACTIONS,
        "command_aliases": brim_core::cmdcfg::MAX_ALIASES,
        "command_cooldown_secs": brim_core::cmdcfg::MAX_COOLDOWN_SECS,
        "command_delete_secs": brim_core::cmdcfg::DELETE_SECS.1,
    }))
}

/// The toggles of the permit editor, so the page never carries its own copy of the permission list.
pub async fn permit_catalog(_: Sess) -> Json<Value> {
    Json(json!(brim_core::permits::CATALOG
        .iter()
        .map(
            |s| json!({"id": s.id, "title": s.title, "items": s.items.iter().map(|d| json!({
            "key": d.key, "label": d.label, "help": d.help, "flag": d.flag, "locked": d.locked,
        })).collect::<Vec<_>>()})
        )
        .collect::<Vec<_>>()))
}

/// Levels of one account in several servers, a few at a time: each one is its own few queries and
/// Discord reads, so the page waits for the slowest group, not for the sum.
async fn levels_of(
    st: &AppState,
    s: &Sess,
    ids: &[i64],
) -> Result<std::collections::HashMap<i64, Level>, ApiError> {
    let mut out = std::collections::HashMap::new();
    for chunk in ids.chunks(8) {
        let mut set = tokio::task::JoinSet::new();
        for &id in chunk {
            let (st, s) = (st.clone(), s.clone());
            set.spawn(async move { (id, level_of(&st, &s, id).await) });
        }
        for (id, level) in set.join_all().await {
            out.insert(id, level?);
        }
    }
    Ok(out)
}

/// Which of `ids` the bot is in, from the table it keeps itself.
async fn bot_in(db: &sqlx::PgPool, ids: &[i64]) -> sqlx::Result<std::collections::HashSet<i64>> {
    Ok(sqlx::query_scalar(
        "select o.guild_id from guild_owners o where o.guild_id = any($1)
           and not exists (select 1 from guild_left l where l.guild_id = o.guild_id)",
    )
    .bind(ids)
    .fetch_all(db)
    .await?
    .into_iter()
    .collect())
}

pub async fn guilds(State(st): State<AppState>, s: Sess) -> Res {
    let mut out = vec![];
    let mut addable = vec![];
    let mine = crate::auth::user_guilds(&st, &s).await?;
    // Where the bot is: its own table (the bot keeps it from the gateway), not a paged read of
    // every server from Discord on each load.
    let ids: Vec<i64> = mine.iter().filter_map(|g| g.id.parse().ok()).collect();
    let bot_in = bot_in(&st.db, &ids).await?;
    let in_ids: Vec<i64> = ids.into_iter().filter(|i| bot_in.contains(i)).collect();
    let mut levels = levels_of(&st, &s, &in_ids).await?;
    for g in mine {
        let Ok(id) = g.id.parse::<i64>() else {
            continue;
        };
        if !bot_in.contains(&id) {
            // Where the person may add the bot: listed after the servers the bot is in.
            if g.can_add_bot() {
                addable.push(json!({"id": g.id, "name": g.name, "icon": g.icon, "banner": g.banner, "addable": true}));
            }
            continue;
        }
        let level = levels.remove(&id).unwrap_or(Level::None);
        if level > Level::None {
            out.push(json!({"id": g.id, "name": g.name, "icon": g.icon, "banner": g.banner, "level": level}));
        }
    }
    // A server held by a rescue claim opens before the account has joined it (owner decision 2026-11-18).
    let held: Vec<i64> =
        sqlx::query_scalar("select server_id from rescue_owners where user_id = $1")
            .bind(s.user_id)
            .fetch_all(&st.db)
            .await?;
    // A claim outlives Brim's stay: such a server has no level to read.
    let stayed = self::bot_in(&st.db, &held).await?;
    for id in held.into_iter().filter(|i| stayed.contains(i)) {
        if out
            .iter()
            .any(|g| g["id"].as_str() == Some(id.to_string().as_str()))
        {
            continue;
        }
        let level = level_of(&st, &s, id).await?;
        if let (true, Some(name)) = (level > Level::None, st.discord.guild_name(id).await?) {
            out.push(json!({"id": id.to_string(), "name": name, "icon": null, "banner": null, "level": level}));
        }
    }
    out.extend(addable);
    Ok(Json(json!(out)))
}

/// Servers whose page waits for Brim to come in ([`page_access`]).
static WAITED: std::sync::Mutex<std::collections::BTreeSet<i64>> =
    std::sync::Mutex::new(std::collections::BTreeSet::new());

/// Drops the "not found" answers of Discord kept for a server: they are from before Brim was there.
fn forget_missing(st: &AppState, guild: i64) {
    let at = format!("/guilds/{guild}");
    let mut m = st.discord.memo.lock().unwrap();
    m.retain(|k, (_, v)| {
        let rest = k.strip_prefix(&at);
        v.is_some() || !rest.is_some_and(|r| r.is_empty() || r.starts_with(['/', '?']))
    });
}

#[derive(Deserialize, Default)]
pub struct Look {
    /// The page waited long enough: ask Discord if Brim is in the server.
    #[serde(default)]
    look: bool,
}

/// The user's access per dashboard page, fetched again on every page change so permit edits show at once.
pub async fn page_access(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Query(q): Query<Look>,
) -> Res {
    // Just invited: the bot has not seen the server yet, and Discord may not know it there either. The
    // page waits and asks again. The bot can also be down: then Discord knows it is there.
    if bot_in(&st.db, &[guild]).await?.is_empty() {
        {
            let mut waited = WAITED.lock().unwrap();
            if waited.len() >= 10_000 {
                waited.clear();
            }
            waited.insert(guild);
        }
        let offline = q.look && st.discord.guild_name(guild).await?.is_some();
        return Ok(Json(
            json!({"guild": guild.to_string(), "level": Level::None, "pages": {}, "waiting": true, "offline": offline}),
        ));
    }
    let waited = WAITED.lock().unwrap().remove(&guild);
    if waited {
        forget_missing(&st, guild);
    }
    let (level, held) = access_of(&st, &s, guild).await?;
    // Trusted admins too: View Staff Activity is the one permit their level does not imply, and
    // `access_of` reads no permits for them.
    let perms = match level {
        Level::Owner => vec![],
        Level::Admin => permit_perms(&st, &s, guild).await?,
        _ => held,
    };
    let mut pages: serde_json::Map<String, Value> = access::PAGES
        .iter()
        .map(|p| (p.to_string(), json!(access::page(p, level, &perms))))
        .collect();
    // For each page this user may only read: the level that may change it, for the greyed
    // sidebar link, tab and note.
    let needs: serde_json::Map<String, Value> = pages
        .iter()
        .filter(|(_, a)| *a == &json!(access::PageAccess::Read))
        .map(|(p, _)| (p.clone(), json!(access::need(p))))
        .collect();
    // Protections this user may only turn on: the level that may turn them off or weaken them.
    let weaker: serde_json::Map<String, Value> = brim_core::bars::PROTECTIONS
        .iter()
        .filter_map(|sec| access::weaker(sec, level).map(|l| (sec.to_string(), json!(l))))
        .collect();
    let physical = level == Level::Owner && is_discord_owner(&st, &s, guild).await?;
    if level == Level::Owner && !physical {
        pages.insert("rescue".into(), json!(access::PageAccess::Hidden));
    }
    // The page asks the physical owner for a new rescue key once the old one expired.
    let rescue_prompt = physical && crate::ops::rescue_expired(&st.db, guild).await?;
    let cmds = sqlx::query_scalar::<_, Option<Value>>(
        "select messages->'commands'->'commands' from bot_previews",
    )
    .fetch_optional(&st.db)
    .await?
    .flatten()
    .unwrap_or_default();
    let denied: Vec<&str> = cmds
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| !access::command(c["perm"].as_str().unwrap_or("owner"), level, &perms))
        .filter_map(|c| c["name"].as_str())
        .collect();
    Ok(Json(
        json!({"guild": guild.to_string(), "level": level, "pages": pages, "needs": needs, "weaker": weaker, "commands_denied": denied, "rescue_prompt": rescue_prompt}),
    ))
}

/// Viewers do not see who holds Extra Owner, Trusted Admin or a permit (owner decision, security review);
/// Editor and up see everything. The permit roles stay: they are no list of persons.
fn hide_holders(level: Level, permits: &mut Value) {
    if level > Level::Viewer {
        return;
    }
    permits["eo"] = json!([]);
    permits["ta"] = json!([]);
    for p in permits["custom"].as_array_mut().into_iter().flatten() {
        p["members"] = json!([]);
    }
}

/// The member lists of a config that Viewers do not see either (S47): the permit holders, the
/// quarantine whitelist, the golden channel's members, the blocked ticket members and the Auto Mod
/// whitelists. Editor and up see everything.
/// The settings that list members by id. A test keeps it equal to the schema's "users" fields.
const MEMBER_LISTS: [&str; 8] = [
    "/antinuke/quarantine_whitelist",
    "/catch/users",
    "/logging/ignored_users",
    "/tickets/blocked",
    "/whitelist/users",
    "/whitelist/invites/users",
    "/whitelist/mentions/users",
    "/whitelist/everyone/users",
];

fn hide_people(level: Level, config: &mut Value) {
    if level > Level::Viewer {
        return;
    }
    if config["permits"].is_object() {
        hide_holders(level, &mut config["permits"]);
    }
    for path in MEMBER_LISTS {
        if let Some(v) = config.pointer_mut(path).filter(|v| v.is_array()) {
            *v = json!([]);
        }
    }
}

/// The level each section's change needs (the one bar table), so a page can grey what the user
/// cannot save and say why. Only a hint: every save is checked again.
fn bars() -> Value {
    let all = access::SECTIONS.iter().map(|sec| {
        let (level, step_up) = access::write_bar(sec);
        (sec.to_string(), json!({"level": level, "step_up": step_up}))
    });
    Value::Object(all.collect())
}

pub async fn get_config(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    // Before Discord is asked: its "unknown server" would be reused after the bot is in.
    if bot_in(&st.db, &[guild]).await?.is_empty() {
        return Err(ApiError::NotFound);
    }
    let level = require(&st, &s, guild, Level::Viewer, false).await?;
    let (version, mut config) = store::current(&st.db, guild).await?;
    config["permits"] = store::read_permits(&mut *st.db.acquire().await?, guild).await?;
    hide_people(level, &mut config);
    Ok(Json(
        json!({"version": version, "config": config, "level": level, "sensitive": access::SENSITIVE, "unread": unread_sections(&config), "bars": bars()}),
    ))
}

#[derive(Deserialize)]
pub struct Put {
    expected_version: i32,
    value: Value,
}

/// Where `log_change` posts `text` (`brim_core::change_log`): nowhere, or for a line that warns the
/// picked Config changes channel, else Brim logs. With `version` also that of the version before.
async fn change_log_channels(
    db: &sqlx::PgPool,
    guild: i64,
    config: &Value,
    version: Option<i32>,
    text: &str,
) -> Vec<String> {
    use brim_core::change_log::{self, Saved};
    let mut saved = None;
    if let Some(v) = version {
        let rows: Vec<(i32, Value)> = sqlx::query_as(
            "select version, config from guild_config
             where guild_id = $1 and version in ($2 - 1, $2) order by version desc",
        )
        .bind(guild)
        .bind(v)
        .fetch_all(db)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!("settings versions of the change log line not read: {e:#}");
            vec![]
        });
        let mut rows = rows.into_iter();
        saved = match (rows.next(), rows.next()) {
            (Some((n, now)), Some((_, was))) if n == v => {
                Some((access::with_defaults(&was, &now), now))
            }
            // The first version of a server.
            (Some((n, now)), None) if n == v && v <= 1 => {
                Some((access::with_defaults(&json!({}), &now), now))
            }
            _ => None,
        };
    }
    let warns = change_log::warns(
        text,
        match (&saved, version) {
            (_, None) => Saved::No,
            (None, _) => Saved::Unread,
            (Some((was, now)), _) => Saved::Versions(was, now),
        },
    );
    if !warns {
        return vec![];
    }
    let mut channels: Vec<String> = [Some(config), saved.as_ref().map(|(was, _)| was)]
        .into_iter()
        .flatten()
        .filter_map(|c| change_log::channel(&c["logging"]).map(String::from))
        .collect();
    channels.dedup();
    channels
}

/// Stores the change line (`dashboard_audit`, shown on the History page) and posts it where
/// [`change_log_channels`] says, if anywhere. `by` made the change. `version` is the config version this change saved, if
/// any: then the channel of the version before gets it too, so a save that clears or moves the log
/// is still seen there.
pub(crate) async fn log_change(
    st: &AppState,
    guild: i64,
    by: i64,
    config: &Value,
    version: Option<i32>,
    text: String,
) {
    // The change is already made: a failed write is logged, never a reason to report failure.
    let stored = sqlx::query(
        "insert into dashboard_audit (guild_id, user_id, text, config_version) values ($1, $2, $3, $4)",
    )
    .bind(guild)
    .bind(by)
    .bind(&text)
    .bind(version)
    .execute(&st.db)
    .await;
    if let Err(e) = stored {
        tracing::warn!(guild, by, "dashboard change line not stored: {e:#}");
    }
    let channels = change_log_channels(&st.db, guild, config, version, &text).await;
    if channels.is_empty() {
        return;
    }
    // The log line names the version by its time, as the History page does.
    let text = match version {
        Some(v) => match version_name(&st.db, guild, v).await {
            Some(name) => format!("{text} -> config {name}"),
            None => text,
        },
        None => text,
    };
    for ch in channels {
        let text = text.clone();
        let d = st.discord.clone();
        let (db, config) = (st.db.clone(), config.clone());
        tokio::spawn(async move {
            let log = brim_logging::Log::new("Configuration Changed", brim_logging::embed::BLUE)
                .text(&text)
                .time();
            let embed = crate::discord::framed(&db, guild, "log.config_changes", log).await;
            let posted = match crate::discord::Readers::load(&db, guild, &config).await {
                Ok(who) => d
                    .post_embed_with(guild, &who, &ch, embed, json!([]))
                    .await
                    .map(drop),
                Err(e) => Err(e),
            };
            if let Err(e) = posted {
                tracing::warn!("config-changes log failed: {e:#}");
            }
        });
    }
}

/// The name of a settings version: its time to the second (UTC), for example `2026-12-13 15:19:42`.
/// A version that shares its second with an earlier version of the server adds the microseconds
/// (`2026-12-13 15:19:42.123456`), so no two versions of a server have one name. The version number
/// stays in the database and in the routes. SQL over `guild_config c`; History and the log line use it.
const VERSION_NAME: &str = "to_char(c.created_at at time zone 'UTC', 'YYYY-MM-DD HH24:MI:SS') ||
    case when exists (select 1 from guild_config o where o.guild_id = c.guild_id and o.version < c.version
                        and date_trunc('second', o.created_at) = date_trunc('second', c.created_at))
         then to_char(c.created_at at time zone 'UTC', '.US') else '' end";

/// The name of version `v` of `guild` (see [`VERSION_NAME`]); `None` when it is not stored.
async fn version_name(db: &sqlx::PgPool, guild: i64, v: i32) -> Option<String> {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select {VERSION_NAME} from guild_config c where c.guild_id = $1 and c.version = $2"
    )))
    .bind(guild)
    .bind(v)
    .fetch_optional(db)
    .await
    .ok()
    .flatten()
}

/// [`log_change`] for a change `s` made: "<@id> {what}". [`log_change`] adds the version.
pub(crate) async fn log_by(
    st: &AppState,
    s: &Sess,
    guild: i64,
    config: &Value,
    version: Option<i32>,
    what: &str,
) {
    log_change(st, guild, s.user_id, config, version, by_line(s, what)).await
}

/// The one way a log or notice text names the person who acted: `<@id> (id)`
/// (`brim_core::people::person`). Never a name in front of it. The person is logged in, so Brim
/// knows them; a plain name is for a person who is gone (`people::gone`).
pub(crate) fn who(s: &Sess) -> String {
    brim_core::people::person(s.user_id)
}

/// "<@id> {what}": the start of a change line.
pub(crate) fn by_line(s: &Sess, what: &str) -> String {
    format!("{} {what}", who(s))
}

/// The first id `new` adds that is not one of the guild's channels or roles.
fn foreign_id(
    section: &str,
    new: &Value,
    old: &Value,
    channels: &Value,
    roles: &Value,
) -> Option<String> {
    let (old_ch, old_ro) = crate::schema::ids(section, old);
    let (ch, ro) = crate::schema::ids(section, new);
    let known = |list: &Value, id: &String| {
        list.as_array()
            .into_iter()
            .flatten()
            .any(|x| x["id"].as_str() == Some(id))
    };
    // Ids already stored are left alone, so a deleted channel never blocks saving the rest.
    ch.into_iter()
        .filter(|id| !old_ch.contains(id))
        .find(|id| !known(channels, id))
        .or_else(|| {
            ro.into_iter()
                .filter(|id| !old_ro.contains(id))
                .find(|id| !known(roles, id))
        })
}

/// The bot is in many servers: a section may only point at this guild's channels and roles.
async fn check_ids(
    st: &AppState,
    guild: i64,
    section: &str,
    new: &Value,
    old: &Value,
) -> Result<(), ApiError> {
    if foreign_id(section, new, old, &Value::Null, &Value::Null).is_none() {
        return Ok(());
    }
    // What Brim knows: a save never fails because Discord holds a read back (pitfalls/discord/bulk-work-used-the-shared-bucket.md).
    let get = |p| async move { st.discord.known(&format!("/guilds/{guild}/{p}")).await };
    let (channels, roles) = (get("channels").await?, get("roles").await?);
    match foreign_id(section, new, old, &channels, &roles) {
        Some(id) => Err(ApiError::BadRequest(format!(
            "{id} is not a channel or role of this server"
        ))),
        None => Ok(()),
    }
}

/// Only users can be Extra Owner, Trusted Admin or on the quarantine whitelist (owner decision 11-13): every
/// id `new` adds to those lists over `old` must be a Discord user that is not a bot. A failed lookup refuses.
pub(crate) async fn users_only(st: &AppState, new: &Value, old: &Value) -> Result<(), ApiError> {
    for (p, what) in [
        ("/permits/eo", "an Extra Owner"),
        ("/permits/ta", "a Trusted Admin"),
        (
            "/antinuke/quarantine_whitelist",
            "on the quarantine whitelist",
        ),
    ] {
        let list = |v: &Value| v.pointer(p).and_then(Value::as_array).cloned();
        let had = list(old).unwrap_or_default();
        for v in list(new)
            .unwrap_or_default()
            .iter()
            .filter(|v| !had.contains(v))
        {
            let Some(id) = v
                .as_str()
                .and_then(|s| s.parse::<i64>().ok())
                .or(v.as_i64())
            else {
                continue; // not an id: the save drops it
            };
            match st.discord.user(id).await {
                Ok(Some(u)) if u["bot"] != true => {}
                Ok(Some(_)) => return Err(ApiError::BadRequest(format!(
                    "<@{id}> is a bot, and only users can be {what}. Add the bot as a member of a permit instead: it gets exactly the whitelist flags you pick."
                ))),
                Ok(None) => return Err(ApiError::BadRequest(format!(
                    "{id} is not a Discord user: check the ID"
                ))),
                _ => return Err(ApiError::BadRequest(format!(
                    "could not check that {id} is a user and not a bot, so the change was refused. Try again."
                ))),
            }
        }
    }
    Ok(())
}

/// A person added to a permit (by id, over `old`) must be in the server: listing someone who is not
/// there would hand them a permit when they join. A failed lookup refuses.
pub(crate) async fn members_ok(
    st: &AppState,
    guild: i64,
    new: &Value,
    old: &Value,
) -> Result<(), ApiError> {
    let ids = |v: &Value| -> Vec<String> {
        let custom = v["custom"].as_array().into_iter().flatten();
        let ids = custom.filter_map(|p| p["members"].as_array()).flatten();
        ids.filter_map(|u| u.as_str().map(String::from)).collect()
    };
    let had = ids(old);
    for id in ids(new).iter().filter(|u| !had.contains(u)) {
        match st.discord.member(guild, id).await {
            Ok(Some(_)) => {}
            Ok(None) => {
                return Err(ApiError::BadRequest(format!(
                    "<@{id}> is not a member of this server, so they cannot be added to a permit."
                )))
            }
            Err(e) => {
                tracing::warn!(?e, guild, "permit member check failed");
                return Err(ApiError::BadRequest(format!(
                    "could not check that <@{id}> is a member of this server, so the change was refused. Try again."
                )));
            }
        }
    }
    Ok(())
}

/// Q5 (owner decision 11-14): a role Discord hands out by itself (Onboarding, linked roles, server
/// subscriptions) cannot be a permit role, or Discord and Brim's permit sync fight over it. Checks the roles `new`
/// (a permits value) adds over `old`. @everyone and managed (bot, integration) roles are refused
/// too: Brim cannot give them, and a bot is listed as a member instead. A failed lookup refuses.
/// `config` holds the settings as they stand after the write: a role they give to members cannot
/// be added either, as the permit sync would take it back.
pub(crate) async fn permit_roles_ok(
    st: &AppState,
    guild: i64,
    new: &Value,
    old: &Value,
    config: &Value,
) -> Result<(), ApiError> {
    let roles = |v: &Value| -> Vec<String> {
        let custom = v["custom"].as_array().into_iter().flatten();
        let ids = custom.filter_map(|p| p["roles"].as_array()).flatten();
        ids.filter_map(|r| r.as_str().map(String::from)).collect()
    };
    let had = roles(old);
    let added: Vec<String> = roles(new)
        .into_iter()
        .filter(|r| !had.contains(r))
        .collect();
    if added.is_empty() {
        return Ok(());
    }
    // The checks below compare text, but the store reads "+1" or "01" as role 1.
    if let Some(r) = added.iter().find(|r| !plain_id(r)) {
        return Err(ApiError::BadRequest(format!("{r} is not a role id")));
    }
    if added.contains(&guild.to_string()) {
        return Err(ApiError::BadRequest(
            "@everyone cannot be a permit role: everyone holds it. Pick a role that only Brim hands out.".into(),
        ));
    }
    // A level role (Trusted Admin, Owner) on a permit would go to the permit's members.
    let levels: Vec<String> =
        sqlx::query_scalar("select role_id::text from level_roles where guild_id = $1")
            .bind(guild)
            .fetch_all(&st.db)
            .await?;
    if let Some(r) = added.iter().find(|r| levels.contains(r)) {
        return Err(ApiError::BadRequest(format!(
            "<@&{r}> cannot be a permit role: it is the Trusted Admin, Owner or Staff role, which Brim gives only to the people it belongs to."
        )));
    }
    for (section, what) in [
        ("antinuke", "the quarantine role"),
        ("lockdown", "a main role"),
        ("verification", "a verification role"),
    ] {
        let given = given_roles(section, &config[section]);
        if let Some(r) = added.iter().find(|r| given.contains(r)) {
            return Err(ApiError::BadRequest(format!(
                "<@&{r}> cannot be a permit role: it is {what}, which Brim gives to members. Brim takes a permit role from everyone the permit does not list."
            )));
        }
    }
    let managed = st.discord.managed_roles(guild).await.map_err(|e| {
        tracing::warn!(?e, guild, "permit role check failed");
        ApiError::BadRequest(
            "could not check that the permit roles are not bot or integration roles, so the change was refused. Try again.".into(),
        )
    })?;
    if let Some(r) = added.iter().find(|r| managed.contains(r)) {
        return Err(ApiError::BadRequest(format!(
            "<@&{r}> cannot be a permit role: it is a bot or integration role, which Brim cannot give. To give a bot a permit, add the bot as a member of the permit."
        )));
    }
    let bad = st.discord.unpermittable_roles(guild).await.map_err(|e| {
        tracing::warn!(?e, guild, "permit role check failed");
        ApiError::BadRequest(
            "could not check that the permit roles are not handed out by Discord itself (Onboarding, linked roles, subscriptions), so the change was refused. Try again.".into(),
        )
    })?;
    // Fresher than the bot's last read: every permit lookup skips these roles.
    for (source, onboarding) in [
        (permits::FROM_TAGS, false),
        (permits::FROM_ONBOARDING, true),
    ] {
        let ids: Vec<i64> = bad
            .iter()
            .filter(|(_, why)| (**why == crate::discord::ONBOARDING_WHY) == onboarding)
            .filter_map(|(r, _)| r.parse().ok())
            .collect();
        permits::set_unpermittable(&st.db, guild, source, &ids).await?;
    }
    match added.iter().find_map(|r| Some((r, bad.get(r)?))) {
        Some((r, why)) => Err(ApiError::BadRequest(format!(
            "<@&{r}> cannot be a permit role: {why}, so Brim cannot control this role. Pick a role that only Brim hands out."
        ))),
        None => Ok(()),
    }
}

/// The quarantine role the section adds (`roles::unfit`, the bot's rule too), and the main and
/// verification roles it adds: one Brim may not give would keep every new member out
/// (`give_role::unfit`). Ids already stored are left alone, as in [`check_ids`].
pub(crate) async fn check_held_roles(
    st: &AppState,
    guild: i64,
    section: &str,
    new: &Value,
    old: &Value,
) -> Result<(), ApiError> {
    let added = held_roles(section, new)
        .into_iter()
        .filter(|id| !held_roles(section, old).contains(id))
        .collect::<Vec<_>>();
    let old_given = given_roles(section, old);
    let mut given = given_roles(section, new);
    given.retain(|r| !old_given.contains(r));
    if !given.is_empty() {
        let levels = permits::level_roles(&st.db, guild).await?;
        let level = given.iter().find_map(|r| {
            levels
                .iter()
                .find(|(_, l)| l.to_string() == *r)
                .map(|(name, _)| (r, name))
        });
        if let Some((r, name)) = level {
            return Err(ApiError::BadRequest(format!(
                "<@&{r}> cannot be used here: it is the {} role. Brim gives it only to staff and takes it from everyone else",
                crate::staff_role::level_name(name)
            )));
        }
    }
    if section != "antinuke" {
        let given: Vec<u64> = given.iter().filter_map(|r| r.parse().ok()).collect();
        let (_, config) = store::current(&st.db, guild).await?;
        let no = crate::give_role::unfit(st, guild, &config, &given).await?;
        return match no.first() {
            Some((why, todo)) => Err(ApiError::BadRequest(format!("{why} {todo}"))),
            None => Ok(()),
        };
    }
    if added.is_empty() {
        return Ok(());
    }
    // The permit sync takes a permit role from everyone the permit does not list.
    let permit_roles = permits::permit_roles(&st.db, guild).await?;
    if let Some(id) = added
        .iter()
        .find(|id| permit_roles.iter().any(|r| r.to_string() == **id))
    {
        return Err(ApiError::BadRequest(format!(
            "<@&{id}> cannot be used here: it is a permit role"
        )));
    }
    let (roles, bot_pos) = crate::ops::roles_and_bot_pos(st, guild).await?;
    match roles
        .iter()
        .filter(|r| added.contains(&r.id))
        .find_map(|r| Some((&r.id, r.unfit(guild, bot_pos)?)))
    {
        Some((id, why)) => Err(ApiError::BadRequest(format!(
            "<@&{id}> cannot be used here: {why}"
        ))),
        None => Ok(()),
    }
}

/// The roles a section has Brim give to members: [`held_roles`] and the verification roles. A
/// level role (Staff, Trusted Admin, Owner) may not be one: `permit_sync` takes it back.
pub(crate) fn given_roles(section: &str, v: &Value) -> Vec<String> {
    let mut ids = held_roles(section, v);
    if section == "verification" {
        ids.extend(
            v["roles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(id_text),
        );
    }
    ids
}

/// An id as text: the bot also reads a JSON number as an id.
fn id_text(v: &Value) -> Option<String> {
    v.as_str()
        .map(String::from)
        .or_else(|| v.as_u64().map(|n| n.to_string()))
}

/// `antinuke.quarantine_role` and `lockdown.main_roles`.
fn held_roles(section: &str, v: &Value) -> Vec<String> {
    let ids = match section {
        "antinuke" => std::slice::from_ref(&v["quarantine_role"]),
        "lockdown" => v["main_roles"].as_array().map_or(&[][..], Vec::as_slice),
        _ => &[],
    };
    ids.iter().filter_map(id_text).collect()
}

/// The checks of a change to one section, for a save of the section and for the setup's one save:
/// the values, the bar of the change, the ids it names and the bar of the module it turns on. Puts
/// it into `config`; returns the values that were set to their default.
pub(crate) async fn section_into(
    st: &AppState,
    s: &Sess,
    guild: i64,
    section: &str,
    mut value: Value,
    config: &mut Value,
) -> Result<Vec<String>, ApiError> {
    if !value.is_object() {
        return Err(ApiError::BadRequest("section must be an object".into()));
    }
    let fixed = prepare_value(section, &mut value, &config[section])?;
    // Turning a protection off or making it weaker asks more than turning it on.
    let (min, step_up) = access::change_bar(section, &config[section], &value, config);
    require(st, s, guild, min, step_up).await?;
    section_ok(st, guild, section, &value, &config[section]).await?;
    let mut after = config.clone();
    after[section] = value.clone();
    crate::sections::channels_apart(&after, config)?;
    // Turning a part on (the wizard's recommended setup, a part switch, its page) turns its module
    // on too, so one switch shows what runs. That needs the module switch's bar as well.
    let module = brim_core::sections::module_to_turn_on(
        section,
        &config[section],
        &value,
        &config["modules"],
    );
    if let Some(m) = module {
        // Community on gives sticky roles back too, so it asks their bar when they are on.
        let mut mods = config["modules"].clone();
        mods[m] = json!(true);
        let (min, step_up) = access::change_bar("modules", &config["modules"], &mods, config);
        require(st, s, guild, min, step_up).await?;
        if !config["modules"].is_object() {
            config["modules"] = json!({});
        }
        config["modules"][m] = json!(true);
    }
    config[section] = value;
    Ok(fixed)
}

pub async fn put_section(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, section)): Path<(i64, String)>,
    Json(b): Json<Put>,
) -> Res {
    if !access::SECTIONS.contains(&section.as_str()) {
        return Err(ApiError::NotFound);
    }
    // Access first, so someone without it learns nothing about the section's shape.
    // The lowest bar of the section: the change itself is checked below (`access::change_bar`).
    let (min, step_up) = access::level_of_bar(brim_core::bars::lowest(&section));
    require(&st, &s, guild, min, step_up).await?;
    let (cur, mut config) = store::current(&st.db, guild).await?;
    // First: a page older than the stored config (the bot cleared a deleted channel since) holds
    // ids the stored config no longer has, and must reload, not be refused for them.
    if cur != b.expected_version {
        return Err(ApiError::Conflict(cur));
    }
    let stored = config.clone();
    let mut as_sent = stored.clone();
    as_sent[section.as_str()] = b.value.clone();
    let fixed = section_into(&st, &s, guild, &section, b.value, &mut config).await?;
    let web = matches!(section.as_str(), "verification" | "lockdown");
    if let Some(e) = brim_automod::join::web_mode_error(&config).filter(|_| web) {
        return Err(ApiError::BadRequest(e.into()));
    }
    // Turning Tickets or Temporary voice on is the whole setup: their channels are made here.
    let note = format!("{section} channels");
    let (held, touched) = crate::sections::module_channels_recorded(
        &st,
        guild,
        s.user_id,
        &note,
        b.expected_version,
        &stored,
        &mut config,
    )
    .await?;
    let saved = async {
        let mut tx = st.db.begin().await?;
        let version = store::commit(&mut tx, guild, b.expected_version, &config, s.user_id).await?;
        tx.commit().await?;
        Ok::<_, ApiError>(version)
    }
    .await;
    held.done().await;
    // Also after a failed save: the channels Brim made stay.
    crate::layout::record_own(&st, guild, s.user_id, &note, &touched).await;
    let version = saved?;
    log_by(
        &st,
        &s,
        guild,
        &config,
        Some(version),
        &if fixed.is_empty() {
            format!("changed `{section}`")
        } else {
            format!(
                "changed `{section}`; {} values not allowed were set to their default",
                fixed.len()
            )
        },
    )
    .await;
    // What is stored and was not sent (channels made here, a module turned on): the page takes it
    // in, or its next save puts the old values back.
    let changed: serde_json::Map<String, Value> = config
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, v)| as_sent[k.as_str()] != **v)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Ok(Json(
        json!({"version": version, "fixed": fixed, "changed": changed}),
    ))
}

/// Replaces EO/TA lists and custom permits; recorded as a config version so it can be rolled back.
pub async fn put_permits(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Put>,
) -> Res {
    let level = require(&st, &s, guild, Level::Admin, false).await?;
    let mut tx = st.db.begin().await?;
    let old = store::read_permits(&mut tx, guild).await?;
    // Removing Trusted Admins only takes power away, so it needs no 2FA step. Anything else does.
    if !only_removes_ta(&old, &b.value) {
        require(&st, &s, guild, Level::Admin, true).await?;
    }
    // Only owners may change who administers the bot, and only the server owner who owns it.
    if level < Level::Owner && old["ta"] != b.value["ta"] {
        return Err(ApiError::Forbidden("only owners can change the TA list"));
    }
    if old["eo"] != b.value["eo"] && !is_discord_owner(&st, &s, guild).await? {
        // While the bot has not processed an ownership change yet, the real owner may still
        // remove the previous owner's Extra Owners, never add one (S-h3 round 3).
        let had = old["eo"].as_array().cloned().unwrap_or_default();
        let only_removes = b.value["eo"]
            .as_array()
            .is_some_and(|n| n.iter().all(|u| had.contains(u)));
        if !(only_removes && owner_state(&st, &s, guild, true).await? == Some(false)) {
            return Err(ApiError::Forbidden(
                "only the server owner can change the Extra Owners list",
            ));
        }
    }
    users_only(
        &st,
        &json!({"permits": &b.value}),
        &json!({"permits": &old}),
    )
    .await?;
    let (_, config) = store::current(&st.db, guild).await?;
    permit_roles_ok(&st, guild, &b.value, &old, &config).await?;
    members_ok(&st, guild, &b.value, &old).await?;
    store::write_permits(&mut tx, guild, &b.value, s.user_id).await?;
    keep_exemptions(&mut tx, guild, level, &old).await?;
    let version = store::commit(&mut tx, guild, b.expected_version, &config, s.user_id).await?;
    tx.commit().await?;
    log_by(&st, &s, guild, &config, Some(version), "changed `permits`").await;
    Ok(Json(json!({"version": version})))
}

/// True when `new` only takes users off the Trusted Admin list and changes nothing else.
fn only_removes_ta(old: &Value, new: &Value) -> bool {
    let had = old["ta"].as_array().cloned().unwrap_or_default();
    let mut rest = new.clone();
    let Some(keep) = rest
        .get_mut("ta")
        .and_then(|t| t.as_array_mut())
        .map(std::mem::take)
    else {
        return false;
    };
    let mut was = old.clone();
    if let Some(t) = was.get_mut("ta") {
        *t = json!([]);
    }
    rest["ta"] = json!([]);
    keep.len() < had.len() && keep.iter().all(|u| had.contains(u)) && rest == was
}

/// Permits whose whitelist flags make their members whitelisted from anti-nuke, as (name, roles, flags, stats, members).
fn antinuke_exempt(p: &Value) -> Vec<Value> {
    fn sorted<'a>(v: &'a Value, keep: &dyn Fn(&str) -> bool) -> Vec<&'a str> {
        let mut v: Vec<&str> = v
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|s| keep(s))
            .collect();
        v.sort();
        v
    }
    let mut out: Vec<Value> = p["custom"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            // `quarantine` keeps members out of anti-nuke's quarantine: the same rule as the quarantine whitelist.
            let flags = sorted(&c["whitelist"], &|f| {
                f == "all" || f == "antinuke" || f == "quarantine" || f.starts_with("wl_")
            });
            // View Staff Activity shows what colleagues did, so trusted admins may not grant it either.
            let stats = sorted(&c["perms"], &|p| p == "mod_stats");
            (!flags.is_empty() || !stats.is_empty()).then(|| {
                json!([
                    c["name"],
                    sorted(&c["roles"], &|_| true),
                    flags,
                    stats,
                    sorted(&c["members"], &|_| true)
                ])
            })
        })
        .collect();
    out.sort_by_key(|v| v.to_string());
    out
}

/// Anti-nuke is Owner-only (write_bar), so below Owner the permits that exempt roles from it, or that
/// hold View Staff Activity, must stay as they were: no new flag, and no role or member added to or removed from them.
async fn keep_exemptions(
    tx: &mut sqlx::PgConnection,
    guild: i64,
    level: Level,
    before: &Value,
) -> Result<(), ApiError> {
    if level >= Level::Owner {
        return Ok(());
    }
    let after = store::read_permits(tx, guild).await?;
    if antinuke_exempt(before) != antinuke_exempt(&after) {
        return Err(ApiError::Forbidden(
            "only the server owner and Extra Owners can change the anti-nuke and quarantine whitelist flags, View Staff Activity, or the roles or members of permits that have them",
        ));
    }
    Ok(())
}

/// The settings versions, newest first, 50 a page.
pub async fn history(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Query(p): Query<crate::records::Page>,
) -> Res {
    let level = require(&st, &s, guild, Level::Viewer, false).await?;
    // Viewers do not see who on the staff changed what (the ids of Owners, Extra Owners and TAs).
    let hide = level <= Level::Viewer;
    // The change lines of each version. The row shows who and the version, so the Discord markup of the note is cut: the author mention, " -> config vN" (older rows), backticks, bold, and channel, role and member mentions (named by kind).
    type Row = (
        i32,
        i64,
        chrono::DateTime<chrono::Utc>,
        Option<String>,
        String,
    );
    let rows: Vec<Row> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select c.version, coalesce(c.changed_by, 0), c.created_at,
                    (select regexp_replace(regexp_replace(regexp_replace(regexp_replace(regexp_replace(regexp_replace(regexp_replace(
                              string_agg(a.text, '; ' order by a.id),
                              '(^|; )<@[0-9]+>( \\([0-9]+\\))? ', '\\1', 'g'),
                              ' \\(<@[0-9]+>\\)', '', 'g'), ' -> config v[0-9]+', '', 'g'),
                              '<#[0-9]+>', '#channel', 'g'), '<@&[0-9]+>', '@role', 'g'),
                              '<@[0-9]+>', '@member', 'g'), '`|\\*\\*', '', 'g') from dashboard_audit a
                      where a.guild_id = c.guild_id and a.config_version = c.version),
                    {VERSION_NAME}
               from guild_config c where c.guild_id = $1 order by c.version desc limit 50 offset $2",
    )))
    .bind(guild)
    .bind(crate::records::offset(p.page))
    .fetch_all(&st.db)
    .await?;
    Ok(Json(json!(rows
        .iter()
        .map(|(v, by, at, lines, name)| json!({
            "version": v,
            "name": name,
            "changed_by": if hide { "0".into() } else { by.to_string() },
            "at": at,
            "lines": if hide { None } else { lines.as_deref() },
        }))
        .collect::<Vec<_>>())))
}

/// The change lines that made no settings version (a feed, a backup, a rescue key), or one that is
/// not kept any more (the newest 200 are, `guild_config_cap`), 50 a page, kept 90 days. Viewers get none, as in [`history`]. With the versions, every change line of the server
/// is on the History page: an ordinary one shows nowhere else.
pub async fn history_actions(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Query(p): Query<crate::records::Page>,
) -> Res {
    if require(&st, &s, guild, Level::Viewer, false).await? <= Level::Viewer {
        return Ok(Json(json!([])));
    }
    let rows: Vec<(i64, i64, chrono::DateTime<chrono::Utc>, String)> = sqlx::query_as(
        "select a.id, a.user_id, a.at, a.text from dashboard_audit a
         where a.guild_id = $1 and not exists (select 1 from guild_config c
             where c.guild_id = a.guild_id and c.version = a.config_version)
         order by a.id desc limit 50 offset $2",
    )
    .bind(guild)
    .bind(crate::records::offset(p.page))
    .fetch_all(&st.db)
    .await?;
    // Names only: the page shows the lines without them too.
    let get = |p| {
        let st = &st;
        async move {
            let path = format!("/guilds/{guild}/{p}");
            st.discord.known(&path).await.unwrap_or_default()
        }
    };
    let (channels, roles) = tokio::join!(get("channels"), get("roles"));
    let bot = st.discord.bot_id().await.ok();
    Ok(Json(json!(rows
        .iter()
        .map(|(id, by, at, text)| {
            let brim = *by == 0 || bot.as_deref() == Some(by.to_string().as_str());
            json!({
                "id": id,
                // Null is Brim itself.
                "by": (!brim).then(|| by.to_string()),
                "at": at,
                "text": action_text(text, *by, &channels, &roles),
            })
        })
        .collect::<Vec<_>>())))
}

/// A change line as the History page shows it: without who made it (`by`, shown beside it) and
/// without Discord's marks, with channels and roles by name. A member stays `<@id>`: the page names
/// members.
fn action_text(text: &str, by: i64, channels: &Value, roles: &Value) -> String {
    let who = brim_core::people::person(by);
    let text = text.strip_prefix(&who).unwrap_or(text).trim_start();
    let name = |list: &Value, mark: &str, id: &str, what: &str| {
        let list = list.as_array().into_iter().flatten();
        let mut it = list.filter(|x| x["id"].as_str() == Some(id));
        let name = it.next().and_then(|x| x["name"].as_str());
        // Discord names the @everyone role with its mark.
        name.map_or_else(
            || format!("{what} {id}"),
            |n| format!("{mark}{}", n.trim_start_matches('@')),
        )
    };
    let (mut out, mut rest) = (String::new(), text);
    while let Some((before, tail)) = rest.split_once('<') {
        out.push_str(&before.replace('`', "").replace("**", ""));
        let mark = tail
            .split_once('>')
            .filter(|(m, _)| m.trim_start_matches(['#', '@', '&']).parse::<u64>().is_ok());
        let Some((mark, after)) = mark else {
            out.push('<');
            rest = tail;
            continue;
        };
        rest = after;
        if let Some(id) = mark.strip_prefix('#') {
            out.push_str(&name(channels, "#", id, "channel"));
        } else if let Some(id) = mark.strip_prefix("@&") {
            out.push_str(&name(roles, "@", id, "role"));
        } else {
            out.push_str(&format!("<{mark}>"));
            // `person` writes the id again behind the mention.
            let id = mark.trim_start_matches('@');
            rest = after.strip_prefix(&format!(" ({id})")).unwrap_or(after);
        }
    }
    out.push_str(&rest.replace('`', "").replace("**", ""));
    out
}

/// The newest reads of this server through the MCP server (AI clients), for its staff (owner decision 2026-11-17).
pub async fn mcp_reads(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Viewer, false).await?;
    let rows: Option<Value> = sqlx::query_scalar(
        "select jsonb_agg(jsonb_build_object('tool', tool, 'via', via, 'at', at) order by at desc, id desc)
         from (select * from mcp_reads where guild_id = $1 order by at desc, id desc limit 100) r",
    )
    .bind(guild)
    .fetch_one(&st.db)
    .await?;
    Ok(Json(rows.unwrap_or_else(|| json!([]))))
}

pub(crate) async fn version(st: &AppState, guild: i64, v: i32) -> Result<Value, ApiError> {
    sqlx::query_scalar("select config from guild_config where guild_id = $1 and version = $2")
        .bind(guild)
        .bind(v)
        .fetch_optional(&st.db)
        .await?
        .ok_or(ApiError::NotFound)
}

pub async fn diff_versions(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, from, to)): Path<(i64, i32, i32)>,
) -> Res {
    let level = require(&st, &s, guild, Level::Viewer, false).await?;
    let mut new = version(&st, guild, to).await?;
    // "Diff vs current" shows what a rollback changes, and a rollback compares with the live permits.
    if to == store::current(&st.db, guild).await?.0 {
        new["permits"] = store::read_permits(&mut *st.db.acquire().await?, guild).await?;
    }
    let mut old = version(&st, guild, from).await?;
    for c in [&mut old, &mut new] {
        hide_people(level, c);
    }
    Ok(Json(json!(diff::diff(&old, &new))))
}

#[derive(Deserialize)]
pub struct Rollback {
    expected_version: i32,
    /// The sections to roll back (`permits` too, when picked); the others stay as they are.
    /// Without it: every section but the permits.
    #[serde(default)]
    sections: Option<Vec<String>>,
}

/// A version names "0" where a data delete took out a person's id: no id, so the entry goes
/// (a list item, a map key, a field of an id).
fn drop_erased(v: &mut Value) {
    match v {
        Value::Object(o) => {
            o.retain(|k, x| k != "0" && !(x == "0" && (k == "id" || k.ends_with("_id"))));
            o.values_mut().for_each(drop_erased);
        }
        Value::Array(a) => {
            a.retain(|x| x != "0");
            a.iter_mut().for_each(drop_erased);
        }
        _ => {}
    }
}

/// Rolling back re-applies the chosen sections of an old snapshot as a new version, so history
/// stays append-only. The permits come back only when picked, and never with a person put back.
pub async fn rollback(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, v)): Path<(i64, i32)>,
    Json(b): Json<Rollback>,
) -> Res {
    // Config may hold sensitive sections and permits, so a rollback needs the same bar as editing them.
    let level = require(&st, &s, guild, Level::Admin, true).await?;
    let snapshot = version(&st, guild, v).await?;
    let (_, now) = store::current(&st.db, guild).await?;
    // What the rollback writes: this server's settings with the chosen sections of the snapshot.
    // A removed section never comes back; a section the snapshot lacks goes back to its defaults.
    let picked = |k: &str| match &b.sections {
        Some(c) => c.iter().any(|x| x == k),
        None => k != "permits",
    };
    let mut old = now.clone();
    for k in access::SECTIONS.iter().copied().chain(["permits"]) {
        if !picked(k) || REMOVED_SECTIONS.contains(&k) {
            continue;
        }
        match snapshot.get(k) {
            Some(x) => {
                old[k] = x.clone();
                drop_erased(&mut old[k]);
            }
            None => {
                old.as_object_mut().map(|o| o.remove(k));
            }
        }
    }
    let before_handover: bool = sqlx::query_scalar(
        "select exists(select 1 from owner_handovers h join guild_config c on c.guild_id = h.guild_id
           where h.guild_id = $1 and c.version = $2 and c.created_at < h.at)",
    )
    .bind(guild)
    .bind(v)
    .fetch_one(&st.db)
    .await?;
    let mut held = vec![];
    // The quarantine whitelist is paused like EO/TA and comes back only through Keep.
    let qw = |c: &Value| match &c["antinuke"]["quarantine_whitelist"] {
        Value::Null => json!([]),
        v => v.clone(),
    };
    if before_handover && old["antinuke"].is_object() && qw(&old) != qw(&now) {
        old["antinuke"]["quarantine_whitelist"] = qw(&now);
        held.push("the quarantine whitelist stays as it is".to_string());
    }
    // A part that goes back on turns its module on, as a save does.
    for k in access::SECTIONS {
        if let Some(m) =
            brim_core::sections::module_to_turn_on(k, &now[*k], &old[*k], &old["modules"])
        {
            old["modules"][m] = json!(true);
        }
    }
    if level < access::config_bar(&now, &old).0 {
        return Err(ApiError::Forbidden(
            "this rollback changes a section only owners can edit",
        ));
    }
    // The same step and checks as a save: an old version may hold a value the bot would now read
    // as off. A number out of range is pulled into it and reported, so a cleanup is not blocked.
    // A part that names a channel or role this server no longer has is refused by its name: the
    // dialog can leave that part out.
    let (mut clamped, mut fixed) = (vec![], vec![]);
    let changed: Vec<&str> = access::SECTIONS
        .iter()
        .copied()
        .filter(|k| old.get(*k).is_some_and(|v| *v != now[k]))
        .collect();
    for k in changed {
        clamped.extend(limits::clamp(k, &mut old[k], &now[k]));
        fixed.extend(prepare_value(k, &mut old[k], &now[k])?);
        section_ok(&st, guild, k, &old[k], &now[k])
            .await
            .map_err(|e| match e {
                ApiError::BadRequest(m) => ApiError::BadRequest(format!(
                    "{k}: {m}. Leave this part out of the rollback, or set it by hand"
                )),
                e => e,
            })?;
    }
    web_mode_ok(&old, &now)?;
    crate::sections::channels_apart(&old, &now)?;
    let cur = {
        let mut c = st.db.acquire().await?;
        store::read_permits(&mut c, guild).await?
    };
    if let Some(p) = old.get_mut("permits").filter(|_| picked("permits")) {
        store::keep_current_members(p, &cur);
    }
    if let Some(p) = old
        .get_mut("permits")
        .filter(|_| before_handover && picked("permits"))
    {
        held.extend(hold_back_permits(p, &cur));
    }
    users_only(
        &st,
        &old,
        &json!({"permits": &cur, "antinuke": &now["antinuke"]}),
    )
    .await?;
    if let Some(p) = old.get("permits").filter(|_| picked("permits")) {
        if level < Level::Owner && p["ta"] != cur["ta"] {
            return Err(ApiError::Forbidden("only owners can roll back the TA list"));
        }
        // The Staff role is left out: a rollback never changes it (`store::write_levels`).
        let roles = |v: &Value| {
            let mut v = v.clone();
            if let Some(o) = v.as_object_mut() {
                o.remove(permits::STAFF);
                // A version with only the Staff role is one with no level roles.
                if o.is_empty() {
                    return Value::Null;
                }
            }
            v
        };
        if level < Level::Owner
            && p["levels"].is_object()
            && roles(&p["levels"]) != roles(&cur["levels"])
        {
            return Err(ApiError::Forbidden(
                "only owners can roll back the Trusted Admin and Owner roles",
            ));
        }
        if p["eo"] != cur["eo"] && !is_discord_owner(&st, &s, guild).await? {
            return Err(ApiError::Forbidden(
                "only the server owner can roll back the Extra Owners list",
            ));
        }
        // A level role it brings back may not be a role Brim gives to members (`given_roles`).
        if p["levels"].is_object() && roles(&p["levels"]) != roles(&cur["levels"]) {
            let levels = p["levels"].as_object().into_iter().flatten();
            let ids: Vec<String> = levels.filter_map(|(_, v)| id_text(v)).collect();
            for k in ["antinuke", "lockdown", "verification"] {
                if let Some(r) = given_roles(k, &old[k])
                    .into_iter()
                    .find(|r| ids.contains(r))
                {
                    return Err(ApiError::BadRequest(format!(
                        "<@&{r}> was a Trusted Admin or Owner role in that version, and a setting gives it to members now. Pick another role there first"
                    )));
                }
            }
        }
        permit_roles_ok(&st, guild, p, &cur, &old).await?;
        permits_dry_run(&st, guild, s.user_id, level, p, &cur).await?;
    }
    // Turning Tickets or Temporary voice on or off makes or removes their channels, as a save of
    // the section does. After every refusal above and before the transaction below, so a refused
    // rollback makes no channel and no save waits while Discord answers.
    let (channels, touched) = crate::sections::module_channels_recorded(
        &st,
        guild,
        s.user_id,
        "settings rollback",
        b.expected_version,
        &now,
        &mut old,
    )
    .await?;
    let saved = async {
        let mut tx = st.db.begin().await?;
        let cur = store::read_permits(&mut tx, guild).await?;
        if let Some(p) = old.get_mut("permits").filter(|_| picked("permits")) {
            store::keep_current_members(p, &cur);
        }
        if let Some(p) = old.get("permits").filter(|_| picked("permits")) {
            store::write_permits(&mut tx, guild, p, s.user_id).await?;
            store::write_levels(&mut tx, guild, &p["levels"]).await?;
            keep_exemptions(&mut tx, guild, level, &cur).await?;
        }
        let version = store::commit(&mut tx, guild, b.expected_version, &old, s.user_id).await?;
        tx.commit().await?;
        Ok::<_, ApiError>(version)
    }
    .await;
    channels.done().await;
    crate::layout::record_own(&st, guild, s.user_id, "settings rollback", &touched).await;
    let version = saved?;
    log_change(
        &st,
        guild,
        s.user_id,
        &old,
        Some(version),
        format!(
            "{} rolled config back to v{v} -> v{version}{}{}",
            who(&s),
            match clamped.is_empty() {
                true => String::new(),
                false => format!(", moved into range: {}", clamped.join(", ")),
            },
            match held.is_empty() {
                true => String::new(),
                false => format!(", kept from the ownership change: {}", held.join(", ")),
            }
        ),
    )
    .await;
    Ok(Json(
        json!({"version": version, "clamped": clamped, "fixed": fixed, "held": held}),
    ))
}

/// Whether a permit is guarded (`permits::guarded`): an ownership change pauses its roles.
fn strong_permit(p: &Value) -> bool {
    let list = |k: &str| -> Vec<&str> {
        p[k].as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect()
    };
    brim_core::permits::guarded(&list("perms"), &list("whitelist"))
}

/// For a rollback to before the last ownership change: EO and TA stay as they are now, and no
/// role becomes guarded again, judged by the old version and the current one (R-h3 round 2), so
/// only Keep on Overview brings back what the change paused. Returns what was held.
fn hold_back_permits(p: &mut Value, cur: &Value) -> Vec<String> {
    let mut held = vec![];
    for (k, what) in [("eo", "Extra Owners"), ("ta", "Trusted Admins")] {
        if p[k] != cur[k] {
            p[k] = cur[k].clone();
            held.push(format!("{what} stay as they are"));
        }
    }
    let now = |name: &Value| {
        cur["custom"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|c| c["name"] == *name)
            .cloned()
    };
    for c in p["custom"].as_array_mut().into_iter().flatten() {
        if !strong_permit(c) {
            continue;
        }
        let name = c["name"].as_str().unwrap_or("?").to_string();
        match now(&c["name"]) {
            // Guarded now too: its current roles stay, the paused ones come back only through Keep.
            Some(n) if strong_permit(&n) => {
                if c["roles"] != n["roles"] {
                    c["roles"] = n["roles"].clone();
                    held.push(format!("the roles of the permit {name} stay as they are"));
                }
            }
            // Weak now: its roles stay, but without the old guarded perms and flags.
            Some(n) => {
                c["perms"] = n["perms"].clone();
                c["whitelist"] = n["whitelist"].clone();
                held.push(format!("the permit {name} keeps its current perms"));
            }
            None if c["roles"].as_array().is_some_and(|r| !r.is_empty()) => {
                c["roles"] = json!([]);
                held.push(format!("the permit {name} comes back without roles"));
            }
            None => {}
        }
    }
    held
}

/// Deletes everything stored for the server (PRIVACY.md); the bot keeps running on defaults.
pub async fn purge(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    body: axum::body::Bytes,
) -> Res {
    require(&st, &s, guild, Level::Owner, true).await?;
    if !is_discord_owner(&st, &s, guild).await? {
        return Err(ApiError::Forbidden(
            "only the server owner can delete the server's data",
        ));
    }
    // The browser checks the typed name too, but a direct call must not skip it (PRIVACY.md).
    let name = st.discord.guild_name(guild).await?.unwrap_or_default();
    // Read after the access checks, so a refused caller gets 403 whatever it sent.
    let b: Value = serde_json::from_slice(&body).unwrap_or_default();
    let typed = b["name"].as_str().unwrap_or_default().trim();
    if typed.is_empty() || typed != name.trim() {
        return Err(ApiError::BadRequest(
            "the typed name is not the server's name: type it exactly to delete the server's data"
                .into(),
        ));
    }
    // The purge would delete what a lock, panic mode, a nuke revert or a quarantine gives back.
    let held: bool = sqlx::query_scalar(
        "select exists(select 1 from quarantines where guild_id = $1 and not on_join)",
    )
    .bind(guild)
    .fetch_one(&st.db)
    .await?;
    // Any snapshot row counts, also one that is unlocking: it is the only record of what to restore.
    let locked: bool =
        sqlx::query_scalar("select exists(select 1 from lock_snapshots where guild_id = $1)")
            .bind(guild)
            .fetch_one(&st.db)
            .await?;
    if held || locked || crate::recovery::no_backup_now(&st.db, guild).await? {
        return Err(ApiError::BadRequest(
            "a lock, panic mode, anti-nuke revert or quarantine is running, and the purge would delete what it gives back: end it, release the quarantined members, then try again".into(),
        ));
    }
    // The person holds Brim's Manage Channels role until the end job has run.
    let editing: bool = sqlx::query_scalar(
        "select exists(select 1 from discord_edit where guild_id = $1 and state = 'on')
             or exists(select 1 from scheduled_jobs where guild_id = $1 and kind = $2)",
    )
    .bind(guild)
    .bind(brim_core::discord_edit::END_JOB)
    .fetch_one(&st.db)
    .await?;
    if editing {
        return Err(ApiError::BadRequest(
            "Edit in Discord is on, and the purge would delete the record of the role it gave: end it on the Channel Setup page, then try again".into(),
        ));
    }
    // Discord did not answer: a bot has the id of its application (but a very old one).
    let bot = st.discord.bot_id().await;
    let bot = bot.unwrap_or(st.discord.client_id.clone());
    let bot = bot.parse().unwrap_or_default();
    brim_core::db::purge_guild_in_use(&st.db, guild, bot).await?;
    // The bot rewrites `guild_owners` only on GuildCreate/GuildUpdate; without it the next owner
    // transfer looks like a first sight and skips the handover reset. The owner was just checked.
    sqlx::query(
        "insert into guild_owners (guild_id, owner_id) values ($1, $2) on conflict do nothing",
    )
    .bind(guild)
    .bind(s.user_id)
    .execute(&st.db)
    .await?;
    tracing::info!(
        guild,
        user = s.user_id,
        "server data purged from the dashboard"
    );
    Ok(Json(json!({})))
}

/// A Discord snowflake as the bot reads one: a `u64` of 10^16 and more. The parse also takes a
/// leading `+` and zeros, so `"+0123…"` is an id too.
fn is_id(v: &Value) -> bool {
    let n = match v {
        Value::String(s) => s.parse::<u64>().ok(),
        Value::Number(n) => n.as_u64(),
        _ => None,
    };
    n.is_some_and(|n| n >= 10u64.pow(16))
}

/// An id written as the bot writes it back: no sign, no leading zero. Ids are compared as text.
fn plain_id(s: &str) -> bool {
    s.parse::<u64>().is_ok_and(|n| n.to_string() == s)
}

/// Sections that no longer exist (the old Channel Setup, Ban Sync). An old export or version may
/// still carry them; an import and a rollback leave them out.
const REMOVED_SECTIONS: [&str; 2] = ["channel_profiles", "ban_sync"];

/// The one step a section takes before the checks that ask Discord (`section_ok`), in a save, an
/// import and a rollback: the keys only Brim sets stay as stored, a value the form could not have
/// made (a raw JSON edit) goes to its default, then the shape and range checks. Returns the lines
/// of the values it set to their default.
pub(crate) fn prepare_value(
    section: &str,
    v: &mut Value,
    now: &Value,
) -> Result<Vec<String>, ApiError> {
    keep_server_keys(section, v, now);
    let fixed = crate::schema::fix_values(section, v, now);
    validate(section, v, now)?;
    limits::check(section, v, now).map_err(ApiError::BadRequest)?;
    Ok(fixed)
}

/// Keys only Brim sets (the channels it made and deletes when the part goes off): a save, an
/// import and a rollback keep the stored ones.
fn keep_server_keys(section: &str, v: &mut Value, stored: &Value) {
    let keys: &[&str] = match section {
        "voice" => &["category", "made", "made_channel"],
        "tickets" => &["public_channel_id"],
        _ => &[],
    };
    for k in keys {
        match stored.get(*k) {
            Some(x) => v[*k] = x.clone(),
            None => {
                v.as_object_mut().map(|o| o.remove(*k));
            }
        }
    }
}

/// The checks of a section save that ask Discord or the database. A save and an import run them.
async fn section_ok(
    st: &AppState,
    guild: i64,
    section: &str,
    new: &Value,
    old: &Value,
) -> Result<(), ApiError> {
    if section == "commands" {
        commands_known(st, new, old).await?;
    }
    check_ids(st, guild, section, new, old).await?;
    check_held_roles(st, guild, section, new, old).await?;
    users_only(st, &json!({ section: new }), &json!({ section: old })).await
}

/// True when an id is anywhere in `v`: as a value, a list item or a map key.
fn holds_id(v: &Value) -> bool {
    match v {
        Value::Object(o) => o
            .iter()
            .any(|(k, x)| is_id(&Value::String(k.clone())) || holds_id(x)),
        Value::Array(a) => a.iter().any(holds_id),
        _ => is_id(v),
    }
}

/// Nothing set: a missing value, null, an empty text or an empty list.
fn unset(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        _ => false,
    }
}

/// The most ids an import names as cleared.
const MAX_CLEARED: usize = 100;

/// Takes the ids of the server a file came from out of `v` (they do not exist here). This server's
/// own stay (`now`, what is stored here): an id of the file is replaced by this server's value
/// at the same place, a list that holds ids by this server's list, and an id this server has where
/// the file sets nothing stays. So an import never clears this server's own channels and roles.
/// An id with nothing of this server's to take its place is dropped and recorded in `cleared`,
/// as `section.field`.
fn own_ids(v: &mut Value, now: &Value, path: &str, cleared: &mut Vec<String>) {
    // A hostile file cannot grow the list of names without end.
    if cleared.len() >= MAX_CLEARED {
        cleared.truncate(MAX_CLEARED);
    }
    match v {
        Value::Object(o) => {
            let mine = now.as_object();
            let own_keys = mine.is_some_and(|m| m.keys().any(|k| is_id(&Value::String(k.clone()))));
            o.retain(|k, x| {
                let p = format!("{path}.{}", k.chars().take(40).collect::<String>());
                let here = mine.and_then(|m| m.get(k)).filter(|y| !y.is_null());
                if is_id(&Value::String(k.clone())) {
                    if !own_keys {
                        cleared.push(p);
                    }
                    return false;
                }
                if is_id(x) {
                    return match here {
                        Some(y) => {
                            *x = y.clone();
                            true
                        }
                        None => {
                            cleared.push(p);
                            false
                        }
                    };
                }
                own_ids(x, here.unwrap_or(&Value::Null), &p, cleared);
                true
            });
            for (k, y) in mine.into_iter().flatten() {
                let id_key = is_id(&Value::String(k.clone()));
                if (id_key || holds_id(y)) && (id_key || unset(o.get(k))) {
                    o.insert(k.clone(), y.clone());
                }
            }
        }
        Value::Array(a) => {
            if !a.iter().any(holds_id) {
                return;
            }
            if now.is_array() {
                *v = now.clone();
                return;
            }
            let n = a.len();
            a.retain(|x| !is_id(x));
            if a.len() < n {
                cleared.push(path.into());
            }
            for (i, x) in a.iter_mut().enumerate() {
                own_ids(x, &Value::Null, &format!("{path}.{i}"), cleared);
            }
        }
        _ => {}
    }
}

/// `now` with the sections of an exported config copied over, minus the ids of the server it came
/// from (they do not exist here; this server's own stay, see [`own_ids`]). EO/TA stay as they are;
/// custom permits come over with this server's roles and members. A part the file turns on turns
/// its module on, as a save does. `chosen` lists the sections to take (None: all of them); the
/// others stay as they are.
fn import_config(
    file: &Value,
    now: &Value,
    chosen: Option<&[String]>,
) -> Result<(Value, Vec<String>, Vec<String>), ApiError> {
    // A file exported before the Community module reads in its shape.
    let moved = brim_core::sections::move_community(file);
    let file = moved
        .as_ref()
        .unwrap_or(file)
        .as_object()
        .ok_or_else(|| ApiError::BadRequest("this is not a Brim settings export".into()))?;
    let (mut new, mut cleared, mut fixed) = (now.clone(), vec![], vec![]);
    for (k, v) in file {
        // Removed sections; exports made before still carry them.
        if REMOVED_SECTIONS.contains(&k.as_str()) {
            continue;
        }
        if k != "permits" && !access::SECTIONS.contains(&k.as_str()) {
            return Err(ApiError::BadRequest(format!("unknown section `{k}`")));
        }
        if !v.is_object() {
            return Err(ApiError::BadRequest(format!("{k} must be an object")));
        }
        if chosen.is_some_and(|c| !c.contains(k)) {
            continue;
        }
        let mut v = v.clone();
        if k == "permits" {
            v["eo"] = now["permits"]["eo"].clone();
            v["ta"] = now["permits"]["ta"].clone();
            // Level roles are written only by Auto Setup and a rollback.
            match now["permits"].get("levels") {
                Some(l) => v["levels"] = l.clone(),
                None => {
                    if let Some(o) = v.as_object_mut() {
                        o.remove("levels");
                    }
                }
            }
            // A permit keeps this server's roles and members (never put back from a file); a
            // permit of this server that the file does not name stays as it is.
            let mine = now["permits"]["custom"]
                .as_array()
                .cloned()
                .unwrap_or_default();
            let mut list = v["custom"].as_array().cloned().unwrap_or_default();
            for (i, c) in list.iter_mut().enumerate() {
                let same = |m: &Value| {
                    m["name"].as_str().map(str::trim) == c["name"].as_str().map(str::trim)
                };
                let own = mine.iter().find(|m| same(m));
                own_ids(
                    c,
                    own.unwrap_or(&Value::Null),
                    &format!("permits.custom.{i}"),
                    &mut cleared,
                );
            }
            let named: Vec<Option<&str>> = list
                .iter()
                .map(|c| c["name"].as_str().map(str::trim))
                .collect();
            let rest: Vec<Value> = mine
                .into_iter()
                .filter(|m| !named.contains(&m["name"].as_str().map(str::trim)))
                .collect();
            list.extend(rest);
            v["custom"] = json!(list);
        } else {
            own_ids(&mut v, &now[k], k, &mut cleared);
            // An import never switches a cross-server feature on.
            if k == "raider_list" {
                v["enabled"] = json!(now[k]["enabled"] == true);
            }
            // A custom log type cannot exist without its channel.
            let custom = v.get_mut("custom").and_then(Value::as_array_mut);
            if let Some(custom) = custom.filter(|_| k == "logging") {
                let n = custom.len();
                custom.retain(|c| !c["channel"].is_null());
                if custom.len() < n {
                    cleared.retain(|p| !p.starts_with("logging.custom."));
                    cleared.push("logging.custom (log types without a channel removed)".into());
                }
            }
            // A create channel cannot exist without its channel: a file's ids that this server
            // has nothing to replace are dropped, so the cards would stay empty and the save
            // check would refuse the whole file.
            let creators = v.get_mut("creators").and_then(Value::as_array_mut);
            if let Some(list) = creators.filter(|_| k == "voice") {
                let n = list.len();
                list.retain(|c| c["channel"].as_str().is_some_and(|x| !x.is_empty()));
                if list.len() < n {
                    cleared.retain(|p| !p.starts_with("voice.creators."));
                    cleared
                        .push("voice.creators (create channels without a channel removed)".into());
                }
            }
            fixed.extend(prepare_value(k, &mut v, &now[k])?);
        }
        new[k] = v;
    }
    // A part the file turns on turns its module on, as a section save does.
    for k in access::SECTIONS {
        let on = brim_core::sections::module_to_turn_on(k, &now[*k], &new[*k], &new["modules"]);
        if let Some(m) = on {
            new["modules"][m] = json!(true);
        }
    }
    Ok((new, cleared, fixed))
}

/// Level and step-up an import needs: the bar of every change it makes, Admin + step-up for permits.
fn import_bar(new: &Value, now: &Value) -> (Level, bool) {
    let (min, step_up) = access::config_bar(now, new);
    if new.get("permits") != now.get("permits") {
        return (min.max(Level::Admin), true);
    }
    (min, step_up)
}

/// The bar of every section the file names and the import takes, as if each one changed.
fn named_bar(file: &Value, chosen: Option<&[String]>) -> (Level, bool) {
    let keys = file.as_object().into_iter().flat_map(|o| o.keys());
    keys.filter(|k| chosen.is_none_or(|c| c.contains(k)))
        .map(|k| match k.as_str() {
            "permits" => (Level::Admin, true),
            k if access::SECTIONS.contains(&k) => access::write_bar(k),
            _ => (Level::Editor, false),
        })
        .fold((Level::Editor, false), |a, b| (a.0.max(b.0), a.1 || b.1))
}

#[derive(Deserialize)]
pub struct Import {
    expected_version: i32,
    config: Value,
    #[serde(default)]
    apply: bool,
    /// The sections of the file to take; without it, all of them. `messages` is the file's saved
    /// messages (see `embeds::import_list`).
    #[serde(default)]
    sections: Option<Vec<String>>,
    #[serde(default)]
    messages: Option<Value>,
}

/// Copies another server's exported settings here; without `apply` it only previews the diff.
pub async fn import(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Import>,
) -> Res {
    // The floor first, so a file is never checked against a server the user cannot edit.
    require(&st, &s, guild, Level::Editor, false).await?;
    let (_, mut now) = store::current(&st.db, guild).await?;
    let mut read = st.db.begin().await?;
    now["permits"] = store::read_permits(&mut read, guild).await?;
    read.rollback().await?;
    let (mut new, cleared, fixed) = match import_config(&b.config, &now, b.sections.as_deref()) {
        Ok(r) => r,
        Err(e) => {
            // Access first: the error shows only to someone who may write what the file names.
            let (min, step_up) = named_bar(&b.config, b.sections.as_deref());
            require(&st, &s, guild, min, step_up).await?;
            return Err(e);
        }
    };
    store::keep_current_members(&mut new["permits"], &now["permits"]);
    let (min, step_up) = import_bar(&new, &now);
    let level = require(&st, &s, guild, min, step_up).await?;
    web_mode_ok(&new, &now)?;
    crate::sections::channels_apart(&new, &now)?;
    for k in access::SECTIONS
        .iter()
        .filter(|k| new.get(**k) != now.get(**k))
    {
        section_ok(&st, guild, k, &new[*k], &now[*k]).await?;
    }
    // The file's saved messages, when the file has them and they are picked.
    let messages = b.messages.as_ref().filter(|_| {
        b.sections
            .as_ref()
            .is_none_or(|c| c.iter().any(|x| x == "messages"))
    });
    if !b.apply {
        let made = match messages {
            Some(m) => Some(crate::embeds::import_list(&st, &s, guild, m, false).await?),
            None => None,
        };
        return Ok(Json(
            json!({"diff": diff::diff(&now, &new), "cleared": cleared, "fixed": fixed, "messages": made}),
        ));
    }
    // Only the messages: no new version of the settings.
    if new == now {
        let made = apply_messages(&st, &s, guild, messages).await;
        return Ok(Json(
            json!({"version": b.expected_version, "cleared": cleared, "fixed": fixed, "messages": made}),
        ));
    }
    let permits = new["permits"] != now["permits"];
    if permits {
        permit_roles_ok(&st, guild, &new["permits"], &now["permits"], &new).await?;
        permits_dry_run(
            &st,
            guild,
            s.user_id,
            level,
            &new["permits"],
            &now["permits"],
        )
        .await?;
    }
    // Turning Tickets or Temporary voice on makes their channels, as a save of the section does.
    // Before the config lock below: no save waits while Discord answers.
    let (held, touched) = crate::sections::module_channels_recorded(
        &st,
        guild,
        s.user_id,
        "settings import",
        b.expected_version,
        &now,
        &mut new,
    )
    .await?;
    let saved = async {
        let mut tx = st.db.begin().await?;
        if permits {
            store::write_permits(&mut tx, guild, &new["permits"], s.user_id).await?;
            keep_exemptions(&mut tx, guild, level, &now["permits"]).await?;
        }
        let version = store::commit(&mut tx, guild, b.expected_version, &new, s.user_id).await?;
        tx.commit().await?;
        Ok::<_, ApiError>(version)
    }
    .await;
    held.done().await;
    crate::layout::record_own(&st, guild, s.user_id, "settings import", &touched).await;
    let version = saved?;
    log_by(
        &st,
        &s,
        guild,
        &new,
        Some(version),
        &if fixed.is_empty() {
            "imported settings from another server".to_string()
        } else {
            format!("imported settings from another server; {} values not allowed were set to their default", fixed.len())
        },
    )
    .await;
    let made = apply_messages(&st, &s, guild, messages).await;
    Ok(Json(
        json!({"version": version, "cleared": cleared, "fixed": fixed, "messages": made}),
    ))
}

/// Writes the permits in a transaction that is rolled back: every refusal of the real write
/// (unknown permission, duplicate name, one role for two levels, the exemption rule) shows before
/// Brim makes or removes any channel.
async fn permits_dry_run(
    st: &AppState,
    guild: i64,
    user: i64,
    level: Level,
    p: &Value,
    cur: &Value,
) -> Result<(), ApiError> {
    let mut tx = st.db.begin().await?;
    let tried = async {
        store::write_permits(&mut tx, guild, p, user).await?;
        store::write_levels(&mut tx, guild, &p["levels"]).await?;
        keep_exemptions(&mut tx, guild, level, cur).await
    }
    .await;
    tx.rollback().await?;
    tried
}

/// Adds the file's saved messages after the settings are saved: a failure here is told in the
/// answer, never as a refusal of a change that is already made.
async fn apply_messages(
    st: &AppState,
    s: &Sess,
    guild: i64,
    list: Option<&Value>,
) -> Option<Value> {
    let list = list?;
    Some(
        match crate::embeds::import_list(st, s, guild, list, true).await {
            Ok(v) => v,
            Err(_) => {
                json!({"new": 0, "same": 0, "skipped": ["the custom messages could not be added"]})
            }
        },
    )
}

/// A Commands page save: settings only for commands the bot has, and an alias only when it is
/// no built-in command word (the bot runs the built-in one, so the alias would do nothing).
/// Entries stored as they are stay saveable. The bot holds the same rules when it reads.
async fn commands_known(st: &AppState, v: &Value, old: &Value) -> Result<(), ApiError> {
    let cat =
        sqlx::query_scalar::<_, Option<Value>>("select messages->'commands' from bot_previews")
            .fetch_optional(&st.db)
            .await?
            .flatten()
            .unwrap_or_default();
    let has =
        |list: &Value, word: &str| list.as_array().is_some_and(|l| l.iter().any(|x| x == word));
    for (name, c) in v.as_object().into_iter().flatten() {
        if *c == old[name] {
            continue;
        }
        let known = cat["commands"]
            .as_array()
            .is_some_and(|l| l.iter().any(|x| x["name"] == name.as_str()));
        if !known {
            return Err(ApiError::BadRequest(format!(
                "\"{name}\" is not a command Brim has published. If the bot was just updated, start it once and try again."
            )));
        }
        for a in c["aliases"].as_array().into_iter().flatten() {
            let a = a.as_str().unwrap_or("");
            if has(&cat["reserved"], a) {
                return Err(ApiError::BadRequest(format!(
                    "the alias \"{a}\" is already a Brim command word; pick another"
                )));
            }
        }
    }
    Ok(())
}

/// Sections the bot parses must deserialize into its types; the rest are stored as-is. `old` is
/// the stored section: an entry the bot skips is refused only when it is not stored as it is.
pub(crate) fn validate(section: &str, v: &Value, old: &Value) -> Result<(), ApiError> {
    // The bot skips an unknown entry; a save must still refuse it.
    if let Some(e) = brim_core::sections::unreadable_entry(section, v, old) {
        return Err(ApiError::BadRequest(format!(
            "{section}: unknown entry {e}"
        )));
    }
    if section == "voice" {
        brim_core::temp_voice::check(v).map_err(ApiError::BadRequest)?;
    }
    if section == "logging" {
        for (i, c) in v["custom"].as_array().into_iter().flatten().enumerate() {
            let n = i + 1;
            if c["channel"].is_null() {
                return Err(ApiError::BadRequest(format!(
                    "logging type {n} needs a channel"
                )));
            }
            if c["events"].as_array().is_none_or(Vec::is_empty) {
                return Err(ApiError::BadRequest(format!(
                    "logging type {n} needs at least one event"
                )));
            }
        }
    }
    if section == "automod" {
        // Discord's own domains can never be blacklisted (it would block every invite).
        const OWN: [&str; 7] = [
            "discord.com",
            "discord.gg",
            "discordapp.com",
            "discord.media",
            "discordapp.net",
            "discord.new",
            "discord.gift",
        ];
        for d in v["filters"]["blacklisted_domains"]
            .as_array()
            .into_iter()
            .flatten()
        {
            let d = d.as_str().unwrap_or("").trim().to_lowercase();
            if OWN.iter().any(|o| d == *o || d.ends_with(&format!(".{o}"))) {
                return Err(ApiError::BadRequest(format!("{d} cannot be blacklisted")));
            }
        }
        // A wrongly typed heat block is reported by the AutomodCfg parse below.
        let heat = serde_json::from_value(v["heat"].clone()).unwrap_or_default();
        heat_ok(&heat).map_err(|e| ApiError::BadRequest(e.into()))?;
    }
    if section == "tickets" {
        // A wrongly typed panel is refused by the TicketsCfg parse below.
        let panels: Vec<brim_core::sections::TicketPanel> =
            serde_json::from_value(v["panels"].clone()).unwrap_or_default();
        if let Some(e) = brim_core::sections::panels_problem(&panels) {
            return Err(ApiError::BadRequest(e));
        }
        // Discord's 4096 for the whole description: an emoji tag grows to about 50 characters.
        let room = |t: &str| t.chars().count() + 50 * t.matches("{e:").count();
        let lines: usize = panels
            .iter()
            .filter(|p| !p.description.is_empty())
            .map(|p| p.name.chars().count() + room(&p.description) + 8)
            .sum();
        // About 400 for the default text above them (Default messages, `ticket.panel`).
        if lines > 3600 {
            return Err(ApiError::BadRequest(
                "the panel message is too long for Discord: shorten the panel descriptions or their emoji tags".into(),
            ));
        }
        // Missing means the defaults, as the bot reads it.
        let types: Vec<String> = match v.get("types") {
            Some(t) => serde_json::from_value(t.clone()).unwrap_or_default(),
            None => brim_core::sections::TicketsCfg::default().types,
        };
        if let Some(e) =
            brim_core::sections::types_problem(&types, &panels, v["button_per_type"] == json!(true))
        {
            return Err(ApiError::BadRequest(e));
        }
        if v["auto_close_hours"].as_u64().is_some_and(|h| h > 24 * 30) {
            return Err(ApiError::BadRequest(
                "auto-close after at most 720 hours".into(),
            ));
        }
        // The bot's commands share the caps; only a new entry is refused.
        if let Some(e) = brim_core::sections::tickets_cap_problem(v, old) {
            return Err(ApiError::BadRequest(e));
        }
        let mut seen = std::collections::HashSet::new();
        for sn in v["snippets"].as_array().into_iter().flatten() {
            let (n, c) = (
                sn["name"].as_str().unwrap_or(""),
                sn["content"].as_str().unwrap_or(""),
            );
            let n_ok = (1..=100).contains(&n.chars().count()) && !n.contains(char::is_whitespace);
            if !n_ok || !(1..=1000).contains(&c.chars().count()) || !seen.insert(n) {
                return Err(ApiError::BadRequest(format!(
                    "snippet \"{n}\" needs a unique name of 1-100 characters without spaces and 1-1000 characters of content"
                )));
            }
        }
    }
    if section == "misc"
        && v["warn_actions"]
            .as_array()
            .is_some_and(|a| a.len() > MAX_WARN_ACTIONS)
    {
        return Err(ApiError::BadRequest(format!(
            "at most {MAX_WARN_ACTIONS} warn actions"
        )));
    }
    // Checks only a changed prefix, so a stored "tb " does not block saving the section.
    if section == "misc"
        && v["prefix"] != old["prefix"]
        && v["prefix"]
            .as_str()
            .is_some_and(|p| !brim_core::sections::prefix_ok(p))
    {
        return Err(ApiError::BadRequest(
            "the prefix must be 1-32 characters with no spaces".into(),
        ));
    }
    if section == "commands" {
        brim_core::cmdcfg::problem(v).map_err(ApiError::BadRequest)?;
    }
    if section == "retention" {
        if let Ok(r) = serde_json::from_value::<brim_core::sections::RetentionCfg>(v.clone()) {
            r.check().map_err(ApiError::BadRequest)?;
        }
    }
    let r = reads(section, v.clone());
    r.map_err(|e| ApiError::BadRequest(format!("invalid {section} config: {e}")))
}

/// Whether the bot's type for `section` reads `v`; one that fails runs on its defaults.
fn reads(section: &str, v: Value) -> Result<(), serde_json::Error> {
    as_bot_reads(section, v).map(drop)
}

/// `v` as the bot reads it for `section`, written out (`Debug`), so two documents compare by what
/// the bot does with them. A section without a type gives an empty text.
pub(crate) fn as_bot_reads(section: &str, v: Value) -> Result<String, serde_json::Error> {
    fn dbg<T: std::fmt::Debug>(t: T) -> String {
        format!("{t:?}")
    }
    use brim_core::sections::{
        AntinukeCfg, AppealsCfg, AutomodCfg, BackupsCfg, CatchCfg, LockdownCfg, MiscCfg, PanicCfg,
        RaiderListCfg, TicketsCfg, WhitelistCfg,
    };
    match section {
        "logging" => serde_json::from_value::<brim_logging::LogConfig>(v).map(dbg),
        "antinuke" => serde_json::from_value::<AntinukeCfg>(v).map(dbg),
        "automod" => serde_json::from_value::<AutomodCfg>(v).map(dbg),
        "joingate" => serde_json::from_value::<brim_automod::join::GateCfg>(v).map(dbg),
        "verification" => {
            serde_json::from_value::<brim_core::sections::VerificationCfg>(v).map(dbg)
        }
        "joinraid" => serde_json::from_value::<brim_automod::join::RaidCfg>(v).map(dbg),
        "backups" => serde_json::from_value::<BackupsCfg>(v).map(dbg),
        "panic" => serde_json::from_value::<PanicCfg>(v).map(dbg),
        "lockdown" => serde_json::from_value::<LockdownCfg>(v.clone())
            .and_then(|a| {
                serde_json::from_value::<brim_automod::lockdown::LockdownPrefs>(v).map(|b| (a, b))
            })
            .map(dbg),
        "discord_automod" => {
            serde_json::from_value::<brim_automod::discord_api::DiscordAutomodCfg>(v).map(dbg)
        }
        "misc" => serde_json::from_value::<MiscCfg>(v).map(dbg),
        "appeals" => serde_json::from_value::<AppealsCfg>(v).map(dbg),
        "tickets" => serde_json::from_value::<TicketsCfg>(v).map(dbg),
        "whitelist" => serde_json::from_value::<WhitelistCfg>(v).map(dbg),
        "catch" => serde_json::from_value::<CatchCfg>(v).map(dbg),
        "raider_list" => serde_json::from_value::<RaiderListCfg>(v).map(dbg),
        "giveaways" => serde_json::from_value::<brim_core::sections::GiveawaysCfg>(v).map(dbg),
        "reaction_roles" => {
            serde_json::from_value::<brim_core::sections::ReactionRolesCfg>(v).map(dbg)
        }
        "retention" => serde_json::from_value::<brim_core::sections::RetentionCfg>(v).map(dbg),
        "sticky_roles" => serde_json::from_value::<brim_core::sections::StickyRolesCfg>(v).map(dbg),
        "greetings" => serde_json::from_value::<brim_core::sections::GreetingsCfg>(v).map(dbg),
        "commands" => serde_json::from_value::<brim_core::cmdcfg::CommandsCfg>(v).map(dbg),
        "modules" => serde_json::from_value::<brim_core::sections::ModulesCfg>(v).map(dbg),
        "voice" => serde_json::from_value::<brim_core::temp_voice::VoiceCfg>(v).map(dbg),
        _ => Ok(String::new()),
    }
}

/// Sections in `config` that the bot cannot read and so runs on defaults (S-h3 6).
pub(crate) fn unread_sections(config: &Value) -> Vec<&'static str> {
    access::SECTIONS
        .iter()
        .copied()
        .filter(|k| {
            config
                .get(*k)
                .is_some_and(|v| !v.is_null() && reads(k, v.clone()).is_err())
        })
        .collect()
}

/// Web verification's rules, checked only when a whole-config write changes verification or lockdown.
fn web_mode_ok(new: &Value, now: &Value) -> Result<(), ApiError> {
    let web = ["verification", "lockdown"]
        .iter()
        .any(|k| new.get(*k) != now.get(*k));
    match brim_automod::join::web_mode_error(new).filter(|_| web) {
        Some(e) => Err(ApiError::BadRequest(e.into())),
        None => Ok(()),
    }
}

/// No negative heat weights. Max and decay have their ranges in `limits`.
fn heat_ok(h: &brim_automod::heat::HeatCfg) -> Result<(), &'static str> {
    let weights = serde_json::to_value(h).unwrap_or_default();
    if weights
        .as_object()
        .into_iter()
        .flatten()
        .any(|(_, w)| w.as_f64().is_some_and(|w| w < 0.0))
    {
        return Err("heat weights cannot be negative");
    }
    Ok(())
}

#[cfg(test)]
mod logging_validate_tests {
    use super::*;
    use serde_json::json;

    /// The change line names the person by the mention alone, never a name in front of it.
    #[test]
    fn change_line_names_who_and_the_version() {
        let s = Sess {
            id: String::new(),
            user_id: 7,
            username: "owner".into(),
            access_token: String::new(),
            stepped_up: false,
            step_up_guild: None,
            csrf: String::new(),
        };
        assert_eq!(by_line(&s, "ran x"), "<@7> (7) ran x");
    }

    /// S-h3 6: a section the bot cannot read is named, so Overview and the page show it.
    #[test]
    fn unread_sections_are_named() {
        let c =
            json!({"antinuke": {"enabled": "yes"}, "automod": {}, "logging": null, "permits": {}});
        assert_eq!(unread_sections(&c), ["antinuke"]);
        assert!(unread_sections(&json!({"antinuke": {"enabled": true}})).is_empty());
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres. Only a save also reaches the channel
    /// of the version before; other events go to the current channel alone.
    #[tokio::test]
    async fn change_log_goes_to_the_old_channel_only_for_the_save_that_moved_it() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_884_500_000 + std::process::id() as i64;
        let cfg = |ch: Option<&str>| json!({"logging": {"config_changes": ch, "fallback": "9"}});
        for (v, ch) in [(1, Some("11")), (2, Some("22")), (3, None)] {
            sqlx::query("insert into guild_config (guild_id, version, config) values ($1, $2, $3)")
                .bind(g)
                .bind(v)
                .bind(cfg(ch))
                .execute(&db)
                .await
                .unwrap();
        }
        let (moved, none) = (cfg(Some("22")), cfg(None));
        let at = |c, v, text| change_log_channels(&db, g, c, v, text);
        let save = "<@7> (7) changed `logging`";
        assert_eq!(at(&moved, Some(2), save).await, ["22", "11"], "moved");
        // Taking the channel away warns: the Brim logs channel hears of it, and the old channel.
        assert_eq!(at(&none, Some(3), save).await, ["9", "22"], "cleared");
        let feed = "<@7> (7) added the feed “x”";
        let backup = "<@7> (7) deleted backup #1";
        assert_eq!(
            at(&moved, None, backup).await,
            ["22"],
            "no save: current only"
        );
        assert_eq!(at(&none, None, backup).await, ["9"]);
        // An ordinary change is on the dashboard only, also with a channel picked.
        assert!(at(&moved, None, feed).await.is_empty());
        assert!(at(&none, None, feed).await.is_empty());
        // An ordinary save goes nowhere; one whose version cannot be read warns.
        sqlx::query("insert into guild_config (guild_id, version, config) values ($1, 4, $2)")
            .bind(g)
            .bind(json!({"logging": {"config_changes": null, "fallback": "9"}, "tickets": {"max": 3}}))
            .execute(&db)
            .await
            .unwrap();
        let tickets = "<@7> (7) changed `tickets`";
        assert!(at(&none, Some(4), tickets).await.is_empty());
        assert_eq!(at(&none, Some(8), tickets).await, ["9"]);
        sqlx::query("delete from guild_config where guild_id = $1")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
    }

    /// The first save of a server has no version before it, and a page saves its defaults filled in:
    /// neither makes an ordinary save warn.
    #[test]
    fn filled_defaults_are_no_warning() {
        use brim_core::change_log::{warns, Saved};
        for s in crate::schema::schema() {
            let name = s["name"].as_str().unwrap();
            if !access::SECTIONS.contains(&name) {
                continue;
            }
            let mut after = json!({ name: {} });
            for f in s["fields"].as_array().into_iter().flatten() {
                let own = f["section"].as_str().is_none_or(|x| x == name);
                let default = f.get("default").filter(|d| !d.is_null());
                let (Some(p), Some(d), true) = (f["path"].as_str(), default, own) else {
                    continue;
                };
                *p.split('.').fold(&mut after[name], |v, k| &mut v[k]) = d.clone();
            }
            let was = access::with_defaults(&json!({}), &after);
            let line = format!("<@7> (7) changed `{name}`");
            assert!(!warns(&line, Saved::Versions(&was, &after)), "{name}");
        }
    }

    /// Every settings section: a part or a module that goes off warns, and so does each change of a
    /// protection that is not only a switch going on.
    #[test]
    fn every_section_warns_when_it_goes_off() {
        use brim_core::change_log::{warns, Saved};
        let w = |s: &str, b: Value, a: Value| {
            let line = format!("<@7> (7) changed `{s}`");
            warns(&line, Saved::Versions(&json!({ s: b }), &json!({ s: a })))
        };
        let mut ordinary = vec![];
        for s in access::SECTIONS.iter().filter(|s| **s != "modules") {
            let (on, off) = (json!({"enabled": true}), json!({"enabled": false}));
            assert!(w(s, on.clone(), off.clone()), "{s} off");
            assert!(w(s, on.clone(), Value::Null), "{s} gone");
            assert!(!w(s, off, on.clone()), "{s} on");
            if !w(s, on.clone(), json!({"enabled": true, "x": 1})) {
                ordinary.push(*s);
            }
        }
        // A new section warns until its bar says that it is ordinary.
        assert_eq!(
            ordinary,
            ["wizard", "tickets", "appeals", "giveaways", "greetings"]
        );
        assert!(w("modules", json!({}), json!({"greetings": false})));
        assert!(!w("modules", json!({"greetings": false}), json!({})));
        assert!(w("a_new_section", json!({"enabled": true}), json!({})));
    }

    #[test]
    fn an_action_line_reads_without_discords_marks() {
        let channels = json!([{"id": "5", "name": "general"}]);
        let roles = json!([{"id": "6", "name": "VIP"}, {"id": "1", "name": "@everyone"}]);
        let line = |t: &str| action_text(t, 7, &channels, &roles);
        assert_eq!(
            line("<@7> (7) sent message **Hi** in <#5> for <@&6>, <@&1> and <@9> (9)"),
            "sent message Hi in #general for @VIP, @everyone and <@9>"
        );
        assert_eq!(
            line("<@8>, <@7> set `a` < 3 in <#50>"),
            "<@8>, <@7> set a < 3 in channel 50"
        );
        assert_eq!(line("<@7> (7) made “<x>” <"), "made “<x>” <");
    }

    #[test]
    fn verification_is_checked_with_the_bots_type() {
        // `channel` and `roles` are only in the bot's VerificationCfg; a bad one made the bot read it all as off.
        assert!(validate(
            "verification",
            &json!({"channel": "not an id"}),
            &Value::Null
        )
        .is_err());
        assert!(validate("verification", &json!({"roles": "6"}), &Value::Null).is_err());
        // A new spaced prefix is refused; one already stored does not block the save.
        let tb = json!({"prefix": "tb "});
        assert!(validate("misc", &tb, &Value::Null).is_err());
        assert!(validate("misc", &tb, &tb).is_ok());
        assert!(validate(
            "verification",
            &json!({"enabled": true, "channel": "5", "roles": ["6"]}),
            &Value::Null
        )
        .is_ok());
    }

    #[test]
    fn imports_put_new_numbers_outside_their_range_at_default() {
        let nuke = |n: i64| json!({"antinuke": {"limits": {"Ban": {"heat": n}}}});
        let (new, _, said) = import_config(&nuke(100), &json!({}), None).unwrap();
        assert_eq!(
            (new["antinuke"]["limits"]["Ban"]["heat"].clone(), said.len()),
            (json!(100), 0)
        );
        let (new, _, said) = import_config(&nuke(0), &json!({}), None).unwrap();
        assert_ne!(new["antinuke"]["limits"]["Ban"]["heat"], json!(0));
        assert_eq!(said.len(), 1);
        // An old 0 already saved here may come back unchanged.
        let (new, _, said) = import_config(&nuke(0), &nuke(0), None).unwrap();
        assert_eq!(
            (new["antinuke"]["limits"]["Ban"]["heat"].clone(), said.len()),
            (json!(0), 0)
        );
        // The range check stays as the backstop for a number the form has no field for.
        let age = json!({"joingate": {"min_age_override_ms": 4_999}});
        let r = import_config(&age, &json!({}), None);
        assert!(r.is_err() || !r.unwrap().2.is_empty());
        // Exports from before the Channel Setup rebuild still import; the old section is dropped.
        let old = json!({"channel_profiles": {"profiles": []}, "automod": {}});
        let (new, _, _) = import_config(&old, &json!({}), None).unwrap();
        assert!(new.get("channel_profiles").is_none());
        let old = json!({"ban_sync": {"enabled": true, "receive": "ban"}, "automod": {}});
        let (new, _, _) = import_config(&old, &json!({}), None).unwrap();
        assert!(new.get("ban_sync").is_none());
    }

    #[test]
    fn import_never_turns_raider_list_on() {
        let file = json!({"raider_list": {"enabled": true, "action": "kick"}});
        let (new, _, _) = import_config(&file, &json!({}), None).unwrap();
        assert_eq!(
            new["raider_list"],
            json!({"enabled": false, "action": "kick"})
        );
        let bad = json!({"raider_list": {"categories": ["nuke", "bad"]}});
        let (new, _, said) = import_config(&bad, &json!({}), None).unwrap();
        assert_eq!(said.len(), 1);
        assert!(!new["raider_list"]["categories"].to_string().contains("bad"));
        assert_eq!(import_bar(&new, &json!({})), (Level::Owner, true));
    }

    #[test]
    fn rollback_needs_the_bar_of_every_changed_section() {
        let now = json!({"automod": {"enabled": false}, "antinuke": {"enabled": true}, "permits": {"ta": []}});
        let mut old = now.clone();
        assert_eq!(access::config_bar(&now, &old), (Level::Editor, false));
        old["permits"] = json!({"ta": ["1"]});
        assert_eq!(
            access::config_bar(&now, &old),
            (Level::Editor, false),
            "permits are checked apart"
        );
        old["automod"]["enabled"] = json!(true);
        assert_eq!(access::config_bar(&now, &old), (Level::Editor, false));
        old.as_object_mut().unwrap().remove("antinuke");
        assert_eq!(
            access::config_bar(&now, &old),
            (Level::Owner, true),
            "a dropped section counts"
        );
    }

    /// The switches removed on 11-15 are still in saved configs and exports: they load, unused.
    #[test]
    fn an_old_config_with_removed_antinuke_switches_still_loads() {
        let old = json!({"enabled": true, "strict_mode": true, "strict_member_roles": true,
                         "monitor_channel_perms": true});
        assert!(validate("antinuke", &old, &json!({})).is_ok());
        assert!(import_config(&json!({ "antinuke": old }), &json!({}), None).is_ok());
    }

    #[test]
    fn main_roles_have_one_bar_for_every_writer() {
        for monitor in [false, true] {
            let now = json!({"lockdown": {"main_roles": ["1"]}, "antinuke": {"monitor_public_roles": monitor}});
            let mut new = now.clone();
            new["lockdown"]["main_roles"] = json!(["2"]);
            assert_eq!(access::config_bar(&now, &new), (Level::Admin, true));
            assert_eq!(import_bar(&new, &now), (Level::Admin, true));
        }
    }

    #[test]
    fn import_keeps_settings_and_clears_server_ids() {
        let (ch, ro, us) = (
            "123456789012345678",
            "223456789012345678",
            "323456789012345678",
        );
        let file = json!({
            "automod": {"enabled": true, "filters": {"blacklisted_domains": ["evil.example"]}},
            "logging": {"fallback": ch, "events": {"member_kick": ch}, "ignored_channels": [ch],
                "custom": [{"events": ["member_kick"], "channel": ch}]},
            "whitelist": {"users": [us], "roles": [ro], "webhooks": [us]},
            "tickets": {"enabled": true, "greeting": "Hi", "ping_roles": [ro], "log_channel": ch},
            "permits": {"eo": [us], "ta": [us], "custom": [{"name": "Mod", "rank": 2, "perms": ["ban"], "roles": [ro]}]},
        });
        let now = json!({"tickets": {"enabled": false}, "permits": {"eo": ["5"], "ta": [], "custom": []}});
        let (new, cleared, _) = import_config(&file, &now, None).unwrap();
        assert_eq!(new["automod"], file["automod"]);
        assert_eq!(
            new["logging"],
            json!({"events": {}, "ignored_channels": [], "custom": []})
        );
        assert_eq!(
            new["whitelist"],
            json!({"users": [], "roles": [], "webhooks": []})
        );
        assert_eq!(
            new["tickets"],
            json!({"enabled": true, "greeting": "Hi", "ping_roles": []})
        );
        assert_eq!(
            new["permits"],
            json!({"eo": ["5"], "ta": [], "custom": [{"name": "Mod", "rank": 2, "perms": ["ban"], "roles": []}]}),
            "EO/TA stay, permit roles are cleared"
        );
        for p in [
            "logging.fallback",
            "logging.events.member_kick",
            "logging.custom (log types without a channel removed)",
            "whitelist.users",
            "tickets.log_channel",
            "permits.custom.0.roles",
        ] {
            assert!(cleared.contains(&p.to_string()), "{p} in {cleared:?}");
        }
        assert!(!cleared.iter().any(|p| p.starts_with("permits.eo")));
        // Importing the result again changes nothing and clears nothing.
        let (again, cleared, _) = import_config(&new, &new, None).unwrap();
        assert_eq!((again, cleared.len()), (new, 0));
    }

    /// The import drops every id, so a create channel card comes over without its channel. The
    /// card is dropped and the preview says so; the save check does not refuse the whole file.
    #[test]
    fn import_drops_create_channel_cards_without_a_channel() {
        let file =
            json!({"voice": {"creators": [{"channel": "323456789012345678", "name": "Room"}]}});
        let (new, cleared, _) = import_config(&file, &json!({"voice": {}}), None).unwrap();
        assert_eq!(new["voice"]["creators"], json!([]));
        assert!(
            cleared.iter().any(|p| p.starts_with("voice.creators")),
            "{cleared:?}"
        );
    }

    /// The file's ids are dropped; this server's own Tickets and Voice channels stay, so turning
    /// the part on makes none twice.
    #[test]
    fn import_keeps_this_servers_ticket_and_voice_channels() {
        let file = json!({
            "tickets": {"enabled": true, "category": "323456789012345678", "log_channel": "323456789012345679"},
            "voice": {"enabled": true, "creators": [{"channel": "323456789012345670"}]},
        });
        let now = json!({
            "tickets": {"enabled": false, "category": "11", "log_channel": "12"},
            "voice": {"enabled": false, "creators": [{"channel": "13"}]},
        });
        let (new, _, _) = import_config(&file, &now, None).unwrap();
        assert_eq!(
            new["tickets"],
            json!({"enabled": true, "category": "11", "log_channel": "12"})
        );
        assert_eq!(new["voice"]["creators"], json!([{"channel": "13"}]));
        // A server without them gets none from the file.
        let (new, _, _) = import_config(&file, &json!({}), None).unwrap();
        assert_eq!(new["tickets"], json!({"enabled": true}));
        assert_eq!(new["voice"]["creators"], json!([]));
    }

    /// The bot reads "+<id>" and "000<id>" as ids too, and only Brim sets the channels it made.
    #[test]
    fn import_clears_ids_in_every_form_and_keeps_server_keys() {
        let id = "123456789012345678";
        let file = json!({
            "logging": {"fallback": format!("+{id}"), "ignored_channels": [format!("000{id}")]},
            "voice": {"enabled": false, "made": true, "category": format!("+{id}")},
            "permits": {"eo": [], "ta": [], "custom": [{"name": "All", "perms": [], "roles": [format!("+{id}")]}]},
        });
        let now = json!({"voice": {"enabled": false, "made": false}, "permits": {"eo": [], "ta": [], "custom": []}});
        let (new, _, _) = import_config(&file, &now, None).unwrap();
        assert!(!new.to_string().contains(id), "{new}");
        assert_eq!(new["voice"], now["voice"]);
        assert!(plain_id(id) && !plain_id(&format!("+{id}")) && !plain_id(&format!("0{id}")));
    }

    /// An import never clears this server's own channels, roles and permit members (owner decision
    /// 2026-12-09): where the file's id was another server's, this server's value stays, also where
    /// the file sets nothing.
    #[test]
    fn import_keeps_this_servers_own_ids() {
        let (a, b, c) = (
            "123456789012345678",
            "223456789012345678",
            "323456789012345678",
        );
        let (mine_a, mine_b) = ("423456789012345678", "523456789012345678");
        let now = json!({
            "logging": {"fallback": mine_a, "events": {"member_kick": mine_a},
                "ignored_channels": [mine_a, mine_b], "custom": [{"events": ["x"], "channel": mine_b}]},
            "whitelist": {"roles": [mine_b]},
            "modules": {"logging": true},
            "permits": {"eo": ["5"], "ta": [], "custom": [
                {"name": "Mod", "roles": [mine_a], "members": [mine_b]},
                {"name": "Only here", "roles": [mine_b], "members": []}]},
        });
        let file = json!({
            "logging": {"fallback": a, "events": {"member_kick": b, "member_ban": c},
                "ignored_channels": [a], "custom": [{"events": ["y"], "channel": c}]},
            "whitelist": {"roles": []},
            "permits": {"eo": [], "ta": [], "custom": [{"name": "Mod", "roles": [a], "members": [c]}]},
        });
        let (new, cleared, _) = import_config(&file, &now, None).unwrap();
        assert_eq!(new["logging"]["fallback"], json!(mine_a));
        assert_eq!(new["logging"]["events"], json!({"member_kick": mine_a}));
        assert_eq!(new["logging"]["ignored_channels"], json!([mine_a, mine_b]));
        assert_eq!(new["logging"]["custom"], now["logging"]["custom"]);
        assert_eq!(
            new["whitelist"]["roles"],
            json!([mine_b]),
            "an empty list sets nothing"
        );
        let mod_permit = &new["permits"]["custom"][0];
        assert_eq!(
            (&mod_permit["roles"], &mod_permit["members"]),
            (&json!([mine_a]), &json!([mine_b]))
        );
        assert_eq!(
            new["permits"]["custom"][1], now["permits"]["custom"][1],
            "a permit the file lacks stays"
        );
        // The only id with nothing of this server's to take its place is named.
        assert_eq!(cleared, vec!["logging.events.member_ban".to_string()]);
        // A file that leaves a whole part out keeps this server's ids of that part too.
        let (new, _, _) =
            import_config(&json!({"logging": {"enabled": true}}), &now, None).unwrap();
        assert_eq!(new["logging"]["fallback"], json!(mine_a));
        assert_eq!(new["logging"]["custom"], now["logging"]["custom"]);
        // Members are never put back: the file's list is cut to who holds the permit here.
        let (mut new, _, _) = import_config(&file, &now, None).unwrap();
        crate::store::keep_current_members(&mut new["permits"], &now["permits"]);
        assert_eq!(new["permits"]["custom"][0]["members"], json!([mine_b]));
    }

    /// A part the file turns on turns its module on, as a section save does; a Raider List that is
    /// on here stays on.
    #[test]
    fn import_turns_the_module_of_a_part_on_and_keeps_the_raider_list() {
        let now = json!({"modules": {"community": false}, "giveaways": {"enabled": false},
            "raider_list": {"enabled": true}});
        let file = json!({"giveaways": {"enabled": true}, "raider_list": {"enabled": false}});
        let (new, _, _) = import_config(&file, &now, None).unwrap();
        assert_eq!(new["modules"]["community"], json!(true));
        assert_eq!(new["raider_list"]["enabled"], json!(true));
    }

    /// A file exported before the Community module comes in its shape: sticky roles in their own
    /// section, and Messages off keeps giveaways off.
    #[test]
    fn an_old_file_comes_in_the_community_shape() {
        let file = json!({"modules": {"messages": false}, "misc": {"sticky_roles": true, "prefix": "!"},
            "giveaways": {"enabled": true}});
        let (new, _, _) = import_config(&file, &json!({}), None).unwrap();
        assert_eq!(new["sticky_roles"]["enabled"], json!(true));
        assert!(new["misc"].get("sticky_roles").is_none());
        assert_eq!(new["modules"]["community"], json!(true));
        assert_eq!(new["giveaways"]["enabled"], json!(false));
        // Giveaways already on here: the file does not turn them on, so Community stays off.
        let file = json!({"modules": {"messages": false}, "giveaways": {"enabled": true}});
        let now = json!({"giveaways": {"enabled": true}});
        let (new, _, _) = import_config(&file, &now, None).unwrap();
        assert_eq!(new["modules"]["community"], json!(false));
    }

    /// A hostile file with many id keys cannot grow the list of cleared names without end, and a
    /// trailing space in a permit name does not empty the permit.
    #[test]
    fn a_hostile_import_stays_small() {
        let mut keys = serde_json::Map::new();
        for i in 0..5000u64 {
            keys.insert(format!("{}{i}", 10u64.pow(16) + 1), json!(0));
        }
        let long = "k".repeat(20_000);
        let file = json!({"logging": {long: Value::Object(keys)}});
        let (_, cleared, _) = import_config(&file, &json!({}), None).unwrap();
        assert!(cleared.iter().all(|c| c.len() < 120), "short names");
        let mut p = json!({"custom": [{"name": "Mods ", "members": ["1"]}]});
        store::keep_current_members(
            &mut p,
            &json!({"custom": [{"name": "Mods", "members": ["1"]}]}),
        );
        assert_eq!(p["custom"][0]["members"], json!(["1"]));
    }

    /// A data delete leaves "0" where a person's id was: a rollback drops those entries.
    #[test]
    fn a_rollback_drops_the_zero_a_data_delete_left() {
        let mut v = json!({"whitelist": {"users": ["0", "42"], "map": {"0": 1, "7": 2}},
            "tickets": {"blocked": [{"user_id": "0", "why": "x"}], "greeting": "0"}});
        drop_erased(&mut v);
        assert_eq!(v["whitelist"]["users"], json!(["42"]));
        assert_eq!(v["whitelist"]["map"], json!({"7": 2}));
        assert_eq!(v["tickets"]["blocked"], json!([{"why": "x"}]));
        assert_eq!(
            v["tickets"]["greeting"],
            json!("0"),
            "a text that is no id stays"
        );
    }

    #[test]
    fn antinuke_exemptions_ignore_other_flags_and_order() {
        let a = json!({"custom": [{"name": "Mods", "roles": ["2", "1"], "whitelist": ["automod", "wl_ban"]}]});
        let b = json!({"custom": [{"name": "Mods", "roles": ["1", "2"], "whitelist": ["wl_ban"]}, {"name": "X", "roles": ["3"], "whitelist": ["words"]}]});
        assert_eq!(antinuke_exempt(&a), antinuke_exempt(&b));
        let c = json!({"custom": [{"name": "Mods", "roles": ["1", "2", "9"], "whitelist": ["wl_ban"]}]});
        assert_ne!(antinuke_exempt(&a), antinuke_exempt(&c));
        let d = json!({"custom": [{"name": "Mods", "roles": ["1", "2"], "whitelist": ["wl_ban", "all"]}]});
        assert_ne!(antinuke_exempt(&a), antinuke_exempt(&d));
        let stats =
            json!({"custom": [{"name": "S", "roles": ["4"], "perms": ["cases", "mod_stats"]}]});
        assert_ne!(
            antinuke_exempt(&json!({"custom": []})),
            antinuke_exempt(&stats)
        );
        let more = json!({"custom": [{"name": "S", "roles": ["4", "5"], "perms": ["mod_stats"]}]});
        assert_ne!(antinuke_exempt(&stats), antinuke_exempt(&more));
        let other =
            json!({"custom": [{"name": "S", "roles": ["4"], "perms": ["mod_stats", "ban"]}]});
        assert_eq!(antinuke_exempt(&stats), antinuke_exempt(&other));
        let q = json!({"custom": [{"name": "Mods", "roles": ["1", "2"], "whitelist": ["wl_ban", "quarantine"]}]});
        assert_ne!(
            antinuke_exempt(&a),
            antinuke_exempt(&q),
            "quarantine is guarded"
        );
    }

    #[test]
    fn import_needs_the_bar_of_every_changed_section() {
        let now = json!({"permits": {"eo": [], "ta": [], "custom": []}});
        let bar = |file| {
            let (new, _, _) = import_config(&file, &now, None).unwrap();
            import_bar(&new, &now)
        };
        assert_eq!(
            bar(json!({"automod": {"enabled": true}})),
            (Level::Editor, false)
        );
        assert_eq!(
            bar(json!({"whitelist": {"users": []}})),
            (Level::Admin, true)
        );
        assert_eq!(
            bar(json!({"antinuke": {"enabled": true}})),
            (Level::Owner, true)
        );
        assert_eq!(
            bar(json!({"permits": {"custom": [{"name": "Mod", "perms": []}]}})),
            (Level::Admin, true)
        );
        // An editor is refused anything above their level.
        assert!(Level::Editor < bar(json!({"misc": {}})).0);
    }

    #[test]
    fn a_section_switched_off_is_not_written() {
        let now = json!({"automod": {"enabled": false}, "logging": {"enabled": false},
            "permits": {"eo": ["1"], "ta": [], "custom": []}});
        let file = json!({"automod": {"enabled": true}, "logging": {"enabled": true},
            "permits": {"custom": [{"name": "Mod", "perms": []}]}});
        let pick = |c: &[&str]| {
            let c: Vec<String> = c.iter().map(|s| s.to_string()).collect();
            import_config(&file, &now, Some(&c)).unwrap().0
        };
        let new = pick(&["automod"]);
        assert_eq!(new["automod"]["enabled"], true);
        assert_eq!(new["logging"], now["logging"]);
        assert_eq!(new["permits"], now["permits"]);
        assert_eq!(pick(&[]), now);
        // The bar follows the chosen set only.
        assert_eq!(
            import_bar(&pick(&["automod"]), &now),
            (Level::Editor, false)
        );
        assert_eq!(import_bar(&pick(&["permits"]), &now), (Level::Admin, true));
        // A bad file is still refused, whatever is chosen.
        let bad = json!({"nope": {}});
        assert!(import_config(&bad, &now, Some(&["automod".to_string()])).is_err());
    }

    #[test]
    fn a_sensitive_section_in_the_chosen_set_needs_its_bar() {
        let now = json!({"permits": {"eo": [], "ta": [], "custom": []}});
        let file = json!({"automod": {"enabled": true}, "antinuke": {"enabled": true}});
        let bar = |c: &[&str]| {
            let c: Vec<String> = c.iter().map(|s| s.to_string()).collect();
            let (new, _, _) = import_config(&file, &now, Some(&c)).unwrap();
            import_bar(&new, &now)
        };
        assert_eq!(bar(&["automod"]), (Level::Editor, false));
        assert_eq!(bar(&["antinuke"]), (Level::Owner, true));
        assert_eq!(bar(&["automod", "antinuke"]), (Level::Owner, true));
    }

    #[test]
    fn a_page_import_cannot_write_another_section() {
        let now = json!({"automod": {"enabled": false}, "misc": {}, "permits": {"eo": [], "ta": [], "custom": []}});
        let whole = json!({"automod": {"enabled": true}, "misc": {"x": 1},
            "permits": {"custom": [{"name": "Mod", "perms": []}]}});
        let (new, _, _) = import_config(&whole, &now, Some(&["automod".to_string()])).unwrap();
        assert_eq!(new["automod"]["enabled"], true);
        assert_eq!(new["misc"], now["misc"]);
        assert_eq!(new["permits"], now["permits"]);
        assert_eq!(import_bar(&new, &now), (Level::Editor, false));
    }

    #[test]
    fn malformed_imports_are_refused() {
        let now = json!({});
        for file in [
            json!(null),
            json!("text"),
            json!([1]),
            json!({"nope": {}}),
            json!({"automod": 5}),
        ] {
            assert!(
                matches!(
                    import_config(&file, &now, None),
                    Err(ApiError::BadRequest(_))
                ),
                "{file}"
            );
        }
    }

    /// A bad file shows its error only to someone with the bar of what it names.
    #[test]
    fn a_bad_import_needs_the_bar_of_what_it_names() {
        let file = json!({"automod": {}, "antinuke": 5, "permits": {}});
        assert_eq!(named_bar(&file, None), (Level::Owner, true));
        let only = ["automod".to_string()];
        assert_eq!(named_bar(&file, Some(&only)), (Level::Editor, false));
        let perm = ["permits".to_string()];
        assert_eq!(named_bar(&file, Some(&perm)), (Level::Admin, true));
    }

    #[test]
    fn held_roles_are_the_quarantine_and_main_roles() {
        let v = json!({"quarantine_role": "5", "main_roles": ["6", "7"]});
        assert_eq!(held_roles("antinuke", &v), vec!["5"]);
        assert_eq!(held_roles("lockdown", &v), vec!["6", "7"]);
        assert!(held_roles("logging", &v).is_empty());
        assert!(held_roles("antinuke", &json!({})).is_empty());
    }

    #[test]
    fn foreign_ids_are_refused_unless_already_stored() {
        let (channels, roles) = (json!([{"id": "1"}]), json!([{"id": "5"}]));
        let check = |new, old| foreign_id("logging", &new, &old, &channels, &roles);
        assert_eq!(check(json!({"fallback": "1"}), json!({})), None);
        assert_eq!(check(json!({"fallback": "2"}), json!({})), Some("2".into()));
        assert_eq!(
            check(json!({"fallback": "2"}), json!({"fallback": "2"})),
            None
        );
        assert_eq!(
            check(json!({"fallback": "5"}), json!({})),
            Some("5".into()),
            "a role is not a channel"
        );
    }

    #[test]
    fn heat_bounds() {
        let heat = |h| validate("automod", &json!({"heat": h}), &Value::Null);
        assert!(heat(json!({})).is_ok());
        let ranged = |h| limits::check("automod", &json!({"heat": h}), &json!({}));
        assert!(ranged(json!({"max": 0})).is_err());
        assert!(ranged(json!({"decay_per_sec": 1})).is_err());
        assert!(ranged(json!({"decay_per_sec": 0})).is_err());
        assert!(ranged(json!({"decay_per_sec": -0.1})).is_err());
        assert!(heat(json!({"per_emoji": -1})).is_err());
    }

    #[test]
    fn discord_domains_cannot_be_blacklisted() {
        let bad = |d| {
            validate(
                "automod",
                &json!({"filters": {"blacklisted_domains": [d]}}),
                &Value::Null,
            )
        };
        assert!(bad("Discord.gg").is_err());
        assert!(bad("cdn.discordapp.com").is_err());
        assert!(bad("evil.example").is_ok());
    }

    #[test]
    fn custom_type_needs_channel_and_events() {
        let bad = |c| validate("logging", &json!({"custom": [c]}), &Value::Null).is_err();
        assert!(bad(json!({"events": ["member_kick"], "channel": null})));
        assert!(bad(json!({"events": [], "channel": "5"})));
        assert!(!bad(json!({"events": ["member_kick"], "channel": "5"})));
    }
}

/// Handler tests on a scratch Postgres (they return early without DATABASE_URL). Discord is never
/// called: the guild and member lookups are pre-filled in the memo, user 7 owns the server.
#[cfg(test)]
pub(crate) mod g3_handler_tests {
    use super::*;

    #[test]
    fn viewers_do_not_see_who_holds_a_permit() {
        let full = json!({"eo": ["1"], "ta": ["2"], "custom": [{"name": "Mods", "roles": ["9"], "members": ["3"]}]});
        let mut p = full.clone();
        hide_holders(Level::Editor, &mut p);
        assert_eq!(p, full);
        hide_holders(Level::Viewer, &mut p);
        assert_eq!(
            p,
            json!({"eo": [], "ta": [], "custom": [{"name": "Mods", "roles": ["9"], "members": []}]})
        );
    }
    use serde_json::json;
    use std::time::Instant;

    /// Tests run as threads of one process, and the server id is `base` plus the process id, so two
    /// tests with the same `base` share one server: a test that cleans up its rows deletes the
    /// other test's rows in the middle of its run. Each call needs a base of its own.
    #[test]
    fn every_test_server_has_its_own_base() {
        fn files(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    files(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let mut all = Vec::new();
        files(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut all,
        );
        let needle = ["setup", "(9_"].concat();
        let mut seen = std::collections::HashMap::<String, String>::new();
        let mut twice = Vec::new();
        for f in all {
            let text = std::fs::read_to_string(&f).unwrap();
            for part in text.split(needle.as_str()).skip(1) {
                let base = part.split(')').next().unwrap_or("").to_string();
                if !base.chars().all(|c| c.is_ascii_digit() || c == '_') {
                    continue;
                }
                let here = f.display().to_string();
                if let Some(first) = seen.insert(base.clone(), here.clone()) {
                    twice.push(format!("9_{base} in {first} and {here}"));
                }
            }
        }
        assert!(
            twice.is_empty(),
            "the same test server base is used twice: {twice:?}"
        );
    }

    /// A server Brim was just invited to answers "waiting" without a request to Discord until the bot
    /// has seen it. Then the owner may set it up, and a person with no level may not.
    #[tokio::test]
    async fn a_server_the_bot_has_not_seen_yet_waits() {
        let Some((st, s, g)) = setup(9_370_000_000).await else {
            return;
        };
        let run = |sql: &'static str| sqlx::query(sql).bind(g).execute(&st.db);
        let access = |s: &Sess| {
            let (st, s) = (st.clone(), s.clone());
            let q = Query(Look::default());
            async move { page_access(State(st), s, Path(g), q).await.unwrap().0 }
        };
        run("delete from guild_left where guild_id = $1")
            .await
            .unwrap();
        run("delete from guild_owners where guild_id = $1")
            .await
            .unwrap();
        let v = access(&s).await;
        assert_eq!((&v["waiting"], &v["level"]), (&json!(true), &json!("none")));
        // After a long wait the page asks Discord: Brim is there, so it is only offline.
        let q = Query(Look { look: true });
        let v = page_access(State(st.clone()), s.clone(), Path(g), q).await;
        assert_eq!(v.unwrap().0["offline"], true);
        assert!(matches!(
            get_config(State(st.clone()), s.clone(), Path(g)).await,
            Err(ApiError::NotFound)
        ));
        run("insert into guild_owners (guild_id, owner_id) values ($1, 7)")
            .await
            .unwrap();
        // Discord's "not found" from before the bot was there is not used again.
        let before = |k: &str| (format!("/guilds/{g}{k}"), (Instant::now(), None));
        let kept = [before("/members/7"), before("?with_counts=true")];
        st.discord.memo.lock().unwrap().extend(kept);
        let v = access(&s).await;
        assert!(
            v["waiting"].is_null() && v["pages"]["wizard"] == "full",
            "{v}"
        );
        let left = |st: &AppState| {
            let m = st.discord.memo.lock().unwrap();
            let ours = m.iter().filter(|(k, _)| k.contains(&g.to_string()));
            ours.filter(|(_, v)| v.1.is_none()).count()
        };
        assert_eq!(left(&st), 0);
        // Once: else a person who is not in the server asks Discord with every request.
        let kept = [before("/members/9")];
        st.discord.memo.lock().unwrap().extend(kept);
        access(&s).await;
        assert_eq!(left(&st), 1);
        st.discord.memo.lock().unwrap().insert(
            format!("/guilds/{g}"),
            (
                Instant::now() + std::time::Duration::from_secs(60),
                Some(json!({"owner_id": "7", "name": "T", "roles": []})),
            ),
        );
        let other = Sess {
            user_id: 8,
            ..s.clone()
        };
        st.discord.memo.lock().unwrap().insert(
            format!("/guilds/{g}/members/8"),
            (Instant::now(), Some(json!({"roles": []}))),
        );
        let v = access(&other).await;
        assert!(
            v["waiting"].is_null() && v["pages"]["wizard"] == "hidden",
            "{v}"
        );
        run("insert into guild_left (guild_id) values ($1)")
            .await
            .unwrap();
        assert_eq!(access(&s).await["waiting"], true, "Brim was removed");
        for sql in [
            "delete from guild_left where guild_id = $1",
            "delete from guild_owners where guild_id = $1",
        ] {
            run(sql).await.unwrap();
        }
    }

    pub(crate) async fn setup(base: i64) -> Option<(AppState, Sess, i64)> {
        let url = brim_core::db::test_url().ok()?;
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = base + std::process::id() as i64;
        let discord = crate::discord::Discord {
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            client_id: String::new(),
            client_secret: String::new(),
            bot_token: String::new(),
            redirect_uri: String::new(),
            api: "http://127.0.0.1:1".into(),
            memo: Default::default(),
            limits: Default::default(),
        };
        {
            let mut m = discord.memo.lock().unwrap();
            // Dated ahead, so the 2 s fresh owner read still hits it on a slow test run.
            m.insert(
                format!("/guilds/{g}"),
                (
                    Instant::now() + std::time::Duration::from_secs(60),
                    Some(json!({"owner_id": "7", "name": "T", "roles": []})),
                ),
            );
            m.insert(
                format!("/guilds/{g}/members/7"),
                (Instant::now(), Some(json!({"roles": []}))),
            );
        }
        let st = AppState {
            db,
            discord,
            secure: false,
            rate: Default::default(),
            ips: Default::default(),
            vpn_logged: Default::default(),
        };
        let s = Sess {
            id: String::new(),
            user_id: 7,
            username: "owner".into(),
            access_token: String::new(),
            stepped_up: true,
            step_up_guild: Some(g),
            csrf: String::new(),
        };
        Some((st, s, g))
    }

    /// A permit cannot take a role that a setting gives to members, and the quarantine role cannot
    /// be a permit role: the permit sync would take it from everyone the permit does not list.
    #[tokio::test]
    async fn a_permit_and_a_given_role_stay_apart() {
        let Some((st, s, g)) = setup(9_967_800_000).await else {
            return;
        };
        sqlx::query("insert into guild_config (guild_id, version, config) values ($1, 1, $2)")
            .bind(g)
            .bind(json!({"lockdown": {"main_roles": ["22"]}}))
            .execute(&st.db)
            .await
            .unwrap();
        let permit = json!({"name": "Mods", "perms": [], "roles": ["22"], "members": []});
        let value = json!({"eo": [], "ta": [], "custom": [permit]});
        let b = serde_json::from_value(json!({"expected_version": 1, "value": value})).unwrap();
        let e = put_permits(State(st.clone()), s, Path(g), Json(b)).await;
        assert!(
            matches!(&e, Err(ApiError::BadRequest(m)) if m.contains("main role")),
            "{e:?}"
        );
        sqlx::query(
            "with p as (insert into permits (guild_id, name) values ($1, 'Mods') returning id)
             insert into permit_roles (permit_id, guild_id, role_id) select id, $1, 23 from p",
        )
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
        let new = json!({"quarantine_role": "23"});
        let e = check_held_roles(&st, g, "antinuke", &new, &json!({})).await;
        assert!(
            matches!(&e, Err(ApiError::BadRequest(m)) if m.contains("permit role")),
            "{e:?}"
        );
        for q in [
            "delete from permits where guild_id = $1",
            "delete from guild_config where guild_id = $1",
        ] {
            sqlx::query(q).bind(g).execute(&st.db).await.unwrap();
        }
    }

    /// A change line is stored with no config-changes log channel set (security review).
    #[tokio::test]
    async fn change_lines_are_stored_without_a_log_channel() {
        let Some((st, s, g)) = setup(9_879_500_000).await else {
            return;
        };
        log_change(
            &st,
            g,
            s.user_id,
            &json!({}),
            Some(3),
            "owner did a thing".into(),
        )
        .await;
        let row: (i64, String, Option<i32>) = sqlx::query_as(
            "select user_id, text, config_version from dashboard_audit where guild_id = $1",
        )
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        assert_eq!(row, (7, "owner did a thing".into(), Some(3)));
        brim_core::db::purge_guild(&st.db, g).await.unwrap();
    }

    fn page(page: i64) -> Query<crate::records::Page> {
        Query(crate::records::Page { page })
    }

    /// An ordinary change shows on no other place than the History page, so every kept line and
    /// version has a page there.
    #[tokio::test]
    async fn every_history_line_has_a_page() {
        let Some((st, s, g)) = setup(9_879_530_000).await else {
            return;
        };
        sqlx::query("insert into dashboard_audit (guild_id, user_id, text) select $1, 7, 'line ' || n from generate_series(1, 230) n")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        sqlx::query("delete from guild_config where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        sqlx::query("insert into guild_config (guild_id, version, config) select $1, n, '{}' from generate_series(1, 230) n")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        // The newest 200 versions are kept: the line of version 5 is with the other changes then,
        // the line of version 230 is not.
        for v in [5, 230] {
            log_by(&st, &s, g, &json!({}), Some(v), "changed `tickets`").await;
        }
        for (p, lines, versions) in [(0, 50, 50), (3, 50, 50), (4, 31, 0)] {
            let Json(l) = history_actions(State(st.clone()), s.clone(), Path(g), page(p))
                .await
                .unwrap();
            assert_eq!(l.as_array().unwrap().len(), lines, "lines, page {p}");
            let Json(v) = history(State(st.clone()), s.clone(), Path(g), page(p))
                .await
                .unwrap();
            assert_eq!(v.as_array().unwrap().len(), versions, "versions, page {p}");
        }
        brim_core::db::purge_guild(&st.db, g).await.unwrap();
    }

    /// The History page shows the change line without Discord markup.
    #[tokio::test]
    async fn history_lines_have_no_mention_or_version_note() {
        let Some((st, s, g)) = setup(9_879_510_000).await else {
            return;
        };
        put_version(&st, g, 3, json!({})).await;
        log_by(
            &st,
            &s,
            g,
            &json!({}),
            Some(3),
            "set `a` in <#5> and <@&6> for <@7> **now**",
        )
        .await;
        let Json(v) = history(State(st.clone()), s.clone(), Path(g), page(0))
            .await
            .unwrap();
        assert_eq!(v[0]["lines"], "set a in #channel and @role for @member now");
        // A line that made no version is in the list of actions, with who, what and when.
        log_by(&st, &s, g, &json!({}), None, "deleted backup #3").await;
        let Json(v) = history_actions(State(st.clone()), s.clone(), Path(g), page(0))
            .await
            .unwrap();
        assert_eq!(v.as_array().unwrap().len(), 1, "{v}");
        assert_eq!(
            (&v[0]["by"], &v[0]["text"]),
            (&json!("7"), &json!("deleted backup #3"))
        );
        assert!(v[0]["at"].is_string());
        brim_core::db::purge_guild(&st.db, g).await.unwrap();
    }

    /// A version is named by its time to the second; a second version in the same second adds
    /// the microseconds, so the names of a server stay different.
    #[tokio::test]
    async fn versions_are_named_by_their_time() {
        let Some((st, _s, g)) = setup(9_879_520_000).await else {
            return;
        };
        for (v, at) in [
            (1, "2026-12-13 15:19:42.5"),
            (2, "2026-12-13 15:19:42.7"),
            (3, "2026-12-13 15:19:43"),
        ] {
            sqlx::query("insert into guild_config (guild_id, version, config, created_at) values ($1, $2, '{}', $3::timestamptz)")
                .bind(g)
                .bind(v)
                .bind(format!("{at}+00"))
                .execute(&st.db)
                .await
                .unwrap();
        }
        assert_eq!(
            version_name(&st.db, g, 1).await.unwrap(),
            "2026-12-13 15:19:42"
        );
        assert_eq!(
            version_name(&st.db, g, 2).await.unwrap(),
            "2026-12-13 15:19:42.700000"
        );
        assert_eq!(
            version_name(&st.db, g, 3).await.unwrap(),
            "2026-12-13 15:19:43"
        );
        assert_eq!(version_name(&st.db, g, 4).await, None);
        brim_core::db::purge_guild(&st.db, g).await.unwrap();
    }

    /// A Discord user lookup the handlers will find in the memo; any id not seeded fails to look up.
    pub(crate) fn seed_user(st: &AppState, id: i64, bot: bool) {
        let u = json!({"id": id.to_string(), "bot": bot});
        let mut m = st.discord.memo.lock().unwrap();
        m.insert(format!("/users/{id}"), (Instant::now(), Some(u)));
    }

    async fn put_version(st: &AppState, g: i64, v: i32, c: Value) {
        sqlx::query("insert into guild_config (guild_id, version, config) values ($1, $2, $3)")
            .bind(g)
            .bind(v)
            .bind(c)
            .execute(&st.db)
            .await
            .unwrap();
    }

    async fn cleanup(st: &AppState, g: i64) {
        for t in ["guild_config", "trusted_admins", "extra_owners"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "delete from {t} where guild_id = $1"
            )))
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        }
    }

    async fn tas(st: &AppState, g: i64) -> Vec<i64> {
        sqlx::query_scalar("select user_id from trusted_admins where guild_id = $1")
            .bind(g)
            .fetch_all(&st.db)
            .await
            .unwrap()
    }

    fn body<T: serde::de::DeserializeOwned>(v: Value) -> Json<T> {
        Json(serde_json::from_value(v).unwrap())
    }

    /// D65. TA 55 is removed in Discord, which (since the fix, see the bot's
    /// `trusted_admin_removal_is_a_config_version`) appends v3 with the live permits. A Permits
    /// page or History page still holding v2 cannot write 55 back.
    #[tokio::test]
    async fn stale_permits_save_and_rollback_do_not_bring_back_a_removed_ta() {
        let Some((st, s, g)) = setup(9_880_000_000).await else {
            return;
        };
        let with = |p: &str, ta: Value| json!({"misc": {"prefix": p}, "permits": {"eo": [], "ta": ta, "custom": []}});
        put_version(&st, g, 1, with("a!", json!(["55"]))).await;
        put_version(&st, g, 2, with("b!", json!(["55"]))).await;
        // The Discord removal as the bot now does it: row gone, v3 with the live permits.
        put_version(&st, g, 3, with("b!", json!([]))).await;
        seed_user(&st, 55, false);
        let stale = put_permits(
            State(st.clone()),
            s.clone(),
            Path(g),
            body(json!({"expected_version": 2, "value": {"eo": [], "ta": ["55"], "custom": []}})),
        )
        .await;
        assert!(matches!(stale, Err(ApiError::Conflict(3))), "{stale:?}");
        let back = rollback(
            State(st.clone()),
            s.clone(),
            Path((g, 1)),
            body(json!({"expected_version": 2, "sections": ["permits", "antinuke"]})),
        )
        .await;
        assert!(matches!(back, Err(ApiError::Conflict(3))), "{back:?}");
        assert!(tas(&st, g).await.is_empty(), "55 was written back");
        cleanup(&st, g).await;
    }

    /// A Tickets page loaded before the bot cleared a deleted category still holds that id. Saving
    /// it must answer "reload" (Conflict), never "is not a channel or role" (owner decision 2026-11-19).
    #[tokio::test]
    async fn stale_page_with_a_deleted_id_gets_a_conflict_not_a_refusal() {
        let Some((st, s, g)) = setup(9_884_000_000).await else {
            return;
        };
        put_version(
            &st,
            g,
            1,
            json!({"tickets": {"enabled": false, "category": "55"}}),
        )
        .await;
        // The bot clears the deleted category.
        put_version(
            &st,
            g,
            2,
            json!({"tickets": {"enabled": false, "category": null}}),
        )
        .await;
        let r = put_section(
            State(st.clone()),
            s.clone(),
            Path((g, "tickets".to_string())),
            body(json!({"expected_version": 1, "value": {"enabled": false, "category": "55"}})),
        )
        .await;
        assert!(matches!(r, Err(ApiError::Conflict(2))), "{r:?}");
        cleanup(&st, g).await;
    }

    /// The owner's server, 2026-12-13: a voice save with a new create channel failed with "Discord
    /// is limiting requests", because the id check read the channel list fresh and Discord said
    /// 429. The check now uses the list Brim already read, so the save goes through at once.
    #[tokio::test]
    async fn a_save_goes_through_when_discord_holds_the_channel_read_back() {
        use axum::response::IntoResponse;
        use std::sync::atomic::{AtomicU32, Ordering};
        let Some((mut st, s, g)) = setup(9_779_000_000).await else {
            return;
        };
        let reads = std::sync::Arc::new(AtomicU32::new(0));
        let r = reads.clone();
        let app = axum::Router::new()
            .route(
                &format!("/guilds/{g}/channels"),
                axum::routing::get(move || async move {
                    match r.fetch_add(1, Ordering::SeqCst) {
                        0 => Json(json!([{"id": "323456789012345678", "type": 2}])).into_response(),
                        _ => (
                            axum::http::StatusCode::TOO_MANY_REQUESTS,
                            [
                                ("retry-after", "40"),
                                ("x-ratelimit-scope", "user"),
                                ("x-ratelimit-bucket", "b"),
                                ("x-ratelimit-limit", "10"),
                                ("x-ratelimit-remaining", "0"),
                                ("x-ratelimit-reset-after", "40"),
                            ],
                        )
                            .into_response(),
                    }
                }),
            )
            .route(
                &format!("/guilds/{g}/roles"),
                axum::routing::get(|| async { Json(json!([])) }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        put_version(&st, g, 1, json!({"voice": {"enabled": false}})).await;
        let path = format!("/guilds/{g}/channels");
        // The page load read the list (the picker shows it).
        st.discord
            .call(reqwest::Method::GET, &path, None)
            .await
            .unwrap();
        // A write cleared the 2 s memo; Discord now answers 429 to the read.
        st.discord.memo.lock().unwrap().remove(&path);
        let at = Instant::now();
        let value = json!({"enabled": true, "creators": [{"channel": "323456789012345678"}]});
        let r = put_section(
            State(st.clone()),
            s.clone(),
            Path((g, "voice".to_string())),
            body(json!({"expected_version": 1, "value": value})),
        )
        .await;
        assert!(r.is_ok(), "{r:?}");
        assert!(at.elapsed() < std::time::Duration::from_secs(2), "no wait");
        assert_eq!(reads.load(Ordering::SeqCst), 2, "the 429 was answered");
        let (_, c) = store::current(&st.db, g).await.unwrap();
        assert_eq!(c["voice"]["creators"], value["creators"]);
        // An id that is in no list Brim has is still refused.
        let (v, _) = store::current(&st.db, g).await.unwrap();
        let other = json!({"enabled": true, "creators": [{"channel": "423456789012345678"}]});
        let r = put_section(
            State(st.clone()),
            s.clone(),
            Path((g, "voice".to_string())),
            body(json!({"expected_version": v, "value": other})),
        )
        .await;
        assert!(
            matches!(&r, Err(ApiError::BadRequest(e)) if e.contains("not a channel")),
            "{r:?}"
        );
        cleanup(&st, g).await;
    }

    /// The checks of a settings save read Discord only through `Discord::known`: a fresh read
    /// there fails the save when Discord holds the read back (pitfalls/discord/bulk-work-used-the-shared-bucket.md). `users_only`
    /// is the one exception: it checks ids Brim has never read, so nothing is known about them.
    #[test]
    fn save_checks_read_discord_only_through_known() {
        let body = |src: &'static str, f: &str| {
            let at = src
                .find(&format!("fn {f}("))
                .unwrap_or_else(|| panic!("no fn {f}"));
            let end = src[at..].find("\n}\n").map_or(src.len(), |e| at + e);
            &src[at..end]
        };
        let api = include_str!("api.rs");
        let ops = include_str!("ops.rs");
        let fresh = [
            ".call(",
            "get_json(",
            "memo_get(",
            "member_roles(",
            ".member(",
        ];
        let checks = [
            (api, "section_ok"),
            (api, "check_ids"),
            (api, "check_held_roles"),
            (ops, "roles_and_bot_pos"),
            (ops, "roles_and_mine"),
            (ops, "roles_of"),
        ];
        for (src, f) in checks {
            let b = body(src, f);
            for t in fresh {
                assert!(
                    !b.contains(t),
                    "{f} reads Discord fresh ({t}): use Discord::known"
                );
            }
        }
        // A new check in `section_ok` is one of the above, or this test must learn it.
        let ok = body(api, "section_ok");
        let calls: Vec<&str> = ok
            .split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .filter(|w| ok.contains(&format!("{w}(")) && api.contains(&format!("async fn {w}(")))
            .collect();
        for c in calls {
            assert!(
                [
                    "section_ok",
                    "commands_known",
                    "check_ids",
                    "check_held_roles",
                    "users_only"
                ]
                .contains(&c),
                "section_ok calls {c}: add it to this test's checks"
            );
        }
    }

    /// A Discord that makes channels and lists what it made, numbered from 900.
    async fn channel_mock(st: &mut AppState, g: i64) -> crate::Shared<String, Value> {
        use axum::routing::post;
        let made: crate::Shared<String, Value> = Default::default();
        let (m, seen) = (made.clone(), made.clone());
        let app = axum::Router::new()
            .route(
                &format!("/guilds/{g}"),
                axum::routing::get(|| async { Json(json!({"owner_id": "7", "name": "T", "roles": []})) }),
            )
            .route(
                &format!("/guilds/{g}/channels"),
                post(move |Json(v): Json<Value>| async move {
                    let mut l = m.lock().unwrap();
                    let id = format!("{}", 900 + l.len());
                    l.insert(id.clone(), v);
                    Json(json!({"id": id}))
                })
                .get(move || async move {
                    let l = seen.lock().unwrap();
                    let list: Vec<Value> = l.iter().map(|(id, v)| json!({"id": id, "type": v["type"], "parent_id": v["parent_id"], "name": v["name"]})).collect();
                    Json(json!(list))
                }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        made
    }

    /// The page holds what it sent: without what the server made or switched on, its next save
    /// stores the old values over them and makes the channels again.
    #[tokio::test]
    async fn a_save_answers_what_it_stored_that_the_page_did_not_send() {
        let Some((mut st, s, g)) = setup(9_780_500_000).await else {
            return;
        };
        let made = channel_mock(&mut st, g).await;
        let off = json!({"voice": {"enabled": false}, "modules": {"community": false}});
        put_version(&st, g, 1, off).await;
        let save = |v: i64, value: Value| {
            let body = body(json!({"expected_version": v, "value": value}));
            put_section(
                State(st.clone()),
                s.clone(),
                Path((g, "voice".to_string())),
                body,
            )
        };
        let Json(r) = save(1, json!({"enabled": true})).await.unwrap();
        let (_, c) = store::current(&st.db, g).await.unwrap();
        assert_eq!(
            r["changed"],
            json!({"voice": c["voice"], "modules": c["modules"]})
        );
        assert_eq!(
            r["changed"]["voice"]["creators"],
            json!([{"channel": "901"}])
        );
        assert_eq!(r["changed"]["modules"]["community"], true);
        // Stored as sent: nothing to read back.
        let version = r["version"].as_i64().unwrap();
        let Json(r) = save(version, c["voice"].clone()).await.unwrap();
        assert_eq!(r["changed"], json!({}));
        assert_eq!(made.lock().unwrap().len(), 2);
        cleanup(&st, g).await;
    }

    /// An import that turns Temporary voice on makes its channels as the switch does, and makes
    /// none while Brim protects the server. The locks are free again after each answer.
    #[tokio::test]
    async fn an_import_turning_voice_on_makes_its_channels_unless_protecting() {
        let Some((mut st, s, g)) = setup(9_776_000_000).await else {
            return;
        };
        let made = channel_mock(&mut st, g).await;
        put_version(&st, g, 1, json!({"voice": {"enabled": false}})).await;
        let file =
            json!({"voice": {"enabled": true, "creators": [{"channel": "323456789012345678"}]}});
        let go = |v: i32| body(json!({"expected_version": v, "config": file, "apply": true}));
        // A lockdown: refused, nothing made, nothing saved.
        sqlx::query(
            "insert into lock_snapshots (guild_id, kind, snapshot) values ($1, 'test', '{}')",
        )
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
        let r = import(State(st.clone()), s.clone(), Path(g), go(1)).await;
        assert!(
            matches!(&r, Err(ApiError::BadRequest(e)) if e.contains("protecting")),
            "{r:?}"
        );
        assert!(made.lock().unwrap().is_empty());
        sqlx::query("delete from lock_snapshots where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        // Safe again: the Voice category and one create channel in it.
        let _ = import(State(st.clone()), s.clone(), Path(g), go(1))
            .await
            .unwrap();
        let (_, c) = store::current(&st.db, g).await.unwrap();
        assert_eq!(c["voice"]["enabled"], true);
        assert_eq!(c["voice"]["made"], true);
        assert_eq!(c["voice"]["category"], "900");
        assert_eq!(c["voice"]["creators"], json!([{"channel": "901"}]));
        assert_eq!(made.lock().unwrap()["901"]["parent_id"], "900");
        // The same file again: this server's create channel stays, nothing is made twice.
        let (v, _) = store::current(&st.db, g).await.unwrap();
        let _ = import(State(st.clone()), s.clone(), Path(g), go(v))
            .await
            .unwrap();
        assert_eq!(made.lock().unwrap().len(), 2);
        let (_, c) = store::current(&st.db, g).await.unwrap();
        assert_eq!(c["voice"]["creators"], json!([{"channel": "901"}]));
        // The setup and draft locks were ended with the answer.
        let free: bool = sqlx::query_scalar(
            "select pg_try_advisory_lock(hashtextextended('voice_setup:' || $1, 0))
                and pg_try_advisory_lock(hashtextextended('channel_drafts:' || $1, 0))",
        )
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        assert!(free);
        sqlx::query("select pg_advisory_unlock_all()")
            .execute(&st.db)
            .await
            .unwrap();
        cleanup(&st, g).await;
    }

    /// A rollback that makes channels takes them into the saved layout, as a save does.
    #[tokio::test]
    async fn a_rollback_takes_its_channels_into_the_saved_layout() {
        let Some((mut st, s, g)) = setup(9_776_050_000).await else {
            return;
        };
        let made: crate::Shared<String, Value> = Default::default();
        let seen = made.clone();
        let app = axum::Router::new().fallback(
            move |m: axum::http::Method, uri: axum::http::Uri, b: String| {
                let made = seen.clone();
                async move {
                    let path = uri.path().to_string();
                    let mut l = made.lock().unwrap();
                    if m == axum::http::Method::POST && path.ends_with("/channels") {
                        let mut v: Value = serde_json::from_str(&b).unwrap();
                        let id = format!("{}", 900 + l.len());
                        v["id"] = json!(id);
                        l.insert(id, v.clone());
                        return Json(v);
                    }
                    Json(match path.rsplit('/').next() {
                        Some("channels") => json!(l.values().collect::<Vec<_>>()),
                        Some("roles") => json!([]),
                        Some("@me") => json!({"id": "1"}),
                        _ if path.contains("/members/") => json!({"roles": []}),
                        _ => {
                            json!({"id": g.to_string(), "owner_id": "7", "name": "T", "roles": []})
                        }
                    })
                }
            },
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        sqlx::query(
            "insert into server_layouts (guild_id, version, image, source, created_by)
             values ($1, 1, $2, 'capture', 7)",
        )
        .bind(g)
        .bind(sqlx::types::Json(brim_antinuke::Image::default()))
        .execute(&st.db)
        .await
        .unwrap();
        put_version(&st, g, 1, json!({"voice": {"enabled": true}})).await;
        put_version(&st, g, 2, json!({"voice": {"enabled": false}})).await;
        let b = json!({"expected_version": 2, "sections": ["voice"]});
        let _ = rollback(State(st.clone()), s.clone(), Path((g, 1)), body(b))
            .await
            .unwrap();
        assert_eq!(made.lock().unwrap().len(), 2);
        let saved: sqlx::types::Json<brim_antinuke::Image> = sqlx::query_scalar(
            "select image from server_layouts where guild_id = $1 order by version desc limit 1",
        )
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        assert_eq!(saved.0.channels.len(), 2, "{:?}", saved.0.channels);
        sqlx::query("delete from server_layouts where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        cleanup(&st, g).await;
    }

    /// The switch takes the same path: during a raid, turning Tickets on makes no channels and
    /// saves nothing.
    #[tokio::test]
    async fn tickets_go_on_with_no_channels_made_during_a_raid() {
        let Some((st, s, g)) = setup(9_776_100_000).await else {
            return;
        };
        put_version(&st, g, 1, json!({"tickets": {"enabled": false}})).await;
        // A raid runs: the bot's pending report job holds its end time.
        sqlx::query(
            "insert into scheduled_jobs (guild_id, kind, payload, run_at)
             values ($1, 'raid_end', jsonb_build_object('until_ms', 9e15::bigint), now() + interval '1 hour')",
        )
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
        let r = put_section(
            State(st.clone()),
            s.clone(),
            Path((g, "tickets".to_string())),
            body(json!({"expected_version": 1, "value": {"enabled": true}})),
        )
        .await;
        assert!(
            matches!(&r, Err(ApiError::BadRequest(e)) if e.contains("a raid is on")),
            "{r:?}"
        );
        assert_eq!(store::current(&st.db, g).await.unwrap().0, 1);
        sqlx::query("delete from scheduled_jobs where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        cleanup(&st, g).await;
    }

    /// The verification channel and the quarantine channel stay two channels, from both sides.
    #[tokio::test]
    async fn the_verification_and_quarantine_channel_stay_apart() {
        let Some((mut st, s, g)) = setup(9_779_500_000).await else {
            return;
        };
        const CH: &str = "323456789012345678";
        let app = axum::Router::new()
            .route(
                &format!("/guilds/{g}/channels"),
                axum::routing::get(|| async { Json(json!([{"id": CH, "type": 0}])) }),
            )
            .route(
                &format!("/guilds/{g}/roles"),
                axum::routing::get(|| async { Json(json!([])) }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        for (v, stored, section, value) in [
            (
                1,
                json!({"antinuke": {"quarantine_channel": CH}}),
                "verification",
                json!({"channel": CH}),
            ),
            (
                2,
                json!({"verification": {"channel": CH}}),
                "antinuke",
                json!({"quarantine_channel": CH}),
            ),
        ] {
            put_version(&st, g, v, stored).await;
            let r = put_section(
                State(st.clone()),
                s.clone(),
                Path((g, section.to_string())),
                body(json!({"expected_version": v, "value": value})),
            )
            .await;
            assert!(
                matches!(&r, Err(ApiError::BadRequest(e)) if e.contains("cannot be the quarantine channel")),
                "{section}: {r:?}"
            );
        }
        cleanup(&st, g).await;
    }

    /// Turning a part on while its module is off turns the module on in the same version, and
    /// needs the module switch's bar (2FA step-up) as well as the part's own.
    #[tokio::test]
    async fn a_part_turned_on_turns_its_module_on() {
        let Some((st, s, g)) = setup(9_878_500_000).await else {
            return;
        };
        put_version(
            &st,
            g,
            1,
            json!({"modules": {"server_joins": false, "logging": false}}),
        )
        .await;
        let on = || body(json!({"expected_version": 1, "value": {"enabled": true}}));
        let mut no_2fa = s.clone();
        no_2fa.stepped_up = false;
        let r = put_section(
            State(st.clone()),
            no_2fa,
            Path((g, "joingate".to_string())),
            on(),
        )
        .await;
        assert!(r.is_err(), "turned Server Joins on without the 2FA step-up");
        let _ = put_section(
            State(st.clone()),
            s.clone(),
            Path((g, "joingate".to_string())),
            on(),
        )
        .await
        .unwrap();
        let (_, c) = store::current(&st.db, g).await.unwrap();
        assert_eq!(
            c["modules"],
            json!({"server_joins": true, "logging": false})
        );
        assert_eq!(c["joingate"]["enabled"], true);
        cleanup(&st, g).await;
    }

    /// D65 History. "Diff vs current" compares with the live permit tables, so a table change
    /// the newest version's copy does not hold (TA removed) shows up in what a rollback changes.
    #[tokio::test]
    async fn diff_vs_current_shows_the_live_permits() {
        let Some((st, s, g)) = setup(9_881_000_000).await else {
            return;
        };
        let with = |p: &str| json!({"misc": {"prefix": p}, "permits": {"eo": [], "ta": ["55"], "custom": []}});
        put_version(&st, g, 1, with("a!")).await;
        put_version(&st, g, 2, with("b!")).await;
        // trusted_admins has no row: 55 was removed without a version (as before the fix).
        let Json(d) = diff_versions(State(st.clone()), s.clone(), Path((g, 1, 2)))
            .await
            .unwrap();
        let text = d.to_string();
        assert!(
            text.contains("permits"),
            "rollback to v1 re-adds TA 55 unseen: {text}"
        );
        cleanup(&st, g).await;
    }

    /// D69 + D70. A rollback runs the save checks: an old version whose verification the bot cannot
    /// parse, or whose panic window is 0, is refused; an in-range one still rolls back.
    #[tokio::test]
    async fn rollback_refuses_what_a_save_refuses() {
        let Some((st, s, g)) = setup(9_882_000_000).await else {
            return;
        };
        put_version(
            &st,
            g,
            1,
            json!({"verification": {"enabled": true, "channel": "not an id"}}),
        )
        .await;
        put_version(&st, g, 2, json!({"panic": {"window_secs": 0}})).await;
        put_version(
            &st,
            g,
            3,
            json!({"automod": {"strike": {"strike_timeout_ms": 0}}}),
        )
        .await;
        put_version(&st, g, 4, json!({"panic": {"window_secs": 600}})).await;
        put_version(&st, g, 5, json!({})).await;
        let r = rollback(
            State(st.clone()),
            s.clone(),
            Path((g, 1)),
            body(json!({"expected_version": 5})),
        )
        .await;
        assert!(matches!(r, Err(ApiError::BadRequest(_))), "{r:?}");
        // D69b: an out-of-range number is clamped and named instead of refusing the rollback.
        let r = rollback(
            State(st.clone()),
            s.clone(),
            Path((g, 2)),
            body(json!({"expected_version": 5})),
        )
        .await
        .unwrap();
        assert_eq!(r.0["clamped"], json!(["panic.window_secs: 0 -> 1"]));
        let (v, c) = store::current(&st.db, g).await.unwrap();
        assert_eq!((v, &c["panic"]["window_secs"]), (6, &json!(1)));
        let ok = rollback(
            State(st.clone()),
            s.clone(),
            Path((g, 4)),
            body(json!({"expected_version": 6})),
        )
        .await;
        assert!(ok.is_ok(), "{ok:?}");
        cleanup(&st, g).await;
    }

    /// A rollback takes only the sections picked; without a pick it takes every section but the
    /// permits, and a removed section never comes back (owner decision 2026-12-09).
    #[tokio::test]
    async fn rollback_takes_only_the_sections_picked() {
        let Some((st, s, g)) = setup(9_886_100_000).await else {
            return;
        };
        put_version(
            &st,
            g,
            1,
            json!({"automod": {"enabled": true}, "panic": {"window_secs": 600}, "ban_sync": {"enabled": true}}),
        )
        .await;
        put_version(
            &st,
            g,
            2,
            json!({"automod": {"enabled": false}, "panic": {"window_secs": 300}}),
        )
        .await;
        let go = |v: i32, at: i32, sections: Option<Value>| {
            let mut b = json!({"expected_version": at});
            if let Some(x) = sections {
                b["sections"] = x;
            }
            rollback(State(st.clone()), s.clone(), Path((g, v)), body(b))
        };
        let _ = go(1, 2, Some(json!(["automod"]))).await.unwrap();
        let (v, c) = store::current(&st.db, g).await.unwrap();
        assert_eq!(v, 3);
        assert_eq!(c["automod"]["enabled"], json!(true));
        assert_eq!(
            c["panic"]["window_secs"],
            json!(300),
            "a section not picked stays"
        );
        let _ = go(1, 3, None).await.unwrap();
        let (_, c) = store::current(&st.db, g).await.unwrap();
        assert_eq!(c["panic"]["window_secs"], json!(600));
        assert!(
            c.get("ban_sync").is_none(),
            "a removed section stays removed"
        );
        cleanup(&st, g).await;
    }

    /// A part that goes back on turns its module on, and a part the old version lacks is not saved
    /// as null.
    #[tokio::test]
    async fn rollback_turns_the_module_on_and_leaves_no_null() {
        let Some((st, s, g)) = setup(9_888_100_000).await else {
            return;
        };
        put_version(
            &st,
            g,
            1,
            json!({"giveaways": {"enabled": true}, "modules": {"community": false}}),
        )
        .await;
        put_version(
            &st,
            g,
            2,
            json!({"modules": {"community": false}, "panic": {"window_secs": 300}}),
        )
        .await;
        let b = json!({"expected_version": 2, "sections": ["giveaways", "panic"]});
        let _ = rollback(State(st.clone()), s.clone(), Path((g, 1)), body(b))
            .await
            .unwrap();
        let (_, c) = store::current(&st.db, g).await.unwrap();
        assert_eq!(c["giveaways"]["enabled"], json!(true));
        assert_eq!(c["modules"]["community"], json!(true));
        assert!(c.get("panic").is_none(), "{c}");
        cleanup(&st, g).await;
    }

    /// The saved messages of an export file come in as drafts with the text and embeds only, once:
    /// the same file again adds nothing, and a message that fails a check is named.
    #[tokio::test]
    async fn imported_messages_come_as_plain_drafts_once() {
        let Some((st, s, g)) = setup(9_887_100_000).await else {
            return;
        };
        let file = json!([
            {"name": "Hello", "body": {"content": "hi", "embeds": [{"title": "T"}],
                "components": [{"type": 1, "components": [{"type": 2, "custom_id": "x"}]}]}},
            {"name": "Long", "body": {"content": "a".repeat(2001)}},
        ]);
        let said = crate::embeds::import_list(&st, &s, g, &file, false)
            .await
            .unwrap();
        assert_eq!(
            (
                said["new"].clone(),
                said["skipped"].as_array().unwrap().len()
            ),
            (json!(1), 1)
        );
        let n = |st: &AppState| {
            let db = st.db.clone();
            async move {
                sqlx::query_scalar::<_, i64>("select count(*) from embeds where guild_id = $1")
                    .bind(g)
                    .fetch_one(&db)
                    .await
                    .unwrap()
            }
        };
        assert_eq!(n(&st).await, 0, "a preview adds nothing");
        let said = crate::embeds::import_list(&st, &s, g, &file, true)
            .await
            .unwrap();
        assert_eq!(said["new"], json!(1));
        let body: Value = sqlx::query_scalar("select message from embeds where guild_id = $1")
            .bind(g)
            .fetch_one(&st.db)
            .await
            .unwrap();
        assert_eq!(body, json!({"content": "hi", "embeds": [{"title": "T"}]}));
        let again = crate::embeds::import_list(&st, &s, g, &file, true)
            .await
            .unwrap();
        assert_eq!(
            (again["new"].clone(), again["same"].clone()),
            (json!(0), json!(1))
        );
        assert_eq!(n(&st).await, 1);
        sqlx::query("delete from embeds where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
    }

    /// A rollback runs the save's id check: an old version naming another server's channel is refused.
    /// A rescue claim on a server Brim has left does not take the whole server list down.
    #[tokio::test]
    async fn a_held_server_brim_left_does_not_fail_the_server_list() {
        let Some((mut st, s, g)) = setup(9_908_000_000).await else {
            return;
        };
        let gone = g + 1;
        let mock = axum::Router::new().route(
            "/users/@me/guilds",
            axum::routing::get(|| async { axum::Json(json!([])) }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, mock).await });
        for id in [g, gone] {
            sqlx::query(
                "insert into rescue_owners (server_id, user_id, discord_owner) values ($1, 7, 8)
                 on conflict do nothing",
            )
            .bind(id)
            .execute(&st.db)
            .await
            .unwrap();
        }
        sqlx::query(
            "insert into guild_owners (guild_id, owner_id) values ($1, 7) on conflict do nothing",
        )
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
        let out = guilds(State(st.clone()), s).await.unwrap().0;
        let ids: Vec<&str> = out
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|g| g["id"].as_str())
            .collect();
        assert_eq!(ids, [g.to_string()]);
        for table in [
            "rescue_owners where server_id",
            "guild_owners where guild_id",
        ] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "delete from {table} in ($1, $2)"
            )))
            .bind(g)
            .bind(gone)
            .execute(&st.db)
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn rollback_refuses_ids_of_other_servers() {
        let Some((mut st, s, g)) = setup(9_884_100_000).await else {
            return;
        };
        let mock = axum::Router::new()
            .route(
                "/guilds/{g}/channels",
                axum::routing::get(|| async { axum::Json(json!([{"id": "5"}])) }),
            )
            .route(
                "/guilds/{g}/roles",
                axum::routing::get(|| async { axum::Json(json!([])) }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, mock).await });
        put_version(&st, g, 1, json!({"logging": {"fallback": "999"}})).await;
        put_version(&st, g, 2, json!({"logging": {"fallback": "5"}})).await;
        put_version(&st, g, 3, json!({})).await;
        let back = |v: i32| {
            rollback(
                State(st.clone()),
                s.clone(),
                Path((g, v)),
                body(json!({"expected_version": 3})),
            )
        };
        let r = back(1).await;
        assert!(
            matches!(&r, Err(ApiError::BadRequest(e)) if e.contains("999")),
            "{r:?}"
        );
        assert!(back(2).await.is_ok());
        cleanup(&st, g).await;
    }

    /// D70. A section save refuses 0 for a window or count that would switch its feature off,
    /// and `panic.executors` 0 (off on purpose) still saves.
    #[tokio::test]
    async fn section_save_refuses_zero_windows() {
        let Some((st, s, g)) = setup(9_883_000_000).await else {
            return;
        };
        let save = |sec: &'static str, value: Value, ver: i64| {
            let (st, s) = (st.clone(), s.clone());
            async move {
                put_section(
                    State(st),
                    s,
                    Path((g, sec.to_string())),
                    body(json!({"expected_version": ver, "value": value})),
                )
                .await
            }
        };
        let mut ver = 0;
        for (sec, v) in [
            ("panic", json!({"window_secs": 0})),
            (
                "automod",
                json!({"auto_lockdown": {"mention_window_ms": 0}}),
            ),
            ("automod", json!({"strike": {"cap": 0}})),
            ("joinraid", json!({"span_ms": 0})),
        ] {
            // A zero window is refused, or put at its default and reported: never saved as it is.
            let r = save(sec, v.clone(), ver).await;
            if let Ok(Json(j)) = &r {
                ver = j["version"].as_i64().unwrap_or(ver);
            }
            let said =
                matches!(&r, Ok(Json(j)) if j["fixed"].as_array().is_some_and(|f| !f.is_empty()));
            assert!(
                said || matches!(r, Err(ApiError::BadRequest(_))),
                "{sec} {v}: {r:?}"
            );
        }
        let off = save("panic", json!({"executors": 0}), ver).await;
        assert!(off.is_ok(), "{off:?}");
        cleanup(&st, g).await;
    }

    /// D47 (S1): the 30 s owner memo still names user 7, but the bot already moved the server on.
    #[tokio::test]
    async fn purge_waits_for_a_quarantine_and_keeps_the_owner_row() {
        let Some((mut st, s, g)) = setup(9_893_000_000).await else {
            return;
        };
        st.discord.client_id = "42".into();
        let run = |q: &'static str| {
            let db = st.db.clone();
            async move { sqlx::query(q).bind(g).execute(&db).await.unwrap() }
        };
        run("delete from guild_owners where guild_id = $1").await;
        let purge = |st: AppState, s: Sess, g: i64| {
            purge(
                State(st),
                s,
                Path(g),
                json!({"name": "T"}).to_string().into(),
            )
        };
        // A direct call without the server's name is refused before anything is deleted.
        for body in [json!({}), json!({"name": "t"})] {
            let r = super::purge(
                State(st.clone()),
                s.clone(),
                Path(g),
                body.to_string().into(),
            )
            .await;
            assert!(matches!(r, Err(ApiError::BadRequest(_))), "{r:?}");
        }
        run("insert into quarantines (guild_id, user_id, saved_roles) values ($1, 5, '{1}')").await;
        let r = purge(st.clone(), s.clone(), g).await;
        assert!(
            matches!(r, Err(ApiError::BadRequest(_))),
            "the saved roles are kept"
        );
        run("delete from quarantines where guild_id = $1").await;
        // An unlocking snapshot is still the only record of what the unlock restores.
        run("insert into lock_snapshots (guild_id, kind, snapshot, state) values ($1, 'server', '{}', 'unlocking')").await;
        let r = purge(st.clone(), s.clone(), g).await;
        assert!(
            matches!(r, Err(ApiError::BadRequest(_))),
            "the snapshot is kept"
        );
        run("delete from lock_snapshots where guild_id = $1").await;
        run("insert into scheduled_jobs (guild_id, kind, run_at) values ($1, 'discord_edit_end', now())").await;
        let r = purge(st.clone(), s.clone(), g).await;
        assert!(
            matches!(r, Err(ApiError::BadRequest(_))),
            "the role of Edit in Discord is taken back first"
        );
        run("delete from scheduled_jobs where guild_id = $1").await;
        run("insert into scheduled_jobs (guild_id, kind, payload, run_at) values ($1, 'unban', '{\"user\": 5}', now() + interval '1 day'), ($1, 'case_log', '{}', now())").await;
        run("insert into auto_slowmode (channel_id, guild_id, prior_secs, set_secs) values ($1 + 1, $1, 5, 30)").await;
        run("insert into automod_rule_approved (guild_id, rule_id, fingerprint, approved_by) values ($1, 6, 'f', 7), ($1, 5, 'f', 42)").await;
        let _ = purge(st.clone(), s.clone(), g).await.unwrap();
        // A temp ban still ends, and the bot turns its AutoMod rule off.
        let jobs: Vec<String> =
            sqlx::query_scalar("select kind from scheduled_jobs where guild_id = $1 order by kind")
                .bind(g)
                .fetch_all(&st.db)
                .await
                .unwrap();
        assert_eq!(jobs, ["keyword_rule_sync", "unban"]);
        let rules: Vec<i64> =
            sqlx::query_scalar("select rule_id from automod_rule_approved where guild_id = $1")
                .bind(g)
                .fetch_all(&st.db)
                .await
                .unwrap();
        assert_eq!(rules, [5]);
        let before: i32 =
            sqlx::query_scalar("select prior_secs from auto_slowmode where guild_id = $1")
                .bind(g)
                .fetch_one(&st.db)
                .await
                .unwrap();
        assert_eq!(before, 5);
        run("delete from auto_slowmode where guild_id = $1").await;
        run("delete from scheduled_jobs where guild_id = $1").await;
        run("delete from automod_rule_approved where guild_id = $1").await;
        let owner: Option<i64> =
            sqlx::query_scalar("select owner_id from guild_owners where guild_id = $1")
                .bind(g)
                .fetch_optional(&st.db)
                .await
                .unwrap();
        assert_eq!(owner, Some(7));
        run("delete from guild_owners where guild_id = $1").await;
    }

    #[tokio::test]
    async fn a_stale_owner_memo_gives_the_previous_owner_nothing() {
        let Some((st, s, g)) = setup(9_894_000_000).await else {
            return;
        };
        let wipe = || async {
            for t in ["guild_owners", "owner_handovers"] {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "delete from {t} where guild_id = $1"
                )))
                .bind(g)
                .execute(&st.db)
                .await
                .unwrap();
            }
        };
        wipe().await;
        assert!(is_discord_owner(&st, &s, g).await.unwrap());
        // R-h3 round 2, 3: the bot still names user 8 (its on_owner failed) but Discord says 7 owns
        // it: 7 keeps Owner level, the owner-only writes wait, and a retry is queued.
        sqlx::query("insert into guild_owners (guild_id, owner_id) values ($1, 8)")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        sqlx::query("delete from scheduled_jobs where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        assert_eq!(level_of(&st, &s, g).await.unwrap(), Level::Owner);
        assert!(!is_discord_owner(&st, &s, g).await.unwrap());
        let _ = level_of(&st, &s, g).await.unwrap();
        let queued: i64 = sqlx::query_scalar(
            "select count(*) from scheduled_jobs where guild_id = $1 and kind = 'owner_check'",
        )
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        assert_eq!(queued, 1, "one retry, not one per request");
        sqlx::query("delete from scheduled_jobs where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        // R-h3 round 3: a dropped retry is not queued again within the hour.
        let _ = level_of(&st, &s, g).await.unwrap();
        let queued: i64 =
            sqlx::query_scalar("select count(*) from scheduled_jobs where guild_id = $1")
                .bind(g)
                .fetch_one(&st.db)
                .await
                .unwrap();
        assert_eq!(queued, 0, "at most one owner_check per hour");
        // S-h3 round 3: while the reset is pending the real owner may remove Extra Owners, not add.
        sqlx::query("insert into extra_owners (guild_id, user_id) values ($1, 5)")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        let put = |eo: Value| {
            let (st, s) = (st.clone(), s.clone());
            async move {
                let v = store::current(&st.db, g).await.unwrap().0;
                put_permits(
                    State(st),
                    s,
                    Path(g),
                    body(
                        json!({"expected_version": v, "value": {"eo": eo, "ta": [], "custom": []}}),
                    ),
                )
                .await
            }
        };
        let add = put(json!(["5", "6"])).await;
        assert!(matches!(add, Err(ApiError::Forbidden(_))), "{add:?}");
        let remove = put(json!([])).await;
        assert!(remove.is_ok(), "{remove:?}");
        // S1: the memo (10 s old) still names 7, but no fresh answer confirms it.
        st.discord.memo.lock().unwrap().insert(
            format!("/guilds/{g}"),
            (
                Instant::now() - std::time::Duration::from_secs(10),
                Some(json!({"owner_id": "7", "name": "T", "roles": []})),
            ),
        );
        wipe().await;
        for sql in [
            "insert into guild_owners (guild_id, owner_id) values ($1, 8)",
            "insert into owner_handovers (guild_id, old_owner, new_owner) values ($1, 7, 8)",
        ] {
            sqlx::query(sql).bind(g).execute(&st.db).await.unwrap();
            assert!(!is_discord_owner(&st, &s, g).await.unwrap(), "{sql}");
            assert!(level_of(&st, &s, g).await.unwrap() < Level::Owner);
            wipe().await;
        }
    }

    async fn c_qw(st: &AppState, g: i64) -> Value {
        store::current(&st.db, g).await.unwrap().1["antinuke"]["quarantine_whitelist"].clone()
    }

    /// D47 (R-h3 S4): a rollback to before the ownership change leaves the paused staff, the
    /// strong permit's roles as they are, says so, and the card stays.
    #[tokio::test]
    async fn a_rollback_to_before_the_handover_keeps_what_it_paused() {
        let Some((st, s, g)) = setup(9_895_000_000).await else {
            return;
        };
        cleanup(&st, g).await;
        for sql in [
            "delete from owner_handovers where guild_id = $1",
            "delete from permits where guild_id = $1",
            "insert into permits (guild_id, name, perms) values ($1, 'Admins', '{dashboard_edit}'), ($1, 'Mods', '{ban}'), ($1, 'Helpers', '{warn}')",
            "insert into permit_roles (permit_id, guild_id, role_id) select id, $1, 22 from permits where guild_id = $1 and name = 'Mods'",
            "insert into permit_roles (permit_id, guild_id, role_id) select id, $1, 30 from permits where guild_id = $1 and name = 'Helpers'",
            "insert into owner_handovers (guild_id, old_owner, new_owner, extra_owners, paused_roles, at) values ($1, 3, 7, '{5}', '[{\"permit\": \"Admins\", \"role\": \"20\"}]', now() - interval '1 minute')",
        ] {
            sqlx::query(sql).bind(g).execute(&st.db).await.unwrap();
        }
        // Helpers was guarded in v1 and made weak before the handover, so its role stayed on.
        let old = json!({"antinuke": {"quarantine_whitelist": ["9"]}, "permits": {"eo": ["5"], "ta": ["6"], "custom": [
            {"name": "Admins", "rank": 0, "perms": ["dashboard_edit"], "limits": {}, "whitelist": [], "roles": ["20"]},
            {"name": "Helpers", "rank": 0, "perms": ["dashboard_edit"], "limits": {}, "whitelist": ["wl_role_delete"], "roles": ["30"]},
            {"name": "Mods", "rank": 0, "perms": ["ban"], "limits": {}, "whitelist": [], "roles": ["21"]}]}});
        sqlx::query("insert into guild_config (guild_id, version, config, created_at) values ($1, 1, $2, now() - interval '1 hour')")
            .bind(g).bind(old).execute(&st.db).await.unwrap();
        put_version(&st, g, 2, json!({})).await;
        // The rollback adds role 21 back: plain roles, no Onboarding.
        {
            let mut m = st.discord.memo.lock().unwrap();
            m.insert(
                format!("/guilds/{g}/roles"),
                (Instant::now(), Some(json!([]))),
            );
            m.insert(format!("/guilds/{g}/onboarding"), (Instant::now(), None));
        }
        let r = rollback(
            State(st.clone()),
            s.clone(),
            Path((g, 1)),
            body(json!({"expected_version": 2, "sections": ["permits", "antinuke"]})),
        )
        .await
        .unwrap();
        assert_eq!(
            r.0["held"],
            json!([
                // Extra Owner 5 and Trusted Admin 6 are not listed now: a rollback never adds them.
                "the quarantine whitelist stays as it is",
                "the roles of the permit Admins stay as they are",
                "the permit Helpers keeps its current perms"
            ])
        );
        assert_eq!(c_qw(&st, g).await, json!([]));
        let (_, c) = store::current(&st.db, g).await.unwrap();
        let p = &c["permits"];
        assert_eq!((&p["eo"], &p["ta"]), (&json!([]), &json!([])));
        let roles = |n: &str| {
            p["custom"]
                .as_array()
                .unwrap()
                .iter()
                .find(|c| c["name"] == n)
                .unwrap()["roles"]
                .clone()
        };
        assert_eq!(
            roles("Admins"),
            json!([]),
            "paused, so only Keep brings it back"
        );
        assert_eq!(
            roles("Mods"),
            json!(["21"]),
            "a weaker permit rolls back as usual"
        );
        let helpers = p["custom"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["name"] == "Helpers")
            .unwrap();
        assert_eq!(
            (&helpers["perms"], &helpers["whitelist"], &helpers["roles"]),
            (&json!(["warn"]), &json!([]), &json!(["30"])),
            "R2-2: never guarded again without Keep"
        );
        let card: i64 = sqlx::query_scalar("select count(*) from owner_handovers where guild_id = $1 and kept_at is null and extra_owners = '{5}'")
            .bind(g).fetch_one(&st.db).await.unwrap();
        assert_eq!(card, 1, "the card still offers the paused ones");
        for sql in [
            "delete from owner_handovers where guild_id = $1",
            "delete from permits where guild_id = $1",
        ] {
            sqlx::query(sql).bind(g).execute(&st.db).await.unwrap();
        }
        cleanup(&st, g).await;
    }

    /// R-h3 2: after a downgrade, a section holding an entry only a newer version reads can
    /// still be saved, while a new or changed such entry is refused.
    #[tokio::test]
    async fn a_downgraded_section_still_saves() {
        let Some((st, s, g)) = setup(9_897_000_000).await else {
            return;
        };
        cleanup(&st, g).await;
        let stored = json!({"enabled": false, "limits": {"Future": {"per": 3}}});
        put_version(&st, g, 1, json!({"antinuke": stored})).await;
        let save = |value: Value, v: i32| {
            let (st, s) = (st.clone(), s.clone());
            async move {
                put_section(
                    State(st),
                    s,
                    Path((g, "antinuke".to_string())),
                    body(json!({"expected_version": v, "value": value})),
                )
                .await
            }
        };
        let ok = save(
            json!({"enabled": true, "limits": {"Future": {"per": 3}}}),
            1,
        )
        .await;
        assert!(ok.is_ok(), "{ok:?}");
        let changed = save(
            json!({"enabled": true, "limits": {"Future": {"per": 4}}}),
            2,
        )
        .await;
        assert!(
            matches!(changed, Err(ApiError::BadRequest(_))),
            "{changed:?}"
        );
        let bad = save(
            json!({"enabled": true, "limits": {"Ban": {"enabled": "no"}}}),
            2,
        )
        .await;
        // A switch that is no switch is put at its default and reported.
        assert!(
            matches!(&bad, Ok(Json(j)) if j["fixed"].as_array().is_some_and(|f| f.len() == 1)),
            "{bad:?}"
        );
        cleanup(&st, g).await;
    }

    /// Owner decision 11-13 (item 4): a bot cannot be added as TA or EO or to the quarantine whitelist by a
    /// Permits save, a section save or a rollback; a failed lookup refuses too; a user still saves.
    #[tokio::test]
    async fn a_bot_is_refused_as_ta_eo_or_quarantine_whitelisted() {
        let Some((st, s, g)) = setup(9_898_000_000).await else {
            return;
        };
        seed_user(&st, 30, true);
        seed_user(&st, 31, false);
        let permits = |v: i32, eo: Value, ta: Value| {
            let (st, s) = (st.clone(), s.clone());
            async move {
                put_permits(
                    State(st),
                    s,
                    Path(g),
                    body(
                        json!({"expected_version": v, "value": {"eo": eo, "ta": ta, "custom": []}}),
                    ),
                )
                .await
            }
        };
        let bad = |r: &Res, what: &str| match r {
            Err(ApiError::BadRequest(m)) => m.contains(what),
            _ => false,
        };
        let r = permits(0, json!([]), json!(["30"])).await;
        assert!(bad(&r, "member of a permit"), "{r:?}");
        let r = permits(0, json!(["30"]), json!([])).await;
        assert!(bad(&r, "only users can be an Extra Owner"), "{r:?}");
        let r = permits(0, json!([]), json!(["32"])).await;
        assert!(
            bad(&r, "could not check"),
            "an unknown lookup fails closed: {r:?}"
        );
        assert!(tas(&st, g).await.is_empty());
        let ok = permits(0, json!([]), json!(["31"])).await;
        assert!(ok.is_ok(), "{ok:?}");
        let qw = |w: Value| {
            let (st, s) = (st.clone(), s.clone());
            async move {
                put_section(
                    State(st),
                    s,
                    Path((g, "antinuke".to_string())),
                    body(json!({"expected_version": 1, "value": {"quarantine_whitelist": w}})),
                )
                .await
            }
        };
        let r = qw(json!(["31", "30"])).await;
        assert!(bad(&r, "on the quarantine whitelist"), "{r:?}");
        let ok = qw(json!(["31"])).await;
        assert!(ok.is_ok(), "{ok:?}");
        // An old version that listed the bot cannot bring it back: a rollback adds no Trusted Admin.
        put_version(
            &st,
            g,
            3,
            json!({"permits": {"eo": [], "ta": ["30"], "custom": []}}),
        )
        .await;
        put_version(
            &st,
            g,
            4,
            json!({"permits": {"eo": [], "ta": ["31"], "custom": []}}),
        )
        .await;
        let r = rollback(
            State(st.clone()),
            s.clone(),
            Path((g, 3)),
            body(json!({"expected_version": 4, "sections": ["permits", "antinuke"]})),
        )
        .await;
        assert!(r.is_ok(), "{r:?}");
        assert!(
            tas(&st, g).await.is_empty(),
            "31 is not in v3, 30 not listed now"
        );
        cleanup(&st, g).await;
    }

    /// Q5 (owner decision 11-14): a Permits save cannot put a permit on a linked, subscription or
    /// Onboarding role, nor on @everyone or a managed (bot) role Brim cannot give; a plain role
    /// still saves; a failed lookup refuses.
    #[tokio::test]
    async fn a_role_discord_hands_out_cannot_carry_a_permit() {
        let Some((st, s, g)) = setup(9_891_000_000).await else {
            return;
        };
        let roles = json!([
            {"id": "40", "tags": {"guild_connections": null}},
            {"id": "41", "tags": {"subscription_listing_id": "9"}},
            {"id": "42", "managed": true, "tags": {"bot_id": "5"}},
            {"id": "43"}, {"id": "44"},
        ]);
        let onboarding = json!({"prompts": [{"options": [{"role_ids": ["44"]}]}]});
        let seed = |path: String, v: Option<Value>| {
            let mut m = st.discord.memo.lock().unwrap();
            m.insert(path, (Instant::now(), v));
        };
        seed(format!("/guilds/{g}/roles"), Some(roles));
        let save = |v: i32, role: &str| {
            let (st, s) = (st.clone(), s.clone());
            let custom = json!([{"name": "Mods", "perms": ["ban"], "roles": [role]}]);
            async move {
                put_permits(
                    State(st),
                    s,
                    Path(g),
                    body(json!({"expected_version": v, "value": {"eo": [], "ta": [], "custom": custom}})),
                )
                .await
            }
        };
        let bad = |r: &Res, what: &str| match r {
            Err(ApiError::BadRequest(m)) => m.contains(what),
            _ => false,
        };
        let r = save(0, "44").await;
        assert!(
            bad(&r, "could not check"),
            "the Onboarding lookup failed: {r:?}"
        );
        seed(format!("/guilds/{g}/onboarding"), Some(onboarding));
        let r = save(0, "40").await;
        assert!(bad(&r, "linked role"), "{r:?}");
        let r = save(0, "41").await;
        assert!(bad(&r, "subscription"), "{r:?}");
        let r = save(0, "44").await;
        assert!(bad(&r, "Onboarding"), "{r:?}");
        let r = save(0, "42").await;
        assert!(bad(&r, "bot or integration role"), "{r:?}");
        let r = save(0, &g.to_string()).await;
        assert!(bad(&r, "@everyone"), "{r:?}");
        // Without Onboarding (404) a plain role saves.
        seed(format!("/guilds/{g}/onboarding"), None);
        let r = save(0, "43").await;
        assert!(r.is_ok(), "{r:?}");
        sqlx::query("delete from permits where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        cleanup(&st, g).await;
    }

    /// Owner decision 2026-11-15: only a Trusted Admin or owner adds a person to a permit, never an editor,
    /// and a rollback to a version that listed someone does not add them back.
    #[tokio::test]
    async fn members_need_admin_and_a_rollback_never_adds_one() {
        let Some((st, s, g)) = setup(9_904_000_000).await else {
            return;
        };
        let wipe = || async {
            for t in [
                "permits",
                "permit_members_migrated",
                "scheduled_jobs",
                "trusted_admins",
            ] {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "delete from {t} where guild_id = $1"
                )))
                .bind(g)
                .execute(&st.db)
                .await
                .unwrap();
            }
        };
        wipe().await;
        cleanup(&st, g).await;
        // Editor 31 is listed in "Ed"; 32 is a Trusted Admin.
        for sql in [
            "insert into permit_members_migrated (guild_id) values ($1)",
            "insert into permits (guild_id, name, perms) values ($1, 'Ed', '{dashboard_edit}'), ($1, 'Mods', '{ban}')",
            "insert into permit_members (permit_id, guild_id, user_id) select id, $1, 31 from permits where guild_id = $1 and name = 'Ed'",
            "insert into trusted_admins (guild_id, user_id) values ($1, 32)",
        ] {
            sqlx::query(sql).bind(g).execute(&st.db).await.unwrap();
        }
        {
            let mut m = st.discord.memo.lock().unwrap();
            for u in [31, 32, 33] {
                m.insert(
                    format!("/guilds/{g}/members/{u}"),
                    (Instant::now(), Some(json!({"roles": []}))),
                );
            }
            // 35 is not in the server; 34 cannot be looked up (no answer).
            m.insert(format!("/guilds/{g}/members/35"), (Instant::now(), None));
        }
        let who = |id: i64| Sess {
            user_id: id,
            ..s.clone()
        };
        let put = |by: Sess, mods: Value| {
            let st = st.clone();
            async move {
                let v = store::current(&st.db, g).await.unwrap().0;
                let custom = json!([
                    {"name": "Ed", "perms": ["dashboard_edit"], "roles": [], "members": ["31"]},
                    {"name": "Mods", "perms": ["ban"], "roles": [], "members": mods}]);
                let value = json!({"eo": [], "ta": ["32"], "custom": custom});
                put_permits(
                    State(st),
                    by,
                    Path(g),
                    body(json!({"expected_version": v, "value": value})),
                )
                .await
            }
        };
        let r = put(who(31), json!(["33"])).await;
        assert!(matches!(r, Err(ApiError::Forbidden(_))), "editor: {r:?}");
        for (u, says) in [
            ("35", "not a member of this server"),
            ("34", "could not check"),
        ] {
            let r = put(who(32), json!([u])).await;
            assert!(
                matches!(&r, Err(ApiError::BadRequest(m)) if m.contains(says)),
                "{u}: {r:?}"
            );
        }
        let r = put(who(32), json!(["33"])).await;
        let listed = r.unwrap().0["version"].as_i64().unwrap() as i32;
        let added: Option<i64> = sqlx::query_scalar(
            "select added_by from permit_members where guild_id = $1 and user_id = 33",
        )
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        assert_eq!(added, Some(32));
        let jobs = || async {
            sqlx::query_scalar::<_, i64>(
                "select count(*) from scheduled_jobs where guild_id = $1 and kind = 'permit_sync'",
            )
            .bind(g)
            .fetch_one(&st.db)
            .await
            .unwrap()
        };
        assert_eq!(jobs().await, 1);
        // A listed person who left the server has no permit on the dashboard.
        assert_eq!(permit_perms(&st, &who(33), g).await.unwrap(), ["ban"]);
        st.discord
            .memo
            .lock()
            .unwrap()
            .insert(format!("/guilds/{g}/members/33"), (Instant::now(), None));
        assert!(permit_perms(&st, &who(33), g).await.unwrap().is_empty());
        let r = put(who(32), json!([])).await;
        let v = r.unwrap().0["version"].as_i64().unwrap() as i32;
        assert_eq!(jobs().await, 1, "one pending sync covers both saves");
        let r = rollback(
            State(st.clone()),
            s.clone(),
            Path((g, listed)),
            body(json!({"expected_version": v, "sections": ["permits", "antinuke"]})),
        )
        .await;
        assert!(r.is_ok(), "{r:?}");
        let mods: Vec<i64> = sqlx::query_scalar(
            "select m.user_id from permit_members m join permits p on p.id = m.permit_id
             where m.guild_id = $1 and p.name = 'Mods'",
        )
        .bind(g)
        .fetch_all(&st.db)
        .await
        .unwrap();
        assert!(mods.is_empty(), "the rollback added 33 back: {mods:?}");
        assert_eq!(jobs().await, 1, "nothing changed, nothing to sync");
        wipe().await;
        cleanup(&st, g).await;
    }
}

#[cfg(test)]
mod ta_removal_tests {
    use super::only_removes_ta;
    use serde_json::json;

    #[test]
    fn only_a_pure_ta_removal_skips_the_2fa_step() {
        let old = json!({"ta": ["1", "2"], "eo": ["3"], "custom": []});
        assert!(only_removes_ta(
            &old,
            &json!({"ta": ["2"], "eo": ["3"], "custom": []})
        ));
        // Same list, an added TA, a swap, or any other change still needs 2FA.
        assert!(!only_removes_ta(&old, &old));
        assert!(!only_removes_ta(
            &old,
            &json!({"ta": ["1", "2", "4"], "eo": ["3"], "custom": []})
        ));
        assert!(!only_removes_ta(
            &old,
            &json!({"ta": ["4"], "eo": ["3"], "custom": []})
        ));
        assert!(!only_removes_ta(
            &old,
            &json!({"ta": ["2"], "eo": [], "custom": []})
        ));
        assert!(!only_removes_ta(&old, &json!({"eo": ["3"], "custom": []})));
    }
}

#[cfg(test)]
mod member_list_tests {
    #[test]
    fn every_member_list_of_the_schema_is_hidden_from_viewers() {
        fn walk(v: &serde_json::Value, section: &str, out: &mut Vec<String>) {
            match v {
                serde_json::Value::Array(a) => a.iter().for_each(|x| walk(x, section, out)),
                serde_json::Value::Object(o) => {
                    if o.get("kind").and_then(|k| k.as_str()) == Some("users") {
                        if let Some(p) = o.get("path").and_then(|p| p.as_str()) {
                            // A field can store in another section than its page's.
                            let section =
                                o.get("section").and_then(|s| s.as_str()).unwrap_or(section);
                            out.push(format!("/{section}/{}", p.replace('.', "/")));
                        }
                    }
                    o.values().for_each(|x| walk(x, section, out));
                }
                _ => {}
            }
        }
        let mut found = vec![];
        for s in crate::schema::schema() {
            let name = s["name"].as_str().unwrap_or_default().to_string();
            walk(&s["fields"], &name, &mut found);
        }
        assert!(!found.is_empty());
        for p in &found {
            assert!(
                super::MEMBER_LISTS.contains(&p.as_str()),
                "{p} is not hidden from viewers"
            );
        }
    }
}
