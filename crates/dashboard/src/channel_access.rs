//! Auto Setup's channel access (owner decision 2026-11-16): staff see the Logs and Staff categories,
//! the optional Admin-only and Owner-only chats, the Information category (members read, staff
//! write) with the golden channel at its bottom, and the standard set on every open channel.
//! Every step only adds what is missing; it never takes an overwrite away.
use crate::{
    sections::{category, own},
    ApiError, AppState,
};
use brim_antinuke::{
    security::{
        closed, is_public, onboarding_overwrite, role_overwrite, seen_by_role,
        standard_access as plan, standard_access_check, stray_managed, synced_children, Check,
        Standard,
    },
    ChannelImg, OverwriteImg, RoleImg, CATEGORY,
};
use brim_core::make::{self, Access};
use reqwest::Method;
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet},
    time::Duration,
};

pub(crate) use brim_core::push::access::{
    live_staff, staff_access_check, staff_plan, with_allow, HISTORY, SEND, STAFF_ACCESS,
    STAFF_CATEGORY, STAFF_CHAT_CATEGORY, VIEW,
};
const MENTION_EVERYONE: u64 = 1 << 17;
const CONNECT: u64 = 1 << 20;
/// Add Reactions and Embed Links: what nobody gets in the golden channel. Attach Files stays
/// allowed: a spam bot that posts only a picture must be able to write there to be caught.
pub(crate) const CATCH_DENY: u64 = 16448;
/// Attach Files.
pub(crate) const ATTACH: u64 = 1 << 15;
/// What the main roles may do in the golden channel: whoever writes there is caught.
pub(crate) const CATCH_ALLOW: u64 = VIEW | SEND | HISTORY | ATTACH;
/// Create Public Threads, Create Private Threads, Send Messages in Threads.
const THREADS: u64 = (1 << 35) | (1 << 36) | (1 << 38);
/// View Channel, Send Messages, Embed Links: what the bot needs to post.
const BOT: u64 = 19456;
/// The bot in the golden channel: [`BOT`] plus Manage Messages and Read Message History.
pub(crate) const BOT_CATCH: u64 = 93184;

/// The category for updates and announcements; members read it, staff write.
pub(crate) const INFORMATION: &str = "Information";
/// Discord's own names for a new server's categories (owner decision 2026-11-17).
const TEXT_CATEGORY: &str = "Text Channels";
const VOICE_CATEGORY: &str = "Voice Channels";
const VOICE: u8 = 2;
const STAGE: u8 = 13;

fn ids(v: &Value) -> Vec<u64> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str()?.parse().ok())
        .collect()
}

fn main_roles(config: &Value) -> Vec<u64> {
    ids(&config["lockdown"]["main_roles"])
}

fn id_of(v: &Value) -> Option<u64> {
    own(v)?.parse().ok()
}

async fn roles(st: &AppState, guild: i64) -> Result<Vec<RoleImg>, ApiError> {
    let list = st
        .discord
        .call(Method::GET, &format!("/guilds/{guild}/roles"), None)
        .await?;
    Ok(crate::recovery::live_image(guild, &list, &json!([])).roles)
}

/// Of `ids`, the roles Discord still has. Brim stores role ids (permits, levels, settings),
/// and a write for one deleted in Discord fails with 404 (the test server, 2026-11-18).
fn alive(ids: &[u64], roles: &[RoleImg]) -> Vec<u64> {
    ids.iter()
        .copied()
        .filter(|id| roles.iter().any(|r| r.id == *id))
        .collect()
}

async fn channels(st: &AppState, guild: i64) -> Result<Vec<ChannelImg>, ApiError> {
    let list = st
        .discord
        .call(Method::GET, &format!("/guilds/{guild}/channels"), None)
        .await?;
    Ok(crate::recovery::live_image(guild, &json!([]), &list).channels)
}

/// Bot roles: the standard set keeps their access, so no bot loses a channel. A booster or
/// integration role is managed too, but sees a channel only when Channel Setup gives it access.
fn bot_roles(roles: &[RoleImg]) -> Vec<u64> {
    roles.iter().filter(|r| r.bot).map(|r| r.id).collect()
}

/// Managed roles that are no bot's: their overwrites never make a channel one with its own
/// access, and the old automatic allow is taken off ([`stray_managed`]).
fn other_managed(roles: &[RoleImg]) -> Vec<u64> {
    roles
        .iter()
        .filter(|r| r.managed && !r.bot)
        .map(|r| r.id)
        .collect()
}

/// Why the standard set may not run, from the settings alone: it hides open channels from
/// everyone without a main role, so new members must get one when they verify.
pub(crate) fn config_gate(config: &Value) -> Option<&'static str> {
    brim_core::shapes::gate(
        config["verification"]["enabled"] == true && config["modules"]["server_joins"] != false,
        &main_roles(config),
        &given_roles(config),
    )
}

/// Why the standard set may not run now: [`config_gate`], a verification whose every role Brim may
/// not give (nobody would get in again), an active lockdown (its unlock would undo half of it).
/// Members without the verified role do not block it: they verify or get the
/// time limit (owner decision 2026-11-17).
pub(crate) async fn blocked(
    st: &AppState,
    guild: i64,
    config: &Value,
) -> Result<Option<String>, ApiError> {
    if let Some(why) = config_gate(config) {
        return Ok(Some(why.into()));
    }
    let given = given_roles(config);
    let no = crate::give_role::unfit(st, guild, config, &given).await?;
    if let Some((why, todo)) = no.first().filter(|_| no.len() == given.len()) {
        return Ok(Some(format!("{why} {}", todo.trim_end_matches('.'))));
    }
    let locked: bool =
        sqlx::query_scalar("select exists(select 1 from lock_snapshots where guild_id = $1)")
            .bind(guild)
            .fetch_one(&st.db)
            .await?;
    if locked {
        return Ok(Some("a lockdown is active: end it first".into()));
    }
    Ok(None)
}

/// Whether a lock holds the overwrites of this channel: the unlock would undo what is written there.
/// A failed read counts as one. A setup that is only planned sends nothing.
pub(crate) async fn locked(st: &AppState, channel: u64) -> bool {
    !crate::plan::planned()
        && brim_core::protect::channel_locked(&st.db, channel)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(?e, channel, "reading the lock of a channel failed");
                true
            })
}

/// [`locked`] as an error.
pub(crate) async fn not_locked(st: &AppState, channel: u64) -> Result<(), ApiError> {
    match locked(st, channel).await {
        true => Err(ApiError::BadRequest(format!("Brim locked <#{channel}>, and the unlock puts its old permissions back. Unlock it, then try again."))),
        false => Ok(()),
    }
}

/// Writes one overwrite, but not to a [`locked`] channel. A refusal says what Discord refused and
/// why, in plain words.
async fn put(st: &AppState, channel: u64, o: &OverwriteImg) -> Result<(), ApiError> {
    not_locked(st, channel).await?;
    let path = format!("/channels/{channel}/permissions/{}", o.target);
    let body = Some(crate::ops::overwrite_body(o));
    let Err(e) = st.discord.call(Method::PUT, &path, body).await else {
        return Ok(());
    };
    if crate::discord::asked_to_wait(&e).is_some() {
        return Err(e.into());
    }
    tracing::warn!(
        ?e,
        channel,
        target = o.target,
        "setting a channel permission failed"
    );
    let status = e.downcast_ref::<reqwest::Error>().and_then(|e| e.status());
    let why = match status.map(|s| s.as_u16()) {
        Some(404) => {
            "that channel or role no longer exists in Discord. Reload the page and try again".into()
        }
        Some(403) => "Brim lacks Manage Roles in that channel, or a permission it would give that Brim does not have itself".into(),
        Some(s) => format!("Discord answered with error {s}"),
        None => "Discord did not answer. Try again in a minute".into(),
    };
    let who = if o.is_role { "role" } else { "member" };
    Err(ApiError::BadRequest(format!(
        "Discord refused the permissions of {who} {} in channel {channel}: {why}.",
        o.target
    )))
}

fn role(target: u64, allow: u64, deny: u64) -> Value {
    json!({"id": target.to_string(), "type": 0, "allow": allow.to_string(), "deny": deny.to_string()})
}

fn bot(st: &AppState, allow: u64) -> Value {
    json!({"id": st.discord.client_id, "type": 1, "allow": allow.to_string()})
}

/// The overwrites a channel Brim makes for open use (the Voice category and its create channel)
/// gets: the standard set (`brim_core::shapes::open`), so an unverified member never sees it.
/// Empty while the standard set may not run (`config_gate`) or the roles cannot be read.
pub(crate) async fn new_open(st: &AppState, guild: i64, config: &Value) -> Vec<Value> {
    if config_gate(config).is_some() {
        return vec![];
    }
    let Ok(roles) = roles(st, guild).await else {
        return vec![];
    };
    let main = alive(&main_roles(config), &roles);
    brim_core::shapes::open(guild as u64, &main, &bot_roles(&roles))
        .iter()
        .map(|o| role(o.target, o.allow, o.deny))
        .collect()
}

/// Lets every staff role into the Logs and Staff categories (owner decision 2026-11-16: "by default
/// every staff role sees all staff chats and log channels").
pub(crate) async fn staff_access(
    st: &AppState,
    guild: i64,
    config: &Value,
    staff: &[u64],
) -> Result<(), ApiError> {
    let chans = channels(st, guild).await?;
    let staff = &live_staff(staff, &roles(st, guild).await?);
    let logs = crate::ops::log_channel_ids(config);
    // Past a refused write, so one bad channel does not keep staff out of the rest.
    let mut last = Ok(());
    for (c, o) in staff_plan(&chans, staff, &logs) {
        if let Err(e) = put(st, c, &o).await {
            last = Err(e);
        }
    }
    last
}

/// Takes `role`'s overwrite off every channel that has one: the Staff role turned off keeps no
/// channel access. Where it let staff in, each of `keep` (the live staff permit roles) gets View
/// there first, so no step closes a channel to staff. Every write is tried; Err names how many
/// failed, so the caller keeps the feature on and the owner can try again.
pub(crate) async fn strip_role(
    st: &AppState,
    guild: i64,
    role: u64,
    keep: &[u64],
) -> Result<usize, ApiError> {
    let (mut failed, mut done, mut wait) = (0, 0, None);
    for c in channels(st, guild).await? {
        let Some(o) = c.overwrites.iter().find(|o| o.is_role && o.target == role) else {
            continue;
        };
        if o.allow & VIEW != 0 {
            let before = failed;
            for o in keep.iter().filter_map(|&r| with_allow(&c, r, VIEW)) {
                if let Err(e) = put(st, c.id, &o).await {
                    tracing::warn!(?e, guild, channel = c.id, "letting a staff role in failed");
                    failed += 1;
                    if let ApiError::Wait(w) = e {
                        wait = Some(w);
                    }
                }
            }
            if failed > before {
                continue;
            }
        }
        let at = format!("/channels/{}/permissions/{role}", c.id);
        match st.discord.call(Method::DELETE, &at, None).await {
            Ok(_) => done += 1,
            Err(e) => {
                tracing::warn!(
                    ?e,
                    guild,
                    channel = c.id,
                    "taking the Staff role off a channel failed"
                );
                failed += 1;
                wait = crate::discord::asked_to_wait(&e).or(wait);
            }
        }
    }
    if let Some(wait) = wait {
        return Err(ApiError::Wait(wait));
    }
    if failed > 0 {
        return Err(ApiError::BadRequest(format!(
            "Brim could not take the Staff role off {failed} channels, so it stays on. Check that Brim may manage those channels, then try again."
        )));
    }
    Ok(done)
}

/// The id of the category named `name` in Discord's channel list.
fn category_id(list: &Value, name: &str) -> Option<String> {
    list.as_array()
        .into_iter()
        .flatten()
        .find(|c| c["type"] == 4 && c["name"] == name)
        .and_then(|c| crate::sections::own(&c["id"]))
}

/// The Staff category, made or reused by [`category`]. A server set up with the old "Staff Chat"
/// category and no Staff one gets it renamed first (owner decision 2026-11-18), so nothing is made twice.
/// Renaming changes no overwrites: admin-chat and owner-chat keep their own.
async fn staff_category(
    st: &AppState,
    guild: i64,
    list: &mut Value,
    main: &[u64],
) -> Result<String, ApiError> {
    if category_id(list, STAFF_CATEGORY).is_none() {
        if let Some(old) = category_id(list, STAFF_CHAT_CATEGORY) {
            let body = json!({"name": STAFF_CATEGORY});
            st.discord
                .call(Method::PATCH, &format!("/channels/{old}"), Some(body))
                .await?;
            for c in list.as_array_mut().into_iter().flatten() {
                if c["id"] == old {
                    c["name"] = json!(STAFF_CATEGORY);
                }
            }
        }
    }
    category(st, guild, list, STAFF_CATEGORY, main).await
}

/// #staff-chat and "Staff Voice" in the Staff category (owner decision 2026-11-17, one category since
/// 11-18): private, and [`staff_access`] lets every staff role in. Channels made here are synced
/// with it. Returns the names of what it made.
pub(crate) async fn staff_lounge(
    st: &AppState,
    guild: i64,
    config: &Value,
) -> Result<Vec<&'static str>, ApiError> {
    let mut list = st
        .discord
        .call(Method::GET, &format!("/guilds/{guild}/channels"), None)
        .await?;
    let main = main_roles(config);
    let had = category_id(&list, STAFF_CATEGORY).or(category_id(&list, STAFF_CHAT_CATEGORY));
    let parent = staff_category(st, guild, &mut list, &main).await?;
    let old = category_id(&list, STAFF_CHAT_CATEGORY);
    let mut made = match had {
        Some(_) => vec![],
        None => vec![STAFF_CATEGORY],
    };
    for (name, kind) in [("staff-chat", 0), ("Staff Voice", VOICE)] {
        // One left in an old Staff Chat category next to a Staff one counts: no second copy.
        let exists = list.as_array().into_iter().flatten().any(|c| {
            let p = c["parent_id"].as_str();
            c["name"] == name
                && c["type"] == kind
                && (p == Some(&parent) || (p.is_some() && p == old.as_deref()))
        });
        if !exists && !staff_back(st, guild, &list, name, kind, &parent).await? {
            // No overwrites given: it takes the category's, so it is synced.
            let body = make::channel(name, kind, Access::Category, json!({"parent_id": parent}));
            crate::sections::create(st, guild, None, "channels", body).await?;
            made.push(name);
        }
    }
    Ok(made)
}

/// Whether the staff channel `name` that Brim made stands somewhere else, so no second one is made.
/// One that lost its category goes into `parent`; one that somebody put into another stays there.
async fn staff_back(
    st: &AppState,
    guild: i64,
    list: &Value,
    name: &str,
    kind: u8,
    parent: &str,
) -> Result<bool, ApiError> {
    let same = |c: &&Value| c["name"] == name && c["type"] == kind;
    let mut all = list.as_array().into_iter().flatten().filter(same);
    if all.clone().next().is_none() {
        return Ok(false);
    }
    let made = crate::auto_setup::made(&st.db, guild).await?.channels;
    let Some(c) = all.find(|c| c["id"].as_str().is_some_and(|i| made.contains(i))) else {
        return Ok(false);
    };
    if c["parent_id"].is_null() {
        let to = json!({"id": c["id"], "parent_id": parent, "lock_permissions": false});
        send_moves(st, guild, vec![to]).await;
    }
    Ok(true)
}

/// The optional chats in the Staff category: "admin-chat" for Admins and up, "owner-chat" for
/// the Owner role (the server owner and Extra Owners). One that exists is kept as it is.
pub(crate) async fn staff_chats(
    st: &AppState,
    guild: i64,
    config: &Value,
    wanted: [(&'static str, Vec<u64>); 2],
) -> Result<Vec<&'static str>, ApiError> {
    let wanted: Vec<_> = wanted.into_iter().filter(|(_, r)| !r.is_empty()).collect();
    if wanted.is_empty() {
        return Ok(vec![]);
    }
    let mut list = st
        .discord
        .call(Method::GET, &format!("/guilds/{guild}/channels"), None)
        .await?;
    // Listed raw: `category` reads the Discord JSON.
    let main = main_roles(config);
    let parent = staff_category(st, guild, &mut list, &main).await?;
    let mut made = vec![];
    for (name, roles) in wanted {
        let exists = list
            .as_array()
            .into_iter()
            .flatten()
            .any(|c| c["name"] == name && c["parent_id"].as_str() == Some(parent.as_str()));
        if exists || staff_back(st, guild, &list, name, 0, &parent).await? {
            continue;
        }
        let mut ows = vec![role(guild as u64, 0, VIEW), bot(st, BOT)];
        ows.extend(roles.iter().map(|&r| role(r, VIEW | SEND | HISTORY, 0)));
        let body = make::channel(name, 0, Access::Own(ows), json!({"parent_id": parent}));
        crate::sections::create(st, guild, None, "channels", body).await?;
        made.push(name);
    }
    Ok(made)
}

/// The Information category's overwrites: members (the main roles) read but do not write or
/// start threads, staff write and may mention @everyone, unverified members do not see it.
/// Information's overwrites. `open`: [`blocked`] says hiding it from members without a main role
/// would lock them out, so @everyone reads it (no write) until the standard set runs.
fn information_overwrites(
    st: &AppState,
    guild: i64,
    main: &[u64],
    staff: &[u64],
    open: bool,
) -> Vec<Value> {
    let everyone = match open {
        true => role(guild as u64, 0, SEND | THREADS),
        false => role(guild as u64, 0, VIEW),
    };
    let mut ows = vec![everyone, bot(st, BOT)];
    ows.extend(
        main.iter()
            .map(|&r| role(r, VIEW | HISTORY, SEND | THREADS)),
    );
    ows.extend(
        staff
            .iter()
            .map(|&r| role(r, VIEW | SEND | HISTORY | MENTION_EVERYONE, 0)),
    );
    ows
}

fn is_information(c: &ChannelImg) -> bool {
    c.kind == CATEGORY && c.name == INFORMATION
}

/// Whether `c` is the server's text or announcement channel `name`: capitals, emoji and signs around
/// the name do not count.
fn is_named(c: &ChannelImg, name: &str) -> bool {
    let plain = c.name.chars().filter(|x| x.is_alphanumeric());
    matches!(c.kind, 0 | 5) && plain.collect::<String>().to_lowercase() == name
}

/// Makes or reuses the Information category with #announcements and #rules (owner decision
/// 2026-11-16) and sets it as the golden channel's place in `config`. A reused category gets the
/// staff roles' access added. A server that has a rules or announcements channel anywhere gets no
/// second one. Returns the names of the channels it created.
pub(crate) async fn information(
    st: &AppState,
    guild: i64,
    config: &mut Value,
    staff: &[u64],
    moves: &mut Vec<Value>,
) -> Result<Vec<&'static str>, ApiError> {
    let (chans, roles) = (channels(st, guild).await?, roles(st, guild).await?);
    let staff = &live_staff(staff, &roles);
    let main = main_roles(config);
    // One that members cannot see is the server's own: it stays closed, and Brim makes another.
    let rules = Rules::load(st, guild, config, &roles, &chans).await?;
    let set = id_of(&config["catch"]["category"]);
    let l = || chans.iter().filter(|c| !closed(c, &rules.standard()));
    let existing = l()
        .find(|c| c.kind == CATEGORY && Some(c.id) == set)
        .or_else(|| l().find(|c| is_information(c)));
    let mut made = vec![];
    let cat = match existing {
        Some(c) => {
            // The synced channels too, so #announcements and #rules stay synced.
            let synced = synced_children(&chans, c);
            for ch in std::iter::once(c).chain(synced) {
                for o in staff
                    .iter()
                    .filter_map(|&r| with_allow(ch, r, VIEW | SEND | HISTORY | MENTION_EVERYONE))
                {
                    put(st, ch.id, &o).await?;
                }
            }
            // A reused one moves to the top too (owner decision 2026-11-17).
            moves.push(json!({"id": c.id.to_string(), "position": 0}));
            c.id.to_string()
        }
        None => {
            let open = blocked(st, guild, config).await?.is_some();
            let ows = information_overwrites(st, guild, &main, staff, open);
            // At the top of the list, below the channels without a category (owner decision 2026-11-17).
            let body = make::channel(
                INFORMATION,
                CATEGORY,
                Access::Own(ows),
                json!({"position": 0}),
            );
            made.push(INFORMATION);
            crate::sections::create(st, guild, None, "channels", body).await?
        }
    };
    let info = st.discord.known(&format!("/guilds/{guild}")).await?;
    for name in ["announcements", "rules"] {
        let there = chans.iter().any(|c| is_named(c, name));
        // A Community server has picked its rules channel, whatever its name is.
        let picked = name == "rules" && info["rules_channel_id"].is_string();
        if !there && !picked {
            // No overwrites given: a new channel takes its category's, so it is synced.
            let body = make::channel(name, 0, Access::Category, json!({"parent_id": cat}));
            crate::sections::create(st, guild, None, "channels", body).await?;
            made.push(name);
        }
    }
    config["catch"]["category"] = json!(cat);
    Ok(made)
}

/// Discord's most channels in one category.
const FULL: usize = 50;

/// Where the channels outside a category go: into "Text Channels" or, voice and stage, "Voice
/// Channels" (each reused by name or made), as many as fit in it; the others stay where they are.
struct Shelves<'a> {
    /// The category's name, its id when it is there, and the channels that go into it.
    go: Vec<(&'static str, Option<u64>, Vec<&'a ChannelImg>)>,
    stay: Vec<&'a ChannelImg>,
}

fn shelves<'a>(chans: &[ChannelImg], loose: Vec<&'a ChannelImg>) -> Shelves<'a> {
    let (voice, text): (Vec<_>, Vec<_>) = loose
        .into_iter()
        .partition(|c| matches!(c.kind, VOICE | STAGE));
    let mut out = Shelves {
        go: vec![],
        stay: vec![],
    };
    for (name, mut l) in [(TEXT_CATEGORY, text), (VOICE_CATEGORY, voice)] {
        let cat = chans
            .iter()
            .filter(|c| c.kind == CATEGORY && c.name == name)
            .map(|c| c.id)
            .min();
        let inside = |cat| chans.iter().filter(|c| c.parent == Some(cat)).count();
        let room = FULL.saturating_sub(cat.map_or(0, inside));
        out.stay.extend(l.split_off(l.len().min(room)));
        if !l.is_empty() {
            out.go.push((name, cat, l));
        }
    }
    out
}

/// Puts the channels without a category into one ([`Shelves`]), so only the verification channel
/// sits above the categories (owner decision 2026-11-17). The golden channel goes to Information
/// instead. They keep their overwrites; the standard set makes them verified-only when it may run.
/// Returns the categories it made and the names of the channels that found no room.
pub(crate) async fn sort_loose(
    st: &AppState,
    guild: i64,
    config: &Value,
    moves: &mut Vec<Value>,
) -> Result<(Vec<&'static str>, Vec<String>), ApiError> {
    let chans = channels(st, guild).await?;
    let all = shelves(&chans, loose_of(st, guild, config, &chans).await?);
    let mut made = vec![];
    for (name, cat, loose) in all.go {
        let cat = match cat {
            Some(c) => c.to_string(),
            None => {
                made.push(name);
                let body = make::channel(name, CATEGORY, Access::Own(vec![]), json!({}));
                crate::sections::create(st, guild, None, "channels", body).await?
            }
        };
        moves.extend(
            loose.iter().map(
                |c| json!({"id": c.id.to_string(), "parent_id": cat, "lock_permissions": false}),
            ),
        );
    }
    let stay = all.stay.iter().map(|c| c.name.clone()).collect();
    Ok((made, stay))
}

/// How many channels sit outside a category that Auto Setup would move (`sort_loose`).
pub(crate) async fn loose(st: &AppState, guild: i64, config: &Value) -> Result<usize, ApiError> {
    let chans = channels(st, guild).await?;
    loose_in(st, guild, config, &chans).await
}

/// [`loose`] on channels read already (the Overview row).
pub(crate) async fn loose_in(
    st: &AppState,
    guild: i64,
    config: &Value,
    chans: &[ChannelImg],
) -> Result<usize, ApiError> {
    let all = shelves(chans, loose_of(st, guild, config, chans).await?);
    Ok(all.go.iter().map(|x| x.2.len()).sum())
}

/// The channels outside a category that `sort_loose` moves: not the verification, golden or ticket
/// log channel (each has its own place), never a channel Brim made for itself (a lock's
/// channel, a form's channel, an open ticket or a temporary voice channel), and never a channel
/// that Channel Setup places outside a category on purpose ([`kept_loose`]).
async fn loose_of<'a>(
    st: &AppState,
    guild: i64,
    config: &Value,
    chans: &'a [ChannelImg],
) -> Result<Vec<&'a ChannelImg>, ApiError> {
    let stay = [
        id_of(&config["verification"]["channel"]),
        id_of(&config["catch"]["channel"]),
        // Moved into Logs by `sections::logs_back`, as the log channels that Brim made.
        id_of(&config["tickets"]["log_channel"]),
    ];
    let mut own = crate::layout::own_channels(&st.db, guild).await?;
    let lost = crate::sections::lost_logs(st, guild, config, chans).await?;
    own.extend(lost.into_iter().map(|c| c.0));
    let saved = brim_core::push::layout::base(&st.db, guild).await?;
    let (draft, _) = crate::channels::load(st, guild).await?;
    let kept = kept_loose(saved.as_ref().map(|(_, img)| img), &draft);
    Ok(chans
        .iter()
        .filter(|c| c.parent.is_none() && c.kind != CATEGORY)
        .filter(|c| !stay.contains(&Some(c.id)) && !own.contains(&c.id) && !kept.contains(&c.id))
        .collect())
}

/// The channels that Channel Setup places outside a category on purpose: the waiting draft sets
/// no category for them, or, when the draft does not move them, the saved layout has them
/// outside a category. A draft that puts a channel into a category wins over the saved layout.
fn kept_loose(
    saved: Option<&brim_antinuke::Image>,
    draft: &brim_core::push::channels::Draft,
) -> std::collections::HashSet<u64> {
    let moved = |id: u64| {
        draft
            .items
            .get(&id.to_string())
            .and_then(|i| i.parent.as_ref())
    };
    let from_saved = saved
        .into_iter()
        .flat_map(|img| &img.channels)
        .filter(|c| c.parent.is_none() && c.kind != CATEGORY && moved(c.id).is_none())
        .map(|c| c.id);
    let from_draft = draft
        .items
        .iter()
        .filter(|(_, i)| matches!(i.parent, Some(None)))
        .filter_map(|(k, _)| k.parse().ok());
    from_saved.chain(from_draft).collect()
}

/// The changes that make an Information channel verified-only and read-only: the main roles
/// and the bot roles (Brim's among them, so it never loses its own channel) get View and
/// History, the main roles lose Send and threads unless they allow them or @everyone denies
/// them already, then @everyone loses View, last, so a refused write never leaves it hidden from
/// everyone. Also when @everyone is kept out already: a category made while another main role
/// was set lets no current member in (the test server, 2026-11-17). Empty without a main role.
fn info_overwrites(c: &ChannelImg, guild: u64, main: &[u64], bots: &[u64]) -> Vec<OverwriteImg> {
    if main.is_empty() {
        return vec![];
    }
    let everyone = role_overwrite(c, guild);
    let mut out = vec![];
    for &r in main.iter().chain(bots) {
        let o = role_overwrite(c, r);
        let mute = match main.contains(&r) {
            true => (SEND | THREADS) & !(o.allow | everyone.deny),
            false => 0,
        };
        let allow = (o.allow | VIEW | HISTORY) & !mute;
        let deny = (o.deny & !(VIEW | HISTORY)) | mute;
        if (allow, deny) != (o.allow, o.deny) {
            out.push(OverwriteImg { allow, deny, ..o });
        }
    }
    if everyone.deny & VIEW == 0 {
        out.push(OverwriteImg {
            allow: everyone.allow & !VIEW,
            deny: everyone.deny | VIEW,
            ..everyone
        });
    }
    out
}

/// The roles verification gives (`verify_roles_of`: the main roles when it names none).
fn given_roles(config: &Value) -> Vec<u64> {
    ids(&Value::from(brim_automod::join::verify_roles_of(config)))
}

/// The changes that hide the verification channel from verified members (owner decision 2026-11-17):
/// each role verification gives is denied View. A channel set up before that role existed has
/// no such overwrite.
fn verify_overwrites(c: &ChannelImg, guild: u64, given: &[u64]) -> Vec<OverwriteImg> {
    given
        .iter()
        // @everyone's own id would hide it from the members who must verify.
        .filter(|&&r| r != guild)
        .map(|&r| role_overwrite(c, r))
        .filter(|o| o.deny & VIEW == 0)
        .map(|o| OverwriteImg {
            allow: o.allow & !VIEW,
            deny: o.deny | VIEW,
            ..o
        })
        .collect()
}

/// Applies [`verify_overwrites`] to the verification channel. Returns the channel of each overwrite
/// that it could not set.
pub(crate) async fn verify_access(
    st: &AppState,
    guild: i64,
    config: &Value,
) -> Result<Vec<u64>, ApiError> {
    // Only while verification gives a main role: then the roles it gives mean verified.
    let Some(id) =
        id_of(&config["verification"]["channel"]).filter(|_| config_gate(config).is_none())
    else {
        return Ok(vec![]);
    };
    let chans = channels(st, guild).await?;
    let Some(c) = chans.iter().find(|c| c.id == id) else {
        return Ok(vec![]);
    };
    let given = alive(&given_roles(config), &roles(st, guild).await?);
    let mut failed = vec![];
    for o in verify_overwrites(c, guild as u64, &given) {
        if put(st, id, &o).await.is_err() {
            failed.push(id);
        }
    }
    Ok(failed)
}

/// Everyone gets an allow of their own to see and read the verification channel, for when @everyone
/// has no permissions left: a new member who cannot see the channel cannot verify. An error when
/// Discord refuses it.
pub(crate) async fn open_door(st: &AppState, guild: i64, config: &Value) -> Result<(), ApiError> {
    if !crate::overview::on(config, "verification") {
        return Ok(());
    }
    let chans = channels(st, guild).await?;
    let Some(c) = find_verify(&chans, config) else {
        return Ok(());
    };
    let o = role_overwrite(c, guild as u64);
    if o.allow & (VIEW | HISTORY) == VIEW | HISTORY {
        return Ok(());
    }
    let o = OverwriteImg {
        allow: o.allow | VIEW | HISTORY,
        deny: o.deny & !(VIEW | HISTORY),
        ..o
    };
    put(st, c.id, &o).await.map(drop)
}

/// Information and every channel in it but the golden channel, which [`move_catch`] handles.
fn info_channels<'a>(chans: &'a [ChannelImg], cat: u64, config: &Value) -> Vec<&'a ChannelImg> {
    let catch = id_of(&config["catch"]["channel"]);
    chans
        .iter()
        .filter(|c| {
            (c.id == cat && c.kind == CATEGORY) || (c.parent == Some(cat) && Some(c.id) != catch)
        })
        .collect()
}

/// Makes Information verified-only ([`info_overwrites`]), for one made open while [`blocked`].
/// Callers check [`blocked`] first. Returns the channel of each overwrite that it could not set.
pub(crate) async fn info_access(
    st: &AppState,
    guild: i64,
    config: &Value,
    staff: &[u64],
) -> Result<Vec<u64>, ApiError> {
    let Some(cat) = id_of(&config["catch"]["category"]) else {
        return Ok(vec![]);
    };
    let get = |p: String| async move { st.discord.call(Method::GET, &p, None).await };
    let (roles, list) = (
        get(format!("/guilds/{guild}/roles")).await?,
        get(format!("/guilds/{guild}/channels")).await?,
    );
    let img = crate::recovery::live_image(guild, &roles, &list);
    let mut rules = Rules::load(st, guild, config, &img.roles, &img.channels).await?;
    // A main role that was deleted in Discord gets no write.
    rules.main = alive(&rules.main, &img.roles);
    let staff = live_staff(staff, &img.roles);
    let mut failed = vec![];
    for ch in info_channels(&img.channels, cat, config) {
        // Staff first: the main roles lose Send here, and staff hold a main role too.
        let staff_in = staff
            .iter()
            .filter_map(|&r| with_allow(ch, r, VIEW | SEND | HISTORY | MENTION_EVERYONE));
        // A refused staff write (Brim may lack Mention @everyone there) must not keep the
        // members out of Information, so only the member and bot writes stop the channel.
        for o in staff_in {
            if put(st, ch.id, &o).await.is_err() {
                failed.push(ch.id);
            }
        }
        for o in rules.info(ch) {
            if put(st, ch.id, &o).await.is_err() {
                failed.push(ch.id);
                // @everyone's deny comes last: skip it when a role could not be let in.
                break;
            }
        }
    }
    Ok(failed)
}

/// Sends channel moves with as few `PATCH /guilds/{guild}/channels` as Discord takes: it refuses a
/// list that puts more than one channel into another category (code 40009), so each of those goes
/// alone and the places go in one call. Best effort: the setup goes on when Discord refuses. Returns
/// whether the moves were made.
pub(crate) async fn send_moves(st: &AppState, guild: i64, moves: Vec<Value>) -> bool {
    let path = format!("/guilds/{guild}/channels");
    let (parents, places): (Vec<_>, Vec<_>) = moves
        .into_iter()
        .partition(|m| m.get("parent_id").is_some());
    let mut calls: Vec<Value> = parents.into_iter().map(|m| json!([m])).collect();
    if !places.is_empty() {
        calls.push(json!(places));
    }
    let mut all = true;
    for c in calls {
        all &= patch(st, &path, guild, c).await;
    }
    all
}

async fn patch(st: &AppState, path: &str, guild: i64, list: Value) -> bool {
    let r = st.discord.call(Method::PATCH, path, Some(list)).await;
    if let Err(e) = &r {
        tracing::warn!(?e, guild, "moving channels failed");
    }
    r.is_ok()
}

/// The verification channel goes first in the list, out of any category (owner decision 2026-11-17).
/// It keeps its own overwrites.
pub(crate) fn verification_first(config: &Value, moves: &mut Vec<Value>) {
    if let Some(id) = config["verification"]["channel"].as_str() {
        moves.push(json!({"id": id, "parent_id": null, "position": 0, "lock_permissions": false}));
    }
}

/// The golden channel's overwrites inside Information: only verified members (the main roles)
/// see it, and they may write there, so a hacked account that spams every channel is caught.
/// Merged into `c`'s overwrites when it exists; @everyone's is the bot's own and is replaced.
fn catch_overwrites(
    st: &AppState,
    guild: i64,
    main: &[u64],
    c: Option<&ChannelImg>,
) -> Vec<OverwriteImg> {
    let old = |id| c.map(|c| role_overwrite(c, id));
    let merge = |id, allow: u64, deny: u64| {
        let o = old(id).unwrap_or(OverwriteImg {
            target: id,
            is_role: true,
            allow: 0,
            deny: 0,
        });
        OverwriteImg {
            allow: o.allow | allow,
            deny: (o.deny | deny) & !allow,
            ..o
        }
    };
    let me: u64 = st.discord.client_id.parse().unwrap_or_default();
    let bot = c
        .and_then(|c| {
            c.overwrites
                .iter()
                .find(|o| !o.is_role && o.target == me)
                .cloned()
        })
        .unwrap_or(OverwriteImg {
            target: me,
            is_role: false,
            allow: 0,
            deny: 0,
        });
    let mut ows = vec![
        OverwriteImg {
            target: guild as u64,
            is_role: true,
            allow: 0,
            deny: VIEW | CATCH_DENY,
        },
        OverwriteImg {
            allow: bot.allow | BOT_CATCH,
            deny: bot.deny & !BOT_CATCH,
            ..bot
        },
    ];
    ows.extend(main.iter().map(|&r| merge(r, CATCH_ALLOW, CATCH_DENY)));
    ows
}

/// Whether the golden channel is hidden from @everyone, as [`catch_overwrites`] makes it.
fn catch_hidden(c: &ChannelImg, guild: i64) -> bool {
    role_overwrite(c, guild as u64).deny & VIEW != 0
}

/// The parent and overwrites that make a new golden channel at the bottom of Information, when
/// it exists and [`config_gate`] allows hiding it from members without a main role.
pub(crate) async fn new_catch_place(
    st: &AppState,
    guild: i64,
    config: &Value,
) -> Result<Option<(String, Vec<Value>)>, ApiError> {
    let Some(cat) = id_of(&config["catch"]["category"]).filter(|_| config_gate(config).is_none())
    else {
        return Ok(None);
    };
    let chans = channels(st, guild).await?;
    if !chans.iter().any(|c| c.id == cat && c.kind == CATEGORY) {
        return Ok(None);
    }
    let ows = catch_overwrites(st, guild, &main_roles(config), None)
        .iter()
        .map(|o| {
            let mut b = crate::ops::overwrite_body(o);
            b["id"] = json!(o.target.to_string());
            b
        })
        .collect();
    Ok(Some((cat.to_string(), ows)))
}

/// Moves the set golden channel to the bottom of Information and gives it the member write
/// access (verified members only, owner decision 2026-11-17). Runs after the commit that stores the
/// category, so the bot's keeper does not move it back to the top. The access only when
/// [`blocked`] allows it; otherwise it moves with its own overwrites. Returns why its
/// access stayed, None when done or nothing to do.
pub(crate) async fn move_catch(
    st: &AppState,
    guild: i64,
    config: &Value,
    moves: &mut Vec<Value>,
) -> Result<Option<String>, ApiError> {
    let (Some(ch), Some(cat)) = (
        id_of(&config["catch"]["channel"]),
        id_of(&config["catch"]["category"]),
    ) else {
        return Ok(None);
    };
    let chans = channels(st, guild).await?;
    let Some(me) = chans.iter().find(|c| c.id == ch) else {
        return Ok(None);
    };
    let placed = me.parent == Some(cat);
    let shown = st.discord.onboarding_channels(guild).await.contains(&ch);
    let main = alive(&main_roles(config), &roles(st, guild).await?);
    let seen = |r: &u64| role_overwrite(me, *r).allow & VIEW != 0;
    if placed && (shown || (catch_hidden(me, guild) && main.iter().all(seen))) {
        // Done already; the bot keeps it at the bottom.
        return Ok(None);
    }
    // Blocked, it still goes to Information (only the verification channel stays on top,
    // Owner decision 2026-11-17) but keeps its own overwrites, so members without a role still see it.
    let why = blocked(st, guild, config).await?;
    if why.is_none() {
        let all = catch_overwrites(st, guild, &main, Some(me));
        // Discord keeps a channel of Onboarding open.
        for o in all
            .into_iter()
            .filter(|o| !shown || o.target != guild as u64)
        {
            put(st, ch, &o).await?;
        }
    }
    if placed {
        return Ok(why);
    }
    let spot = |c: &ChannelImg| (c.id, c.parent, c.position);
    let others: Vec<_> = chans.iter().map(spot).collect();
    if let Some(pos) = brim_core::sections::bottom_position(&others, spot(me), cat) {
        moves.push(json!({"id": ch.to_string(), "parent_id": cat.to_string(), "position": pos, "lock_permissions": false}));
    }
    Ok(why)
}

/// Lifts every role's deny of Attach Files in the golden channel, for the Overview row
/// `catch_files`; the other bits of each overwrite stay.
pub(crate) async fn allow_catch_files(
    st: &AppState,
    guild: i64,
    config: &Value,
) -> Result<(), ApiError> {
    let Some(ch) = id_of(&config["catch"]["channel"]) else {
        return Ok(());
    };
    let chans = channels(st, guild).await?;
    let Some(c) = chans.iter().find(|c| c.id == ch) else {
        return Ok(());
    };
    for o in c
        .overwrites
        .iter()
        .filter(|o| o.is_role && o.deny & ATTACH != 0)
    {
        put(
            st,
            ch,
            &OverwriteImg {
                // A role that sees the channel gets files allowed, as a new golden channel does.
                allow: if o.deny & VIEW == 0 {
                    o.allow | ATTACH
                } else {
                    o.allow
                },
                deny: o.deny & !ATTACH,
                ..o.clone()
            },
        )
        .await?;
    }
    Ok(())
}

/// Channels with their own access set by Brim: logs, verification, catch, Information and
/// tickets. [`plan`] leaves them, and the channels inside a listed category, alone.
fn own_access(config: &Value) -> Vec<u64> {
    let mut skip = crate::ops::log_channel_ids(config);
    skip.extend(
        [
            &config["verification"]["channel"],
            &config["catch"]["channel"],
            &config["catch"]["category"],
        ]
        .into_iter()
        .filter_map(id_of),
    );
    skip.extend(
        crate::tickets::categories(config)
            .into_iter()
            .filter_map(|c| c.parse::<u64>().ok()),
    );
    skip
}

fn find_verify<'a>(chans: &'a [ChannelImg], config: &Value) -> Option<&'a ChannelImg> {
    let id = id_of(&config["verification"]["channel"])?;
    chans.iter().find(|c| c.id == id)
}

/// The bot and the quarantine role: their overwrites do not make a channel one with its own access.
fn known(st: &AppState, config: &Value) -> Vec<u64> {
    st.discord
        .client_id
        .parse()
        .ok()
        .into_iter()
        .chain(id_of(&config["antinuke"]["quarantine_role"]))
        .collect()
}

/// The categories that are for staff by plan: a setup makes them private.
const STAFF: [&str; 3] = ["Logs", STAFF_CATEGORY, STAFF_CHAT_CATEGORY];

/// What the standard set needs to know about a server ([`Standard`]): one definition for a setup,
/// the Overview row, its Fix and Information.
pub(crate) struct Rules {
    guild: u64,
    main: Vec<u64>,
    bots: Vec<u64>,
    /// Managed roles of no bot ([`other_managed`]).
    other: Vec<u64>,
    known: Vec<u64>,
    skip: Vec<u64>,
    seen: bool,
    brims: Vec<u64>,
    members: Vec<(u64, u64)>,
    /// The quarantine channel is closed by plan, so nobody has to hear it.
    quarantine: Option<u64>,
    onboarding: Vec<u64>,
}

impl Rules {
    pub(crate) async fn load(
        st: &AppState,
        guild: i64,
        config: &Value,
        roles: &[RoleImg],
        chans: &[ChannelImg],
    ) -> Result<Rules, ApiError> {
        let (g, main, skip) = (guild as u64, main_roles(config), own_access(config));
        let other = other_managed(roles);
        let mut known = known(st, config);
        known.extend(&other);
        let gone = |r: u64| !roles.iter().any(|x| x.id == r);
        let made = crate::auto_setup::made(&st.db, guild).await?;
        // Information is of Brim only when Brim made it, or when it was open before (below).
        let info = id_of(&config["catch"]["category"]);
        let mut brims = skip.clone();
        brims.retain(|c| Some(*c) != info);
        // Another main role gets every channel that Brim opened for the first.
        brims.extend(made.open.keys());
        brims.extend(made.channels.iter().filter_map(|c| c.parse::<u64>().ok()));
        // Open to a role that was deleted since, or that is no main role any more and still sees the
        // channel: what it was denied is known.
        let moved = |c: u64, r: u64| {
            let c = chans.iter().find(|x| x.id == c);
            !main.contains(&r) && c.is_some_and(|c| role_overwrite(c, r).allow & VIEW != 0)
        };
        let left = |c: u64, r: u64| gone(r) || moved(c, r);
        let open = made.open.iter().filter(|(c, (r, _))| left(**c, *r));
        let mut members: Vec<(u64, u64)> = open.map(|(c, (_, deny))| (*c, *deny)).collect();
        let voice = &config["voice"];
        if voice["made"] == true {
            let l = voice["creators"].as_array().into_iter().flatten();
            brims.extend(l.filter_map(|c| id_of(&c["channel"])));
            brims.extend(id_of(&voice["category"]));
        }
        // Open in the saved layout, to @everyone or to every main role of then: a channel that only
        // some of them saw was not for all members.
        if let Some((_, img, at, _)) = brim_core::push::layout::newest(&st.db, guild).await? {
            let then: Option<Value> = sqlx::query_scalar(
                "select config->'lockdown'->'main_roles' from guild_config where guild_id = $1
                 order by created_at > $2, abs(extract(epoch from created_at - $2)) limit 1",
            )
            .bind(guild)
            .bind(at)
            .fetch_optional(&st.db)
            .await?
            .flatten();
            let then = ids(&then.unwrap_or_default());
            let sees = |c: &ChannelImg, r: &[u64]| is_public(c, &img.roles, g, r);
            let all = |c: &&ChannelImg| {
                sees(c, &[]) || (!then.is_empty() && then.iter().all(|r| sees(c, &[*r])))
            };
            for c in img.channels.iter().filter(all) {
                brims.push(c.id);
                let mut l = then.iter().filter(|r| left(c.id, **r));
                let lost =
                    l.find_map(|r| Some(role_overwrite(c, *r)).filter(|o| o.allow & VIEW != 0));
                members.extend(lost.map(|o| (c.id, o.deny)));
            }
        }
        // Information is for members by plan, with its synced channels.
        for c in chans
            .iter()
            .filter(|c| Some(c.id) == info || is_information(c))
        {
            if brims.contains(&c.id) || made.open.contains_key(&c.id) {
                brims.push(c.id);
                let all = synced_children(chans, c).into_iter().chain([c]);
                members.extend(all.map(|c| (c.id, 0)));
            }
        }
        Ok(Rules {
            guild: g,
            seen: seen_by_role(roles, g, &main),
            bots: bot_roles(roles),
            onboarding: st.discord.onboarding_channels(guild).await,
            main,
            other,
            known,
            skip,
            brims,
            members,
            quarantine: id_of(&config["antinuke"]["quarantine_channel"]),
        })
    }

    fn standard(&self) -> Standard<'_> {
        Standard {
            guild: self.guild,
            main_roles: &self.main,
            bot_roles: &self.bots,
            known: &self.known,
            skip: &self.skip,
            seen: self.seen,
            brims: &self.brims,
            members: &self.members,
            onboarding: &self.onboarding,
        }
    }

    /// The changes that make a channel of Information verified-only, as [`info_overwrites`].
    fn info(&self, c: &ChannelImg) -> Vec<OverwriteImg> {
        if self.main.is_empty() || closed(c, &self.standard()) {
            return vec![];
        }
        if self.onboarding.contains(&c.id) {
            return onboarding_overwrite(c, self.guild).into_iter().collect();
        }
        info_overwrites(c, self.guild, &self.main, &self.bots)
    }

    /// The names of the channels that stay [`closed`]; a closed category stands for those in it.
    fn closed(&self, chans: &[ChannelImg]) -> Vec<String> {
        let s = self.standard();
        let shut: HashSet<u64> = chans
            .iter()
            .filter(|c| closed(c, &s))
            .map(|c| c.id)
            .collect();
        let inside = |c: &ChannelImg, l: &dyn Fn(u64) -> bool| c.parent.is_some_and(l);
        chans
            .iter()
            .filter(|c| shut.contains(&c.id) && !inside(c, &|p| shut.contains(&p)))
            .filter(|c| !self.skip.contains(&c.id) && !inside(c, &|p| self.skip.contains(&p)))
            .filter(|c| !(c.kind == CATEGORY && STAFF.contains(&c.name.as_str())))
            .filter(|c| Some(c.id) != self.quarantine)
            .map(|c| c.name.clone())
            .collect()
    }
}

/// The channels that a setup does not hide or open, by name.
pub(crate) struct Stays {
    /// Closed to members.
    pub closed: Vec<String>,
    /// Open to everyone, by Discord Onboarding.
    pub shown: Vec<String>,
    /// Open to everyone, because they have their own access.
    pub open: Vec<String>,
}

/// What a setup says before it starts about the channels it leaves as they are.
pub(crate) async fn stays(st: &AppState, guild: i64, config: &Value) -> Result<Stays, ApiError> {
    let (roles, chans) = (roles(st, guild).await?, channels(st, guild).await?);
    let rules = Rules::load(st, guild, config, &roles, &chans).await?;
    let named = |f: &dyn Fn(&ChannelImg) -> bool| -> Vec<String> {
        let l = chans.iter().filter(|c| f(c));
        l.map(|c| c.name.clone()).collect()
    };
    let shown = |c: &ChannelImg| rules.onboarding.contains(&c.id);
    let door = id_of(&config["verification"]["channel"]);
    Ok(Stays {
        closed: rules.closed(&chans),
        shown: named(&shown),
        open: named(&|c| {
            let may = brim_antinuke::reach::perms_in(c, &roles, guild as u64, &[], None);
            c.kind != CATEGORY && Some(c.id) != door && !shown(c) && may & VIEW != 0
        }),
    })
}

/// The channels that let in who holds `held`: they may write in a text channel, or connect to a
/// voice channel. A server whose members may only read lets them in where they see a channel. The
/// verification and golden channels let nobody in.
fn doors<'a>(
    guild: u64,
    config: &Value,
    roles: &[RoleImg],
    chans: &'a [ChannelImg],
    held: &[u64],
) -> Vec<&'a ChannelImg> {
    let own = ["verification", "catch"].map(|s| id_of(&config[s]["channel"]));
    let info = id_of(&config["catch"]["category"]);
    let base = roles
        .iter()
        .filter(|r| r.id == guild || held.contains(&r.id));
    let base = base.fold(0, |p, r| p | r.permissions);
    let reads = base & VIEW != 0 && base & SEND == 0;
    let lets = |c: &&ChannelImg| {
        let may = brim_antinuke::reach::perms_in(c, roles, guild, held, None);
        // Voice and stage channels.
        let talk = if matches!(c.kind, 2 | 13) {
            CONNECT
        } else {
            SEND
        };
        let read = reads && (info.is_none() || c.parent != info);
        c.kind != CATEGORY
            && !own.contains(&Some(c.id))
            && may & VIEW != 0
            && (may & talk != 0 || read)
    };
    chans.iter().filter(lets).collect()
}

/// What [`other_way_in`] found.
pub(crate) struct Other {
    /// The role that verification gives.
    pub role: String,
    /// A role that opens the channels and that Brim may not give as it is.
    pub ping: Option<String>,
    /// The channels, when each role opens only one: the one real channel of a small server, or a
    /// private room. Only a person knows which.
    pub rooms: Vec<String>,
}

/// The role that verification gives, when it opens none of the server's own channels and another
/// role of the server does: the members get in with that one. Also before a setup made anything,
/// on the picture it planned. A role for staff, or one with a dangerous permission, is no such role;
/// Mention @everyone alone is common on a role for all members.
pub(crate) async fn other_way_in(
    st: &AppState,
    guild: i64,
    config: &Value,
    roles: &[RoleImg],
    chans: &[ChannelImg],
) -> Result<Option<Other>, ApiError> {
    let held = alive(&given_roles(config), roles);
    let Some(role) = roles.iter().find(|r| held.contains(&r.id)) else {
        return Ok(None);
    };
    if !crate::overview::on(config, "verification") {
        return Ok(None);
    }
    let g = guild as u64;
    let quarantine = id_of(&config["antinuke"]["quarantine_role"]);
    let hidden =
        |c: &&ChannelImg| brim_antinuke::reach::perms_in(c, roles, g, &held, None) & VIEW == 0;
    // With the role that verification gives, which can hold what @everyone had.
    let opens = |r: &RoleImg| {
        let mut l = doors(
            g,
            config,
            roles,
            chans,
            &[held.as_slice(), &[r.id]].concat(),
        );
        l.retain(hidden);
        l
    };
    let plain = |r: &&RoleImg| {
        r.id != g
            && !r.managed
            && !held.contains(&r.id)
            && r.permissions & brim_antinuke::STAFF_DANGEROUS == 0
            && Some(r.id) != quarantine
    };
    let l = roles.iter().filter(plain).map(|r| (r.id, opens(r)));
    let l: Vec<_> = l.filter(|(_, l)| !l.is_empty()).collect();
    if l.is_empty() {
        return Ok(None);
    }
    let made = crate::auto_setup::made(&st.db, guild).await?.channels;
    let own = |c: &&ChannelImg| {
        let id = c.id.to_string();
        !made.contains(&id) && !crate::plan::is_temp(&id)
    };
    if doors(g, config, roles, chans, &held).iter().any(own) {
        return Ok(None);
    }
    let staff = brim_core::permits::all_staff_roles(&st.db, guild).await?;
    let mut ways = vec![];
    for (r, l) in l.iter().filter(|(r, _)| !staff.contains(&(*r as i64))) {
        let l: Vec<_> = l.iter().filter(|c| own(c)).map(|c| c.id).collect();
        if !l.is_empty() {
            ways.push((r, l));
        }
    }
    if ways.is_empty() {
        return Ok(None);
    }
    let ping = roles.iter().find(|r| {
        r.permissions & brim_antinuke::MENTION_EVERYONE != 0 && ways.iter().any(|w| *w.0 == r.id)
    });
    let one = ways.iter().all(|w| w.1.len() == 1);
    let rooms = chans
        .iter()
        .filter(|c| one && ways.iter().any(|w| w.1.contains(&c.id)));
    Ok(Some(Other {
        role: role.name.clone(),
        ping: ping.map(|r| r.name.clone()),
        rooms: rooms.map(|c| c.name.clone()).collect(),
    }))
}

/// The role with which, or without which, a new member gets nowhere, where Brim closed the channels to
/// everyone else. With verification off nothing gives the main role. With verification on, the role it
/// gives opens no channel, as when another role was picked after the setup. The one rule for the
/// Overview rows, what a setup says before it starts and what counts as on after it. A server that lets its members in by itself is none of Brim's.
pub(crate) async fn shut_out(
    st: &AppState,
    guild: i64,
    config: &Value,
    roles: &[RoleImg],
    chans: &[ChannelImg],
) -> Result<Option<String>, ApiError> {
    let main = main_roles(config);
    let on = crate::overview::on(config, "verification");
    let held = match on {
        true => alive(&given_roles(config), roles),
        false => vec![],
    };
    let find = |l: &[u64]| roles.iter().find(|r| l.contains(&r.id));
    let Some(role) = find(if on { &held } else { &main }) else {
        return Ok(None);
    };
    let gets_in = |held: &[u64]| !doors(guild as u64, config, roles, chans, held).is_empty();
    let other = other_way_in(st, guild, config, roles, chans)
        .await?
        .is_some();
    let shut = match on {
        true => other || !gets_in(&held),
        false => gets_in(&[role.id]),
    };
    if !shut || gets_in(&[]) {
        return Ok(None);
    }
    let made = crate::auto_setup::made(&st.db, guild).await?;
    if on {
        // Information is to read, so it says nothing about a way in.
        let info = id_of(&config["catch"]["category"]);
        let lost = |c: &ChannelImg| {
            let read = info.is_some() && c.parent == info;
            c.kind != CATEGORY && !read && made.open.contains_key(&c.id)
        };
        return Ok((other || chans.iter().any(lost)).then(|| role.name.clone()));
    }
    let ours = |id: &u64| made.open.get(id).is_some_and(|(r, _)| main.contains(r));
    let ours = made.roles.contains(&role.id.to_string()) || chans.iter().any(|c| ours(&c.id));
    Ok(ours.then(|| role.name.clone()))
}

/// What stands in the way of a setup though the server is not locked: a lock on a channel, or one
/// that ends now. [`blocked`] would refuse the last step for it. With the one thing to do.
pub(crate) async fn held_channels(
    st: &AppState,
    guild: i64,
    chans: &[ChannelImg],
) -> Result<Option<(String, &'static str)>, ApiError> {
    let locks: Vec<(Option<String>, bool)> = sqlx::query_as(
        "select snapshot->'kind'->>'Channel', state = 'unlocking' from lock_snapshots
         where guild_id = $1 order by created_at",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    if locks.iter().any(|l| l.1) {
        return Ok(Some((
            "Brim is ending a lock now.".into(),
            "Wait a few minutes until it has ended. Then press Check again.",
        )));
    }
    // A lock of the server refuses every start (`sections::not_protecting`).
    let names: Vec<String> = locks
        .iter()
        .filter_map(|l| l.0.as_ref()?.parse::<u64>().ok())
        .map(|id| {
            let c = chans.iter().find(|c| c.id == id);
            c.map_or("a deleted channel".into(), |c| format!("#{}", c.name))
        })
        .collect();
    Ok((!names.is_empty()).then(|| {
        (
            format!("Brim locked {}. Setup sets who may see and write there, and the unlock would undo it.", crate::overview::and_list(&names)),
            "Unlock it first, on the Lockdown page or with the unlock command. Then press Check again.",
        )
    }))
}

/// The Overview row for open channels without the standard set, and for Information and the
/// golden channel while unverified members still see them (owner decision 2026-11-17: Overview catches a
/// channel with wrong permissions). None while [`config_gate`] says it may not run, or a main
/// role was deleted in Discord (the Main roles row asks for that first).
pub(crate) async fn overview_check(
    st: &AppState,
    guild: i64,
    chans: &[ChannelImg],
    roles: &[RoleImg],
    config: &Value,
) -> Result<Option<Check>, ApiError> {
    let main = main_roles(config);
    if config_gate(config).is_some() || alive(&main, roles).len() != main.len() {
        return Ok(None);
    }
    let rules = Rules::load(st, guild, config, roles, chans).await?;
    let find = |k: &str| {
        let id = id_of(&config["catch"][k])?;
        chans.iter().find(|c| c.id == id)
    };
    let mut more = vec![];
    // Only with Information there: the golden channel goes nowhere without it.
    if let Some(info) = find("category").filter(|c| c.kind == CATEGORY) {
        more.extend(
            info_channels(chans, info.id, config)
                .into_iter()
                .filter(|c| !rules.info(c).is_empty())
                .map(|c| c.id),
        );
        if let Some(c) = find("channel") {
            let hidden = catch_hidden(c, guild) || rules.onboarding.contains(&c.id);
            if c.parent != Some(info.id) || !hidden {
                more.push(c.id);
            }
        }
    }
    if let Some(c) = find_verify(chans, config) {
        if !verify_overwrites(c, guild as u64, &given_roles(config)).is_empty() {
            more.push(c.id);
        }
    }
    let s = rules.standard();
    let stray = stray_managed(chans, &s, &rules.other);
    more.extend(stray.into_iter().map(|(c, _)| c));
    Ok(standard_access_check(chans, &s, &more))
}

/// The changes of [`hand_over`].
async fn to_hand_over(
    st: &AppState,
    guild: i64,
    config: &Value,
    roles: &[RoleImg],
    chans: &[ChannelImg],
) -> Result<Vec<(u64, OverwriteImg)>, ApiError> {
    let rules = Rules::load(st, guild, config, roles, chans).await?;
    let noted = crate::auto_setup::made(&st.db, guild).await?.open;
    let mut changes = plan(chans, &rules.standard());
    if let Some(info) = id_of(&config["catch"]["category"]) {
        for c in info_channels(chans, info, config) {
            changes.extend(rules.info(c).into_iter().map(|o| (c.id, o)));
        }
    }
    // Only what opens a channel: who does not see it now does not lose it here.
    changes.retain(|(c, o)| noted.contains_key(c) && rules.main.contains(&o.target));
    Ok(changes)
}

/// Whether the Fix of [`crate::way_in::row`] can open anything for the role verification gives.
pub(crate) async fn can_hand_over(
    st: &AppState,
    guild: i64,
    config: &Value,
    roles: &[RoleImg],
    chans: &[ChannelImg],
) -> Result<bool, ApiError> {
    Ok(!to_hand_over(st, guild, config, roles, chans)
        .await?
        .is_empty()
        || !carried(st, guild, config, roles).await?.is_empty())
}

/// Gives the main roles of now what Brim opened for one of before, by the notes, and nothing else.
/// Returns how many overwrites Discord refused, and the channels for
/// [`crate::auto_setup::Made::open`]. Callers check [`blocked`] first.
pub(crate) async fn hand_over(
    st: &AppState,
    guild: i64,
    config: &Value,
) -> Result<(usize, BTreeMap<u64, (u64, u64)>, Option<Duration>), ApiError> {
    let (roles, chans) = (roles(st, guild).await?, channels(st, guild).await?);
    let (mut failed, mut open, mut wait) = (0, BTreeMap::new(), None);
    for (c, o) in to_hand_over(st, guild, config, &roles, &chans).await? {
        match put(st, c, &o).await {
            Ok(()) => drop(open.insert(c, (o.target, o.deny))),
            Err(e) => {
                failed += 1;
                if let ApiError::Wait(w) = e {
                    wait = Some(w);
                }
            }
        }
    }
    // No `?` here: the caller records what was opened, also when the golden channel is refused.
    let mut moves = vec![];
    if let Err(e) = move_catch(st, guild, config, &mut moves).await {
        tracing::warn!(?e, guild, "moving the golden channel failed");
        failed += 1;
        if let ApiError::Wait(w) = e {
            wait = Some(w);
        }
    }
    if !send_moves(st, guild, moves).await {
        failed += 1;
    }
    Ok((failed, open, wait))
}

/// The permissions a main role of now needs where a setup emptied @everyone and gave them to a role
/// of Brim's that is no main role any more: without them its members see the channels and cannot
/// write. Not View Channels, which would open channels that Brim did not open. As (role, permissions).
pub(crate) async fn carried(
    st: &AppState,
    guild: i64,
    config: &Value,
    roles: &[RoleImg],
) -> Result<Vec<(u64, u64)>, ApiError> {
    const TALK: u64 = SEND | (1 << 20);
    let main = main_roles(config);
    let of = |id: u64| roles.iter().find(|r| r.id == id).map(|r| r.permissions);
    let made = crate::auto_setup::made(&st.db, guild).await?;
    let old = made.open.values().filter(|(r, _)| !main.contains(r));
    let old = old.filter(|(r, _)| made.roles.contains(&r.to_string()));
    let old = old.filter_map(|(r, _)| of(*r)).fold(0, |a, b| a | b);
    let give = brim_antinuke::security::for_members(old) & !VIEW;
    if of(guild as u64).unwrap_or(0) & (VIEW | TALK) != 0 || give & TALK == 0 {
        return Ok(vec![]);
    }
    let l = main.iter().filter_map(|&r| Some((r, of(r)?)));
    Ok(l.filter(|(_, had)| had & (TALK | (1 << 3)) == 0)
        .map(|(r, had)| (r, had | give))
        .collect())
}

/// Gives every open channel the standard set: @everyone cannot view, the main roles (and the
/// bot roles) view and read history, and the bot roles send. Returns the channel of each overwrite it
/// could not set (the bot lacks Manage Roles there) and the channels it opened for a main role, for
/// [`crate::auto_setup::Made::open`]; `None` when the
/// channels could not be listed. Callers check
/// [`blocked`] first. Runs after a commit, so a failure here loses no setup.
pub(crate) async fn standard_access(
    st: &AppState,
    guild: i64,
    config: &Value,
) -> Option<(Vec<u64>, BTreeMap<u64, (u64, u64)>)> {
    let get = |p: String| async move { st.discord.call(Method::GET, &p, None).await.ok() };
    let (roles, list) = (
        get(format!("/guilds/{guild}/roles")).await?,
        get(format!("/guilds/{guild}/channels")).await?,
    );
    let img = crate::recovery::live_image(guild, &roles, &list);
    let rules = Rules::load(st, guild, config, &img.roles, &img.channels).await;
    let rules = rules
        .inspect_err(|e| tracing::warn!(?e, guild, "reading what the channels are for failed"))
        .ok()?;
    let s = rules.standard();
    let changes = plan(&img.channels, &s);
    let (mut failed, mut open) = (vec![], BTreeMap::new());
    // The old automatic allow of a booster or integration role goes (not what Channel Setup gave).
    for (c, role) in stray_managed(&img.channels, &s, &rules.other) {
        let at = format!("/channels/{c}/permissions/{role}");
        if locked(st, c).await || st.discord.call(Method::DELETE, &at, None).await.is_err() {
            failed.push(c);
        }
    }
    let mut refused = None;
    for (c, o) in changes {
        // @everyone's deny comes last on each channel: skip it when a role could not be let in,
        // or the channel ends hidden from members and later reads as private (owner decision, 11-18).
        let everyone = o.is_role && o.target == guild as u64;
        if (everyone && refused == Some(c)) || put(st, c, &o).await.is_err() {
            failed.push(c);
            refused = Some(c);
        } else if rules.main.contains(&o.target) {
            open.insert(c, (o.target, o.deny));
        }
    }
    Some((failed, open))
}

#[cfg(test)]
mod tests {
    use super::*;
    use brim_core::push::access::VOICE_TALK;

    fn chan(
        id: u64,
        kind: u8,
        parent: Option<u64>,
        name: &str,
        ows: Vec<OverwriteImg>,
    ) -> ChannelImg {
        ChannelImg {
            more: Default::default(),
            id,
            name: name.into(),
            kind,
            parent,
            position: 0,
            topic: None,
            nsfw: false,
            overwrites: ows,
        }
    }

    #[test]
    fn channel_setup_keeps_channels_outside_a_category_on_purpose() {
        use brim_core::push::channels::{Draft, Item};
        let saved = brim_antinuke::Image {
            channels: vec![
                chan(1, 0, None, "rules", vec![]),
                chan(2, 0, None, "moved-by-draft", vec![]),
                chan(3, 0, Some(9), "chat", vec![]),
                chan(9, CATEGORY, None, "Text Channels", vec![]),
            ],
            ..Default::default()
        };
        let item = |parent: Option<&str>| Item {
            parent: Some(parent.map(String::from)),
            ..serde_json::from_value(json!({})).unwrap()
        };
        let mut draft = Draft::default();
        draft.items.insert("2".into(), item(Some("9")));
        draft.items.insert("4".into(), item(None));
        draft.items.insert("new-1".into(), item(None));
        let kept = kept_loose(Some(&saved), &draft);
        // 1: saved outside a category. 4: the draft takes it out. 2: the draft moves it into one.
        assert_eq!(kept, [1, 4].into_iter().collect());
        assert_eq!(kept_loose(None, &Draft::default()), Default::default());
    }

    #[test]
    fn staff_get_the_logs_and_staff_categories_but_not_the_own_chats() {
        let hidden = OverwriteImg {
            target: 1,
            is_role: true,
            allow: 0,
            deny: VIEW,
        };
        let admin = OverwriteImg {
            target: 30,
            is_role: true,
            allow: VIEW | SEND | HISTORY,
            deny: 0,
        };
        let chans = [
            chan(10, CATEGORY, None, "Logs", vec![hidden.clone()]),
            chan(11, 0, Some(10), "mod-logs", vec![hidden.clone()]),
            // A log channel that is not synced still gets staff in.
            chan(12, 0, Some(10), "brim-logs", vec![]),
            chan(20, CATEGORY, None, "Staff", vec![hidden.clone()]),
            chan(21, 0, Some(20), "admin-chat", vec![hidden.clone(), admin]),
            chan(40, CATEGORY, None, "General", vec![]),
            chan(50, CATEGORY, None, "Staff Chat", vec![hidden.clone()]),
            chan(51, VOICE, Some(50), "Staff Voice", vec![hidden.clone()]),
        ];
        let got: Vec<(u64, u64, u64)> = staff_plan(&chans, &[30, 31], &[12])
            .into_iter()
            .map(|(c, o)| (c, o.target, o.allow))
            .collect();
        let logs = VIEW | HISTORY;
        let staff = VIEW | SEND | HISTORY;
        assert_eq!(
            got,
            [
                (10, 30, logs),
                (10, 31, logs),
                (11, 30, logs),
                (11, 31, logs),
                (12, 30, logs),
                (12, 31, logs),
                // Staff Voice lives in Staff since 11-18; admin-chat (21) keeps its own access.
                (20, 30, staff | VOICE_TALK),
                (20, 31, staff | VOICE_TALK),
                (50, 30, staff | VOICE_TALK),
                (50, 31, staff | VOICE_TALK),
                (51, 30, staff | VOICE_TALK),
                (51, 31, staff | VOICE_TALK),
            ]
        );
        let row = staff_access_check(&chans, &[30, 31], &[12]).unwrap();
        assert_eq!(row.detail, "Some staff roles cannot see or use: category Logs, #mod-logs, #brim-logs, category Staff, category Staff Chat, #Staff Voice. The fix only adds access for the staff roles.");
        assert!(staff_access_check(&chans, &[], &[12]).is_none());
    }

    /// A staff role deleted in Discord but still stored (a permit or level role) gets no write:
    /// Discord answers 404 for it, and Information then never got its member access (the owner's
    /// server, 2026-11-18).
    #[tokio::test]
    async fn a_deleted_staff_role_gets_no_write() {
        let (st, seen) = mock(json!([
            {"id": "10", "type": 4, "name": "Logs", "position": 0,
             "permission_overwrites": [{"id": "1", "type": 0, "allow": "0", "deny": "1024"}]},
            {"id": "900", "type": 4, "name": "Information", "position": 1,
             "permission_overwrites": []},
        ]))
        .await;
        let config = json!({"lockdown": {"main_roles": ["2", "77"]}, "catch": {"category": "900"},
            "verification": {"enabled": true, "roles": ["2", "77"], "channel": "10"}});
        staff_access(&st, 1, &config, &[30, 77]).await.unwrap();
        // A refused staff write (59) still lets the members into Information.
        assert_eq!(
            info_access(&st, 1, &config, &[59, 30, 77]).await.unwrap(),
            [900]
        );
        verify_access(&st, 1, &config).await.unwrap();
        let writes: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|(p, _)| p.clone())
            .collect();
        assert!(writes.contains(&"PUT /channels/10/permissions/30".to_string()));
        assert!(writes.contains(&"PUT /channels/900/permissions/2".to_string()));
        assert!(!writes.iter().any(|p| p.ends_with("/77")), "{writes:?}");
    }

    /// A Fix writes nothing to a channel that Brim locked: its unlock would put the old access back.
    #[tokio::test]
    async fn a_locked_channel_gets_no_write() {
        let open = |id: &str| json!({"id": id, "type": 0, "name": id, "position": 0, "permission_overwrites": []});
        let (st, seen) = mock(json!([open("7311020"), open("7311021")])).await;
        let run = |q: &'static str| sqlx::query(q).execute(&st.db);
        run("delete from lock_snapshots where guild_id = 7311")
            .await
            .unwrap();
        run("insert into lock_snapshots (guild_id, kind, snapshot, state) values (7311, 'c', '{\"kind\": {\"Channel\": 7311020}}', 'locked')").await.unwrap();
        let config = json!({"lockdown": {"main_roles": ["2"]}});
        let failed = standard_access(&st, 1, &config).await.unwrap().0;
        run("delete from lock_snapshots where guild_id = 7311")
            .await
            .unwrap();
        assert!(!failed.is_empty() && failed.iter().all(|c| *c == 7311020));
        let writes = seen.lock().unwrap();
        assert!(!writes.is_empty());
        assert!(
            writes.iter().all(|(p, _)| p.contains("/7311021/")),
            "{writes:?}"
        );
    }

    /// A refused main role write keeps @everyone's View on that channel: else the members lose
    /// it until the next Overview Fix or Auto Setup gives the main role its access.
    #[tokio::test]
    async fn a_refused_member_write_does_not_hide_the_channel() {
        let open = |id: &str| json!({"id": id, "type": 0, "name": id, "position": 0, "permission_overwrites": []});
        let (st, seen) = mock(json!([open("20"), open("21")])).await;
        let config = json!({"lockdown": {"main_roles": ["2", "59"]}});
        assert_eq!(
            standard_access(&st, 1, &config).await.unwrap().0,
            [20, 20, 21, 21]
        );
        let writes: Vec<String> = seen
            .lock()
            .unwrap()
            .iter()
            .map(|(p, _)| p.clone())
            .collect();
        assert!(writes.contains(&"PUT /channels/20/permissions/2".to_string()));
        assert!(
            !writes.iter().any(|p| p.ends_with("/permissions/1")),
            "{writes:?}"
        );
    }

    /// Owner decision 2026-11-18: an old "Staff Chat" category is renamed to Staff, and its chat and voice
    /// channels are not made again.
    #[tokio::test]
    async fn an_old_staff_chat_category_is_renamed_to_staff() {
        let c = |id: &str, kind: u8, parent: Option<&str>, name: &str| json!({"id": id, "type": kind, "name": name, "parent_id": parent, "position": 0, "permission_overwrites": []});
        let (st, seen) = mock(json!([
            c("50", CATEGORY, None, "Staff Chat"),
            c("51", 0, Some("50"), "staff-chat"),
            c("52", VOICE, Some("50"), "Staff Voice"),
        ]))
        .await;
        let made = staff_lounge(&st, 1, &json!({})).await.unwrap();
        assert!(made.is_empty(), "{made:?}");
        let seen = seen.lock().unwrap();
        assert!(
            seen.iter()
                .any(|(p, b)| p == "PATCH /channels/50" && b["name"] == "Staff"),
            "{seen:?}"
        );
        assert!(!seen.iter().any(|(p, _)| p.starts_with("POST")), "{seen:?}");
    }

    /// A Discord stand-in: lists `channels`, answers a POST with id 900, 901... and records
    /// every write as (method path, body).
    #[test]
    fn information_goes_verified_only_once_and_keeps_staff() {
        let staff = OverwriteImg {
            target: 30,
            is_role: true,
            allow: VIEW | SEND,
            deny: 0,
        };
        let read_only = OverwriteImg {
            target: 1,
            is_role: true,
            allow: 0,
            deny: SEND | THREADS,
        };
        let open = chan(900, CATEGORY, None, "Information", vec![read_only, staff]);
        let got: Vec<(u64, u64, u64)> = info_overwrites(&open, 1, &[2], &[8])
            .into_iter()
            .map(|o| (o.target, o.allow, o.deny))
            .collect();
        // The main and bot roles first, @everyone last.
        let want = [
            (2, VIEW | HISTORY, 0),
            (8, VIEW | HISTORY, 0),
            (1, 0, SEND | THREADS | VIEW),
        ];
        assert_eq!(got, want);
        // Hidden already but made for a main role since replaced (the test server): the main
        // role is let in, read-only; @everyone stays as it is.
        let hidden = chan(900, CATEGORY, None, "Information", vec![got_ow(1, 0, VIEW)]);
        let got: Vec<(u64, u64, u64)> = info_overwrites(&hidden, 1, &[2], &[])
            .into_iter()
            .map(|o| (o.target, o.allow, o.deny))
            .collect();
        assert_eq!(got, [(2, VIEW | HISTORY, SEND | THREADS)]);
        // Set up right, or no main role to let in: nothing to change.
        let right = chan(
            900,
            CATEGORY,
            None,
            "Information",
            vec![
                got_ow(1, 0, VIEW),
                got_ow(2, VIEW | HISTORY, SEND | THREADS),
            ],
        );
        assert!(info_overwrites(&right, 1, &[2], &[]).is_empty());
        assert!(info_overwrites(&open, 1, &[], &[8]).is_empty());
        // A main role allowed to write keeps it.
        let chatty = chan(
            900,
            CATEGORY,
            None,
            "Information",
            vec![got_ow(1, 0, VIEW), got_ow(2, SEND, 0)],
        );
        let got = info_overwrites(&chatty, 1, &[2], &[]);
        assert_eq!(
            (got[0].allow, got[0].deny),
            (SEND | VIEW | HISTORY, THREADS)
        );
    }

    #[test]
    fn verified_members_lose_the_verification_channel() {
        // 2 is given by verification and still sees it; 3 is denied already.
        let c = chan(
            5,
            0,
            None,
            "verify-here",
            vec![got_ow(2, VIEW, 0), got_ow(3, 0, VIEW)],
        );
        let got: Vec<(u64, u64, u64)> = verify_overwrites(&c, 1, &[1, 2, 3, 4])
            .into_iter()
            .map(|o| (o.target, o.allow, o.deny))
            .collect();
        assert_eq!(got, [(2, 0, VIEW), (4, 0, VIEW)]);
        let config = json!({"lockdown": {"main_roles": ["7"]}});
        assert_eq!(given_roles(&config), [7]);
        let config = json!({"lockdown": {"main_roles": ["7"]}, "verification": {"roles": ["8"]}});
        assert_eq!(given_roles(&config), [8]);
    }

    fn got_ow(target: u64, allow: u64, deny: u64) -> OverwriteImg {
        OverwriteImg {
            target,
            is_role: true,
            allow,
            deny,
        }
    }

    #[tokio::test]
    async fn information_is_made_open_while_verification_gives_no_main_role() {
        let (st, seen) = mock(json!([])).await;
        let mut config =
            json!({"lockdown": {"main_roles": ["2"]}, "verification": {"enabled": false}});
        information(&st, 1, &mut config, &[], &mut vec![])
            .await
            .unwrap();
        let writes = seen.lock().unwrap().clone();
        let ows = writes[0].1["permission_overwrites"]
            .as_array()
            .unwrap()
            .clone();
        let everyone = ows.iter().find(|o| o["id"] == "1").unwrap();
        // Members without a role still read it, but cannot write.
        assert_eq!(everyone["deny"], (SEND | THREADS).to_string());
    }

    #[tokio::test]
    async fn loose_channels_go_into_text_and_voice_categories() {
        let (st, seen) = mock(json!([
            {"id": "5", "type": 0, "name": "verify-here", "position": 0, "permission_overwrites": []},
            {"id": "6", "type": 0, "name": "general", "position": 1, "permission_overwrites": []},
            {"id": "7", "type": 2, "name": "General", "position": 0, "permission_overwrites": []},
            {"id": "8", "type": 15, "name": "forum", "position": 2, "permission_overwrites": []},
            {"id": "70", "type": 0, "name": "golden-channel", "position": 0, "permission_overwrites": []},
            {"id": "40", "type": 4, "name": "Text Channels", "position": 3, "permission_overwrites": []},
            {"id": "41", "type": 0, "name": "chat", "parent_id": "40", "position": 0, "permission_overwrites": []},
        ]))
        .await;
        let config = json!({"verification": {"channel": "5"}, "catch": {"channel": "70"}});
        let mut moves = vec![];
        let (made, stay) = sort_loose(&st, 1, &config, &mut moves).await.unwrap();
        assert!(stay.is_empty());
        assert!(send_moves(&st, 1, moves).await);
        // Text Channels is reused; Voice Channels is made.
        assert_eq!(made, ["Voice Channels"]);
        let writes = seen.lock().unwrap().clone();
        let ids = |b: &Value| {
            b.as_array()
                .unwrap()
                .iter()
                .map(|e| {
                    (
                        e["id"].as_str().unwrap().to_string(),
                        e["parent_id"].clone(),
                    )
                })
                .collect::<Vec<_>>()
        };
        // Voice Channels is made first; then each channel moves in a call of its own: Discord takes one
        // new category per call (code 40009).
        assert_eq!(
            writes[0],
            (
                "POST /guilds/1/channels".into(),
                json!({"name": "Voice Channels", "type": 4, "permission_overwrites": []})
            )
        );
        assert_eq!(writes.len(), 4);
        assert!(writes[1..]
            .iter()
            .all(|w| w.0 == "PATCH /guilds/1/channels"));
        // The verification and golden channels stay out; the rest keep their overwrites.
        assert_eq!(
            writes[1..]
                .iter()
                .flat_map(|w| ids(&w.1))
                .collect::<Vec<_>>(),
            [
                ("6".into(), json!("40")),
                ("8".into(), json!("40")),
                ("7".into(), json!("900"))
            ]
        );
        assert_eq!(writes[1].1[0]["lock_permissions"], false);
    }

    async fn mock(
        channels: Value,
    ) -> (
        AppState,
        std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>>,
    ) {
        let seen: std::sync::Arc<std::sync::Mutex<Vec<(String, Value)>>> = Default::default();
        let s2 = seen.clone();
        let app = axum::Router::new().fallback(
            move |m: axum::http::Method, uri: axum::http::Uri, body: String| {
                let (s2, channels) = (s2.clone(), channels.clone());
                async move {
                    if m == axum::http::Method::GET {
                        // Every member holds the main role 2.
                        let body = match uri.path().rsplit('/').next() {
                            Some("members") => {
                                json!([{"user": {"id": "3"}, "roles": ["2"]}]).to_string()
                            }
                            // Roles 1 to 60 exist; 77 was deleted in Discord.
                            Some("roles") => Value::from_iter((1..=60).map(|i| {
                                json!({"id": i.to_string(), "name": format!("r{i}"), "position": i,
                                       "permissions": if i == 1 { "1024" } else { "0" }})
                            }))
                            .to_string(),
                            // Brim itself, with its role on top.
                            Some("@me") => json!({"id": "9"}).to_string(),
                            Some("9") => json!({"roles": ["60"]}).to_string(),
                            _ => channels.to_string(),
                        };
                        return (axum::http::StatusCode::OK, body);
                    }
                    let mut seen = s2.lock().unwrap();
                    let b = serde_json::from_str(&body).unwrap_or_default();
                    seen.push((format!("{m} {}", uri.path()), b));
                    // Role 59's writes are refused, as for a permission Brim lacks.
                    if uri.path().ends_with("/permissions/59") {
                        return (axum::http::StatusCode::FORBIDDEN, String::new());
                    }
                    (
                        axum::http::StatusCode::OK,
                        json!({"id": (899 + seen.len()).to_string()}).to_string(),
                    )
                }
            },
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        let st = AppState {
            // Migrated: `sort_loose` reads the channels Brim made for itself.
            db: brim_core::db::connect(&brim_core::db::test_url().unwrap())
                .await
                .unwrap(),
            discord: crate::discord::Discord {
                http: reqwest::Client::builder().no_proxy().build().unwrap(),
                client_id: "9".into(),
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
        (st, seen)
    }

    /// One refused write keeps the Staff role on that channel only: the next channel loses it.
    #[tokio::test]
    async fn a_refused_write_keeps_the_staff_role_on_its_channel_only() {
        let staff = json!({"id": "30", "type": 0, "allow": VIEW.to_string(), "deny": "0"});
        let in_already = json!({"id": "59", "type": 0, "allow": VIEW.to_string(), "deny": "0"});
        let (st, seen) = mock(json!([
            {"id": "7411020", "type": 0, "name": "a", "position": 0, "permission_overwrites": [staff]},
            {"id": "7411021", "type": 0, "name": "b", "position": 1, "permission_overwrites": [staff, in_already]},
        ]))
        .await;
        assert!(strip_role(&st, 1, 30, &[59]).await.is_err());
        let calls: Vec<String> = seen.lock().unwrap().iter().map(|w| w.0.clone()).collect();
        assert_eq!(
            calls,
            [
                "PUT /channels/7411020/permissions/59",
                "DELETE /channels/7411021/permissions/30"
            ]
        );
    }

    /// A refused write in the golden channel does not end the hand-over with an error, which
    /// would lose the record of what it opened.
    #[tokio::test]
    async fn a_refused_golden_channel_does_not_end_the_hand_over() {
        let (st, _) = mock(json!([
            {"id": "7411070", "type": 0, "name": "golden-channel", "position": 0, "permission_overwrites": []},
            {"id": "7411900", "type": 4, "name": "Information", "position": 1, "permission_overwrites": []},
        ]))
        .await;
        let config = json!({"lockdown": {"main_roles": ["59"]}, "catch": {"channel": "7411070", "category": "7411900"}, "verification": {"enabled": true, "roles": ["59"]}});
        let (failed, _, _) = hand_over(&st, 1, &config).await.unwrap();
        assert_eq!(failed, 1);
    }

    /// Information: members read, staff write; the two channels take its overwrites; the catch
    /// channel then moves to its bottom with member write access.
    #[tokio::test]
    async fn information_is_made_and_the_catch_channel_moves_to_its_bottom() {
        let (st, seen) = mock(json!([
            {"id": "70", "type": 0, "name": "golden-channel", "position": 0, "permission_overwrites": []},
        ]))
        .await;
        let mut config = json!({"lockdown": {"main_roles": ["2"]}, "catch": {"channel": "70"}, "verification": {"enabled": true, "roles": ["2"]}});
        let made = information(&st, 1, &mut config, &[30], &mut vec![])
            .await
            .unwrap();
        assert_eq!(made, ["Information", "announcements", "rules"]);
        assert_eq!(config["catch"]["category"], "900");
        let writes = seen.lock().unwrap().clone();
        let ows = &writes[0].1["permission_overwrites"];
        let of = |id: &str| {
            ows.as_array()
                .unwrap()
                .iter()
                .find(|o| o["id"] == id)
                .unwrap()
                .clone()
        };
        assert_eq!(of("1")["deny"], VIEW.to_string());
        assert_eq!(of("2")["allow"], (VIEW | HISTORY).to_string());
        assert_eq!(of("2")["deny"], (SEND | THREADS).to_string());
        assert_eq!(
            of("30")["allow"],
            (VIEW | SEND | HISTORY | MENTION_EVERYONE).to_string()
        );
        assert_eq!(
            writes[1].1,
            json!({"name": "announcements", "type": 0, "parent_id": "900"})
        );
        // Moving needs the category in the channel list.
        let (st, seen) = mock(json!([
            {"id": "70", "type": 0, "name": "golden-channel", "position": 0, "permission_overwrites": []},
            {"id": "900", "type": 4, "name": "Information", "position": 1, "permission_overwrites": []},
            {"id": "901", "type": 0, "name": "announcements", "parent_id": "900", "position": 0, "permission_overwrites": []},
            {"id": "902", "type": 0, "name": "rules", "parent_id": "900", "position": 1, "permission_overwrites": []},
        ]))
        .await;
        // Verification off: it moves
        // into Information with its own overwrites and says why.
        let mut off = config.clone();
        off["verification"]["enabled"] = json!(false);
        let mut moves = vec![];
        assert!(move_catch(&st, 1, &off, &mut moves)
            .await
            .unwrap()
            .is_some());
        assert!(send_moves(&st, 1, moves).await);
        let moved: Vec<String> = seen.lock().unwrap().drain(..).map(|(p, _)| p).collect();
        assert_eq!(moved, ["PATCH /guilds/1/channels"]);
        let mut moves = vec![];
        assert_eq!(move_catch(&st, 1, &config, &mut moves).await.unwrap(), None);
        assert!(send_moves(&st, 1, moves).await);
        let writes = seen.lock().unwrap().clone();
        let put = |t: &str| {
            writes
                .iter()
                .find(|(p, _)| p == &format!("PUT /channels/70/permissions/{t}"))
                .unwrap()
                .1
                .clone()
        };
        assert_eq!(put("1")["deny"], (VIEW | CATCH_DENY).to_string());
        assert_eq!(put("1")["allow"], "0");
        assert_eq!(
            put("2")["allow"],
            (VIEW | SEND | HISTORY | ATTACH).to_string()
        );
        let (path, body) = writes.last().unwrap();
        assert_eq!(path, "PATCH /guilds/1/channels");
        assert_eq!(body[0]["parent_id"], "900");
        assert_eq!(body[0]["position"], 2);
        // A second run finds Information by its id and makes nothing new.
        let made = information(&st, 1, &mut config, &[], &mut vec![])
            .await
            .unwrap();
        assert!(made.is_empty(), "{made:?}");
    }
}
