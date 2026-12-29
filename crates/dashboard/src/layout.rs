//! Layout Guard (plan server-setup-plan-2026-11-18): the saved server layout and the list of
//! differences between it and Discord; a Channel Setup push saves its changes as a new layout
//! version, and History rolls the layout back. Nothing here changes Discord or puts anything
//! back: a roll back changes only what the layout says is correct.

use crate::{
    access::Level,
    api::{log_by, require, Res},
    auth::Sess,
    channels::normalized,
    ops, store, ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use brim_antinuke::{
    map_more_ids, map_overwrites, more_differs, plan, same_overwrites, ChannelImg, Image, RoleImg,
    CATEGORY, DANGEROUS_PERMS, SETTINGS_MORE,
};
use brim_core::push::roles::bot_top;
use reqwest::Method;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

const AGAIN: ApiError = ApiError::Forbidden(
    "a server layout is already saved; only the Owner or an Extra Owner can save it again",
);

pub(crate) use brim_core::push::layout::*;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/guilds/{guild}/layout", get(get_layout))
        .route("/api/guilds/{guild}/layout/save", post(save))
        .route("/api/guilds/{guild}/layout/versions", get(versions))
        .route(
            "/api/guilds/{guild}/layout/{version}/rollback",
            post(rollback),
        )
}

/// One way Discord differs from the saved layout.
#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct Difference {
    /// "role", "category", "channel" or "server".
    pub what: &'static str,
    pub name: String,
    /// What differs, in plain words.
    pub change: String,
    /// The Discord id the audit log names: the live object, or the saved one when it is gone.
    #[serde(serialize_with = "as_text")]
    pub id: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub by: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
}

fn as_text<S: serde::Serializer>(n: &u64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&n.to_string())
}

fn diff(what: &'static str, name: &str, change: String, id: u64) -> Difference {
    Difference {
        what,
        name: name.into(),
        change,
        id,
        by: None,
        at: None,
    }
}

const GONE: &str = "Deleted in Discord";
const NEW: &str = "Made in Discord, not in the layout";
const NEW_BOT: &str =
    "Bot role with dangerous Discord permissions, added after the layout was saved";

fn changed(fields: &[&str]) -> String {
    format!("Changed in Discord: {}", fields.join(", "))
}

/// Ids whose relative order differs between `saved` and `live` (both lists of the same ids, each
/// in its own order): everything outside the longest run kept in the same order, so one moved
/// item is one difference, not every item it passed.
fn moved(saved: &[u64], live: &[u64]) -> HashSet<u64> {
    let at: HashMap<u64, usize> = saved.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let seq: Vec<usize> = live.iter().filter_map(|id| at.get(id).copied()).collect();
    // Longest increasing subsequence, O(n log n), with back links to rebuild it.
    let (mut tails, mut prev): (Vec<usize>, Vec<Option<usize>>) = (vec![], vec![None; seq.len()]);
    for i in 0..seq.len() {
        let k = tails.partition_point(|&t| seq[t] < seq[i]);
        prev[i] = k.checked_sub(1).map(|j| tails[j]);
        if k == tails.len() {
            tails.push(i);
        } else {
            tails[k] = i;
        }
    }
    let mut keep = HashSet::new();
    let mut cur = tails.last().copied();
    while let Some(i) = cur {
        keep.insert(saved[seq[i]]);
        cur = prev[i];
    }
    saved
        .iter()
        .filter(|id| !keep.contains(id) && live.contains(id))
        .copied()
        .collect()
}

/// Every difference between the saved layout and the live server. Managed (bot and integration)
/// roles come and go with their bot (plan 4.2), so only their Discord permissions count, and a new
/// one only when it has dangerous Discord permissions.
pub fn differences(saved: &Image, live: &Image) -> Vec<Difference> {
    // `plan` matches saved objects to live ones (by id, then name) exactly as a restore would.
    let map = plan(saved, live, &HashSet::new(), false).id_map;
    let used: HashSet<u64> = map.values().copied().collect();
    let mut out = vec![];

    let live_role = |id: u64| live.roles.iter().find(|l| l.id == id);
    let pairs: Vec<(&RoleImg, &RoleImg)> = saved
        .roles
        .iter()
        .filter(|r| !r.managed)
        .filter_map(|r| Some((r, map.get(&r.id).and_then(|l| live_role(*l))?)))
        .filter(|(_, l)| !l.managed)
        .collect();
    let order = |key: fn(&(&RoleImg, &RoleImg)) -> (i64, u64)| {
        let mut v: Vec<_> = pairs.iter().filter(|(r, _)| r.id != saved.guild).collect();
        v.sort_by_key(|p| key(p));
        v.into_iter().map(|(_, l)| l.id).collect::<Vec<_>>()
    };
    let roles_moved = moved(
        &order(|(r, _)| (-r.position, r.id)),
        &order(|(_, l)| (-l.position, l.id)),
    );
    for r in &saved.roles {
        let Some(l) = map.get(&r.id).and_then(|l| live_role(*l)) else {
            if !r.managed {
                out.push(diff("role", &r.name, GONE.into(), r.id));
            }
            continue;
        };
        if r.managed {
            if r.permissions != l.permissions {
                out.push(diff(
                    "role",
                    &l.name,
                    changed(&["Discord permissions"]),
                    l.id,
                ));
            }
            continue;
        }
        let mut f = vec![];
        if r.name != l.name {
            f.push("name");
        }
        if r.color != l.color {
            f.push("colour");
        }
        if r.permissions != l.permissions {
            f.push("Discord permissions");
        }
        if r.hoist != l.hoist {
            f.push("shown separately");
        }
        if r.mentionable != l.mentionable {
            f.push("mentionable");
        }
        if roles_moved.contains(&l.id) {
            f.push("place in the role order");
        }
        if !f.is_empty() {
            out.push(diff("role", &l.name, changed(&f), l.id));
        }
    }
    for l in &live.roles {
        if l.id == live.guild || used.contains(&l.id) {
            continue;
        }
        if !l.managed {
            out.push(diff("role", &l.name, NEW.into(), l.id));
        } else if l.permissions & DANGEROUS_PERMS != 0 {
            out.push(diff("role", &l.name, NEW_BOT.into(), l.id));
        }
    }

    let what = |c: &ChannelImg| {
        if c.kind == CATEGORY {
            "category"
        } else {
            "channel"
        }
    };
    let live_chan = |id: u64| live.channels.iter().find(|l| l.id == id);
    // Order counts among channels that are in the same category in both, per category.
    let mut groups: HashMap<Option<u64>, (Vec<&ChannelImg>, Vec<&ChannelImg>)> = HashMap::new();
    for c in &saved.channels {
        let Some(l) = map.get(&c.id).and_then(|l| live_chan(*l)) else {
            out.push(diff(what(c), &c.name, GONE.into(), c.id));
            continue;
        };
        let parent = c.parent.map(|p| map.get(&p).copied().unwrap_or(p));
        let mut f = vec![];
        if c.name != l.name {
            f.push("name");
        }
        if c.topic != l.topic {
            f.push("topic");
        }
        if c.nsfw != l.nsfw {
            f.push("age-restricted");
        }
        if c.kind != l.kind {
            f.push("type");
        }
        if parent != l.parent {
            f.push("category");
        } else {
            let g = groups.entry(l.parent).or_default();
            g.0.push(c);
            g.1.push(l);
        }
        let ows = map_overwrites(&c.overwrites, &map);
        if ows.len() != c.overwrites.len() || !same_overwrites(&ows, &l.overwrites) {
            f.push("who can see or write");
        }
        if !f.is_empty() {
            out.push(diff(what(c), &l.name, changed(&f), l.id));
        }
    }
    let mut chans_moved = HashSet::new();
    for (s, l) in groups.values_mut() {
        let key = |c: &&ChannelImg| {
            (
                c.kind == CATEGORY,
                matches!(c.kind, 2 | 13),
                c.position,
                c.id,
            )
        };
        s.sort_by_key(key);
        l.sort_by_key(key);
        let ids = |v: &[&ChannelImg], live_ids: bool| -> Vec<u64> {
            v.iter()
                .map(|c| if live_ids { c.id } else { map[&c.id] })
                .collect()
        };
        chans_moved.extend(moved(&ids(s, false), &ids(l, true)));
    }
    for id in chans_moved {
        let l = live_chan(id).expect("grouped from live");
        // Joined to the row the channel already has, so one channel is one row.
        match out.iter_mut().find(|d| d.id == id && d.what != "role") {
            Some(d) => d.change.push_str(", place in the list"),
            None => out.push(diff(what(l), &l.name, changed(&["place in the list"]), id)),
        }
    }
    for l in &live.channels {
        if !used.contains(&l.id) {
            out.push(diff(what(l), &l.name, NEW.into(), l.id));
        }
    }

    if let (Some(s), Some(l)) = (&saved.settings, &live.settings) {
        let ch = |c: Option<u64>| c.map(|c| map.get(&c).copied().unwrap_or(c));
        let f: Vec<&str> = [
            (s.name != l.name, "server name"),
            (s.icon != l.icon, "icon"),
            (s.verification != l.verification, "verification level"),
            (s.notifications != l.notifications, "default notifications"),
            (s.content_filter != l.content_filter, "content filter"),
            (ch(s.afk_channel) != l.afk_channel, "AFK channel"),
            (s.afk_timeout != l.afk_timeout, "AFK timeout"),
            (
                ch(s.system_channel) != l.system_channel,
                "system messages channel",
            ),
            (s.locale != l.locale, "language"),
            (
                more_differs(&map_more_ids(&s.more, &map), &l.more),
                "server details",
            ),
        ]
        .into_iter()
        .filter_map(|(d, name)| d.then_some(name))
        .collect();
        if !f.is_empty() {
            out.push(diff("server", &l.name, changed(&f), live.guild));
        }
    }
    out
}

/// The live server as a layout image: ranked roles, index channel positions, server settings. A
/// channel locked alone, or slowed by Auto Mod, stands in it as it was before.
pub(crate) async fn image_of(st: &AppState, guild: i64, l: &ops::Live) -> Result<Image, ApiError> {
    let mut image = Image {
        name: l.guild["name"].as_str().unwrap_or_default().into(),
        settings: Some(settings_of(&l.guild)),
        channels: normalized(l.image.channels.clone()),
        webhooks: None,
        ..l.image.clone()
    };
    // False while Brim protects the server: the image stays as it is, for the list of differences
    // only. Nothing is saved then.
    brim_core::push::live::backup_image(&st.db, guild, &mut image).await?;
    Ok(image)
}

/// Discord snowflake to its creation time in Unix milliseconds.
fn snowflake_ms(id: u64) -> i64 {
    ((id >> 22) + 1_420_070_400_000) as i64
}

/// Adds who made each difference and when, from the newest audit log entry for that object made
/// after the layout was saved. An entry from before the save is not the cause, so it is not shown.
/// shortcut: a changed object names its newest editor, who may not be the one who made the
/// difference; L6 must not judge anyone by `by`, it reads the audit entry of each event itself.
fn attribute(out: &mut [Difference], audit: &Value, since_ms: i64, bot: u64) {
    let names: HashMap<&str, String> = audit["users"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|u| {
            let name = u["global_name"].as_str().or(u["username"].as_str())?;
            Some((u["id"].as_str()?, name.to_string()))
        })
        .collect();
    let entries = audit["audit_log_entries"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    for d in out {
        let target = d.id.to_string();
        // The list is newest first.
        let hit = entries.iter().find(|e| {
            let at = e["id"]
                .as_str()
                .and_then(|i| i.parse().ok())
                .map(snowflake_ms);
            // A made or deleted object is named after the entry that made or deleted it.
            let kind = e["action_type"].as_u64().unwrap_or(0);
            let fits = match d.change.as_str() {
                NEW | NEW_BOT => matches!(kind, 10 | 28 | 30),
                GONE => matches!(kind, 12 | 32),
                _ => true,
            };
            e["target_id"].as_str() == Some(&target) && fits && at.is_some_and(|t| t > since_ms)
        });
        let Some(e) = hit else { continue };
        let user = e["user_id"].as_str().unwrap_or_default();
        d.by = Some(if user == bot.to_string() {
            "Brim".into()
        } else {
            match names.get(user) {
                Some(n) => format!("{n} ({user})"),
                None => user.to_string(),
            }
        });
        let ms = e["id"]
            .as_str()
            .and_then(|i| i.parse().ok())
            .map(snowflake_ms);
        d.at = ms
            .and_then(chrono::DateTime::from_timestamp_millis)
            .map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string());
    }
}

async fn view(st: &AppState, guild: i64, level: Level) -> Res {
    let can_save_again = level >= Level::Owner;
    let Some((version, sqlx::types::Json(saved), at, by)) = newest(&st.db, guild).await? else {
        return Ok(Json(
            json!({"layout": null, "can_save_again": can_save_again}),
        ));
    };
    let layout = json!({
        "version": version,
        "saved_at": at.format("%Y-%m-%d %H:%M UTC").to_string(),
        "saved_by": by.to_string(),
    });
    // Discord differs from the layout until a Channel Setup push ends: no differences meanwhile.
    if brim_core::push::run::pushing(&st.db, guild).await? {
        return Ok(Json(json!({
            "layout": layout, "differences": [], "pushing": true, "can_save_again": can_save_again,
        })));
    }
    let (_, config) = store::current(&st.db, guild).await?;
    let l = ops::live(st, guild, &config).await?;
    let live = image_of(st, guild, &l).await?;
    let ids = saved.channels.iter().chain(&live.channels).map(|c| c.id);
    let t = temp_channels(&st.db, guild, ids).await?;
    let mut out = differences(&without(saved, &t.all), &without(live, &t.open));
    if !out.is_empty() {
        // shortcut: the newest 100 entries only; a busy server's older changes show no name.
        // Needs View Audit Log; without it the list still shows, with no names.
        let path = format!("/guilds/{guild}/audit-logs?limit=100");
        match st.discord.call(Method::GET, &path, None).await {
            Ok(a) => attribute(&mut out, &a, at.timestamp_millis(), l.setup.bot),
            Err(e) => tracing::warn!("layout: audit log read failed: {e:#}"),
        }
    }
    Ok(Json(json!({
        "layout": layout,
        "differences": out,
        "can_save_again": can_save_again,
    })))
}

pub(crate) async fn get_layout(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    let level = require(&st, &s, guild, Level::Admin, false).await?;
    view(&st, guild, level).await
}

/// "Save current server as layout". The first save needs a TA (Trusted Admin); saving again over
/// an existing layout adopts whatever Discord holds now, so it needs the Owner or an EO (Extra
/// Owner). Both need 2FA. A server with a serious security problem is not saved as correct.
async fn save(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    let level = require(&st, &s, guild, Level::Admin, true).await?;
    crate::sections::not_protecting(&st, guild).await?;
    // A clear answer before any Discord read; the INSERT below is the real guard.
    if level < Level::Owner && newest(&st.db, guild).await?.is_some() {
        return Err(AGAIN);
    }
    let (_, config) = store::current(&st.db, guild).await?;
    let l = ops::live(&st, guild, &config).await?;
    let blocking = blocking(
        &st.db,
        guild,
        &config,
        &l,
        &l.safety,
        l.bot_pos,
        &l.image.roles,
        &l.image.channels,
    )
    .await?
    .rows;
    if !blocking.is_empty() {
        return Ok(Json(json!({"saved": false, "blocking": blocking})));
    }
    let image = image_of(&st, guild, &l).await?;
    let t = temp_channels(&st.db, guild, image.channels.iter().map(|c| c.id)).await?;
    let image = without(image, &t.open);
    // Version and the Owner rule in one statement, so two saves cannot both be "the first".
    let version: Option<i32> = sqlx::query_scalar(
        "INSERT INTO server_layouts (guild_id, version, image, source, created_by)
         SELECT $1, coalesce(max(version), 0) + 1, $2, 'import', $3 FROM server_layouts
         WHERE guild_id = $1 HAVING $4 OR count(*) = 0
         RETURNING version",
    )
    .bind(guild)
    .bind(sqlx::types::Json(image))
    .bind(s.user_id)
    .bind(level >= Level::Owner)
    .fetch_optional(&st.db)
    .await?;
    let Some(version) = version else {
        return Err(AGAIN);
    };
    prune(&mut *st.db.acquire().await?, guild, version).await?;
    log_by(
        &st,
        &s,
        guild,
        &config,
        None,
        &format!("saved the current server as server layout v{version} (Layout Guard)."),
    )
    .await;
    // Just saved from this read, so nothing differs: no second read of Discord.
    Ok(Json(json!({
        "saved": true,
        "layout": {"version": version, "saved_at": chrono::Utc::now().format("%Y-%m-%d %H:%M UTC").to_string(), "saved_by": s.user_id.to_string()},
        "differences": [],
        "can_save_again": level >= Level::Owner,
    })))
}

/// After one of Brim's own setups (Auto Setup, a part turned on or off, the golden channel, log
/// setup, the verification channel, an Overview Fix): the saved layout takes in exactly the
/// channels, roles and server settings that setup wrote, so they do not show as "made in Discord".
/// Other differences stay. Nothing is saved without a layout, while a push runs, or when the result
/// has a serious problem the layout did not have. Best effort: a failure leaves the differences.
pub(crate) async fn record_own(
    st: &AppState,
    guild: i64,
    user: i64,
    note: &str,
    t: &crate::discord::Touched,
) {
    if t.channels.is_empty()
        && t.roles.is_empty()
        && t.channel_fields.is_empty()
        && t.role_fields.is_empty()
        && t.overwrites.is_empty()
        && t.moved_channels.is_empty()
        && t.moved_roles.is_empty()
        && t.settings.is_empty()
    {
        return;
    }
    if let Err(e) = try_record_own(st, guild, user, note, t).await {
        tracing::warn!(guild, "layout: taking in {note} failed: {e:?}");
    }
}

async fn try_record_own(
    st: &AppState,
    guild: i64,
    user: i64,
    note: &str,
    t: &crate::discord::Touched,
) -> Result<(), ApiError> {
    let Some((version, sqlx::types::Json(saved), ..)) = newest(&st.db, guild).await? else {
        return Ok(());
    };
    // A push or a protection (raid, panic, backup load) changes the server at the same time.
    if brim_core::push::run::pushing(&st.db, guild).await?
        || brim_core::protect::why(&st.db, guild).await?.is_some()
    {
        return Ok(());
    }
    let (_, config) = store::current(&st.db, guild).await?;
    let l = ops::live(st, guild, &config).await?;
    let ids = saved
        .channels
        .iter()
        .map(|c| c.id)
        .chain(l.image.channels.iter().map(|c| c.id));
    let temp = temp_channels(&st.db, guild, ids).await?;
    let live = without(image_of(st, guild, &l).await?, &temp.open);
    let image = take_in(&saved, &live, t, l.bot_pos);
    if image == saved {
        return Ok(());
    }
    if let (Some(was), Some(now)) = (&saved.settings, &image.settings) {
        if brim_core::push::roles::weaker(was, now).is_some() {
            return Ok(());
        }
    }
    let (after, before) = (
        safety_with(&l, image.settings.as_ref()),
        safety_with(&l, saved.settings.as_ref()),
    );
    let top = |img: &Image| bot_top(&img.roles, &l.setup.bot_roles, l.bot_pos);
    let new = blocking(
        &st.db,
        guild,
        &config,
        &l,
        &after,
        top(&image),
        &image.roles,
        &image.channels,
    )
    .await?;
    let old = blocking(
        &st.db,
        guild,
        &config,
        &l,
        &before,
        top(&saved),
        &saved.roles,
        &saved.channels,
    )
    .await?;
    if !new.new_since(&old).is_empty() {
        tracing::info!(
            guild,
            "layout: {note} not taken in, it has a serious problem"
        );
        return Ok(());
    }
    record(
        &mut *st.db.acquire().await?,
        guild,
        &image,
        "brim setup",
        user,
        note,
        version,
    )
    .await?;
    Ok(())
}

/// `saved` with exactly what `t` wrote taken from live: whole channels and roles it made or wrote
/// (gone ones removed), single overwrites, the place of what it only moved, and the server
/// settings it set. A change made by hand on the same channel or role in anything else stays out.
/// `bot_pos`: the place of Brim's highest role in `live`.
pub(crate) fn take_in(
    saved: &Image,
    live: &Image,
    t: &crate::discord::Touched,
    bot_pos: i64,
) -> Image {
    let mut out = saved.clone();
    for c in out.channels.iter_mut() {
        let Some(l) = live.channels.iter().find(|l| l.id == c.id) else {
            continue;
        };
        if let Some(f) = t.channel_fields.get(&c.id) {
            take_channel_fields(c, l, f);
        }
        if let Some(&parent) = t.moved_channels.get(&c.id) {
            c.position = l.position;
            if parent {
                c.parent = l.parent;
            }
        }
        for &(_, target) in t.overwrites.iter().filter(|(ch, _)| *ch == c.id) {
            c.overwrites.retain(|o| o.target != target);
            c.overwrites
                .extend(l.overwrites.iter().filter(|o| o.target == target).cloned());
        }
    }
    for r in out.roles.iter_mut() {
        if let Some(l) = live.roles.iter().find(|l| l.id == r.id) {
            if let Some(f) = t.role_fields.get(&r.id) {
                take_role_fields(r, l, f);
            }
        }
    }
    out.channels.retain(|c| !t.channels.contains(&c.id));
    out.channels.extend(
        live.channels
            .iter()
            .filter(|c| t.channels.contains(&c.id))
            .cloned(),
    );
    out.roles.retain(|r| !t.roles.contains(&r.id));
    out.roles.extend(
        live.roles
            .iter()
            .filter(|r| t.roles.contains(&r.id))
            .cloned(),
    );
    if !(t.roles.is_empty() && t.moved_roles.is_empty()) {
        place_roles(&mut out.roles, saved, live, t, bot_pos);
    }
    if let (Some(s), Some(l)) = (out.settings.as_mut(), live.settings.as_ref()) {
        for k in &t.settings {
            match k.as_str() {
                "verification_level" => s.verification = l.verification,
                "explicit_content_filter" => s.content_filter = l.content_filter,
                "default_message_notifications" => s.notifications = l.notifications,
                k if SETTINGS_MORE.contains(&k) => match l.more.get(k) {
                    Some(v) => {
                        s.more.insert(k.into(), v.clone());
                    }
                    None => {
                        s.more.remove(k);
                    }
                },
                _ => {}
            }
        }
    }
    out
}

/// Numbers `roles` again after a setup made or sorted some. A role order call of Brim moves only
/// the roles below its own, though the list can name them all: those above keep the saved order, so
/// a move made there by hand stays a difference.
fn place_roles(
    roles: &mut [RoleImg],
    saved: &Image,
    live: &Image,
    t: &crate::discord::Touched,
    bot_pos: i64,
) {
    use brim_core::roles::weave;
    let order = |img: &Image| {
        let mut l: Vec<&RoleImg> = img.roles.iter().filter(|r| r.id != img.guild).collect();
        l.sort_by_key(|r| (-r.position, r.id));
        l.into_iter().map(|r| r.id).collect::<Vec<_>>()
    };
    let (was, now) = (order(saved), order(live));
    let high = |id: &u64| {
        let r = live.roles.iter().find(|r| r.id == *id);
        r.is_some_and(|r| r.position >= bot_pos)
    };
    let base: Vec<u64> = match t.moved_roles.is_empty() {
        true => was.iter().filter(|r| now.contains(r)).copied().collect(),
        false => {
            let up = was.iter().filter(|r| high(r));
            up.chain(now.iter().filter(|r| !high(r))).copied().collect()
        }
    };
    let mut all = weave(&weave(&base, &now), &was);
    all.retain(|id| roles.iter().any(|r| r.id == *id));
    for r in roles {
        let at = all.iter().rev().position(|id| *id == r.id);
        r.position = at.map_or(0, |i| i as i64 + 1);
    }
}

type Fields = serde_json::Map<String, Value>;

/// The fields of a channel edit that Discord still has as sent. A field changed by hand since,
/// and every field the edit did not send, stays as saved.
fn take_channel_fields(c: &mut ChannelImg, l: &ChannelImg, f: &Fields) {
    let id = |v: &Value| v.as_str().and_then(|s| s.parse::<u64>().ok());
    for (k, v) in f {
        match k.as_str() {
            "name" if v.as_str() == Some(&l.name) => c.name.clone_from(&l.name),
            "topic" if v.as_str() == l.topic.as_deref() => c.topic.clone_from(&l.topic),
            "nsfw" if v.as_bool() == Some(l.nsfw) => c.nsfw = l.nsfw,
            "parent_id" if id(v) == l.parent => c.parent = l.parent,
            "position" if v.as_i64() == Some(l.position) => c.position = l.position,
            "permission_overwrites" => {
                let sent: std::collections::BTreeSet<_> = v
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|o| {
                        let n = |k: &str| {
                            o[k].as_str()
                                .and_then(|s| s.parse::<u64>().ok())
                                .or_else(|| o[k].as_u64())
                                .unwrap_or(0)
                        };
                        (n("id"), n("allow"), n("deny"))
                    })
                    .collect();
                let live: std::collections::BTreeSet<_> = l
                    .overwrites
                    .iter()
                    .map(|o| (o.target, o.allow, o.deny))
                    .collect();
                if sent == live {
                    c.overwrites.clone_from(&l.overwrites);
                }
            }
            _ => {}
        }
    }
}

/// [`take_channel_fields`] for a role edit.
fn take_role_fields(r: &mut RoleImg, l: &RoleImg, f: &Fields) {
    let num = |v: &Value| {
        v.as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .or_else(|| v.as_u64())
    };
    for (k, v) in f {
        match k.as_str() {
            "name" if v.as_str() == Some(&l.name) => r.name.clone_from(&l.name),
            "color" if num(v) == Some(l.color as u64) => r.color = l.color,
            "permissions" if num(v) == Some(l.permissions) => r.permissions = l.permissions,
            "hoist" if v.as_bool() == Some(l.hoist) => r.hoist = l.hoist,
            "mentionable" if v.as_bool() == Some(l.mentionable) => r.mentionable = l.mentionable,
            _ => {}
        }
    }
}

type VersionRow = (
    i32,
    String,
    i64,
    chrono::DateTime<chrono::Utc>,
    Option<String>,
);

/// The layout versions, newest first, for History: who, when and what made each one. A note can
/// name channels, so it needs the level that reads Channel Setup.
async fn versions(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    let level = require(&st, &s, guild, Level::Admin, false).await?;
    let rows: Vec<VersionRow> = sqlx::query_as(
        "SELECT version, source, created_by, created_at, note FROM server_layouts
             WHERE guild_id = $1 ORDER BY version DESC",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    let list: Vec<Value> = rows
        .into_iter()
        .map(|(v, source, by, at, note)| {
            json!({"version": v, "source": source, "by": by.to_string(),
                   "at": at.format("%Y-%m-%d %H:%M UTC").to_string(), "note": note})
        })
        .collect();
    Ok(Json(
        json!({"versions": list, "can_roll_back": level >= Level::Owner}),
    ))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RollbackBody {
    /// The newest version the user looked at.
    expected_version: i32,
}

/// Makes an older layout version current again, as a new version (history stays append-only).
/// Like saving again it changes what counts as correct, so it needs the Owner or an Extra Owner
/// with 2FA, and an old version with a serious problem is refused. Discord is not changed.
async fn rollback(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, version)): Path<(i64, i32)>,
    Json(b): Json<RollbackBody>,
) -> Res {
    require(&st, &s, guild, Level::Owner, true).await?;
    crate::sections::not_protecting(&st, guild).await?;
    const STALE: ApiError =
        ApiError::Busy("the server layout changed since you looked at it; reload, then roll back");
    let newest = newest(&st.db, guild).await?.map(|r| r.0);
    if newest != Some(b.expected_version) {
        return Err(STALE);
    }
    if version == b.expected_version {
        return Err(ApiError::BadRequest(
            "that version is already the current server layout".into(),
        ));
    }
    let image: Option<sqlx::types::Json<Image>> =
        sqlx::query_scalar("SELECT image FROM server_layouts WHERE guild_id = $1 AND version = $2")
            .bind(guild)
            .bind(version)
            .fetch_optional(&st.db)
            .await?;
    let Some(sqlx::types::Json(image)) = image else {
        return Err(ApiError::NotFound);
    };
    let (_, config) = store::current(&st.db, guild).await?;
    let l = ops::live(&st, guild, &config).await?;
    let blocking = blocking(
        &st.db,
        guild,
        &config,
        &l,
        &l.safety,
        l.bot_pos,
        &image.roles,
        &image.channels,
    )
    .await?
    .rows;
    if !blocking.is_empty() {
        return Ok(Json(json!({"saved": false, "blocking": blocking})));
    }
    // An older version can hold a ticket channel: it is not taken back into the layout.
    let t = temp_channels(&st.db, guild, image.channels.iter().map(|c| c.id)).await?;
    let image = without(image, &t.all);
    let note = format!("Rolled back to v{version}");
    let Some(new) = record(
        &mut *st.db.acquire().await?,
        guild,
        &image,
        "rollback",
        s.user_id,
        &note,
        b.expected_version,
    )
    .await?
    else {
        return Err(STALE);
    };
    log_by(&st, &s, guild, &config, None, &format!("rolled the server layout back to v{version}, saved as v{new} (Layout Guard). Discord is not changed."))
    .await;
    Ok(Json(json!({"saved": true, "version": new})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use brim_antinuke::OverwriteImg;
    use brim_antinuke::Settings;
    use brim_core::push::channels::{Ctx, Draft};

    /// Brim's own setup comes in; a change made in Discord on another channel stays a difference.
    #[test]
    fn a_setup_takes_in_only_what_it_wrote() {
        let saved = server();
        let mut live = saved.clone();
        live.channels.push(ch(900, "golden-channel", 0, None, 9));
        live.channels.push(ch(901, "made-by-hand", 0, None, 10));
        live.roles.push(role(950, "Quarantine", 4));
        let mut t = crate::discord::Touched::default();
        t.channels.insert(900);
        t.roles.insert(950);
        let image = take_in(&saved, &live, &t, 9);
        let names: Vec<(String, String)> = changes(&image, &live);
        assert!(
            !names
                .iter()
                .any(|(n, _)| n == "golden-channel" || n == "Quarantine"),
            "{names:?}"
        );
        assert!(names.iter().any(|(n, _)| n == "made-by-hand"), "{names:?}");
        // A channel the setup removed leaves the layout too.
        let mut t = crate::discord::Touched::default();
        t.channels.insert(saved.channels[0].id);
        let mut gone = saved.clone();
        gone.channels.remove(0);
        assert_eq!(take_in(&saved, &gone, &t, 9).channels, gone.channels);
        // A move takes only the place, and one overwrite only that overwrite: a rename made by
        // hand on the same channel and a role's new permissions stay a difference.
        let mut live = saved.clone();
        live.channels[0].position += 5;
        live.channels[0].name = "renamed-by-hand".into();
        // Moderators and Member changed places.
        (live.roles[2].position, live.roles[3].position) = (1, 2);
        live.roles[2].permissions = 8;
        let mut t = crate::discord::Touched::default();
        t.moved_channels.insert(live.channels[0].id, false);
        t.moved_roles.insert(live.roles[2].id);
        let image = take_in(&saved, &live, &t, 9);
        assert_eq!(image.channels[0].position, live.channels[0].position);
        assert_eq!(image.channels[0].name, saved.channels[0].name);
        assert_eq!(image.roles[2].position, live.roles[2].position);
        assert_eq!(image.roles[2].permissions, saved.roles[2].permissions);
        // An edit takes in what it sent and Discord still has; a field changed by hand since
        // (the colour here) stays a difference.
        (live.roles[0].color, live.roles[0].permissions) = (9, 8);
        let mut t = crate::discord::Touched::default();
        let f = json!({"permissions": "8", "color": 5});
        t.role_fields
            .insert(live.roles[0].id, f.as_object().unwrap().clone());
        let image = take_in(&saved, &live, &t, 9);
        assert_eq!(image.roles[0].permissions, 8);
        assert_eq!(image.roles[0].color, saved.roles[0].color);
    }

    fn role(id: u64, name: &str, position: i64) -> RoleImg {
        RoleImg {
            more: Default::default(),
            id,
            name: name.into(),
            color: 0,
            permissions: 0,
            position,
            hoist: false,
            mentionable: false,
            managed: false,
            bot: false,
        }
    }

    fn ch(id: u64, name: &str, kind: u8, parent: Option<u64>, position: i64) -> ChannelImg {
        ChannelImg {
            more: Default::default(),
            id,
            name: name.into(),
            kind,
            parent,
            position,
            topic: None,
            nsfw: false,
            overwrites: vec![],
        }
    }

    fn server() -> Image {
        Image {
            guild: 1,
            name: "S".into(),
            roles: vec![
                role(1, "@everyone", 0),
                role(10, "Admins", 3),
                role(11, "Moderators", 2),
                role(12, "Member", 1),
            ],
            channels: vec![
                ch(20, "Staff", CATEGORY, None, 0),
                ch(21, "staff-chat", 0, Some(20), 0),
                ch(22, "admin-chat", 0, Some(20), 1),
                ch(23, "mod-notes", 0, Some(20), 2),
                ch(26, "mod-log", 0, Some(20), 3),
                ch(24, "general", 0, None, 0),
            ],
            settings: Some(Settings {
                name: "S".into(),
                system_channel: Some(24),
                ..Default::default()
            }),
            webhooks: None,
        }
    }

    /// A setup on a server with roles above Brim's: it makes one, and its list names every role.
    #[test]
    fn a_role_list_takes_in_nothing_above_brim() {
        let mut saved = server();
        for (r, at) in saved.roles[1..].iter_mut().zip([5, 4, 1]) {
            r.position = at;
        }
        let mut brim = role(15, "Brim", 2);
        brim.managed = true;
        saved.roles.push(brim);
        saved.roles.push(role(16, "VIP", 3));
        // Top down before: Admins, Moderators, VIP, Brim, Member. A person swapped the first two.
        let mut live = saved.clone();
        for (id, at) in [(11, 6), (10, 5), (16, 4), (15, 3), (12, 1)] {
            live.roles.iter_mut().find(|r| r.id == id).unwrap().position = at;
        }
        live.roles.push(role(50, "Quarantine", 2));
        let mut t = crate::discord::Touched::default();
        t.roles.insert(50);
        let moved = |t: &_| changes(&take_in(&saved, &live, t, 3), &live);
        let by_hand = [("Admins".to_string(), changed(&["place in the role order"]))];
        let one = |l: Vec<(String, String)>| {
            assert!(l.len() == 1 && l[0].1 == by_hand[0].1, "{l:?}");
            assert!(["Admins", "Moderators"].contains(&&*l[0].0), "{l:?}");
        };
        one(moved(&t));
        t.moved_roles = live
            .roles
            .iter()
            .map(|r| r.id)
            .filter(|r| *r != 1)
            .collect();
        one(moved(&t));
    }

    fn changes(saved: &Image, live: &Image) -> Vec<(String, String)> {
        let mut v: Vec<_> = differences(saved, live)
            .into_iter()
            .map(|d| (d.name, d.change))
            .collect();
        v.sort();
        v
    }

    #[test]
    fn ticket_channels_are_no_difference_open_or_closed() {
        let saved = server();
        let mut live = server();
        live.channels.push(ch(90, "ticket-1", 0, Some(20), 4));
        let open = HashSet::from([90]);
        assert!(differences(&saved, &without(live.clone(), &open)).is_empty());
        // A layout saved with an open ticket in it: the ticket closes and its channel goes.
        let mut old = server();
        old.channels.push(ch(90, "ticket-1", 0, Some(20), 4));
        assert!(differences(&without(old.clone(), &open), &server()).is_empty());
        // The ticket is closed but its channel was not deleted: it counts like any other channel.
        assert_eq!(
            changes(&without(old, &open), &live),
            [("ticket-1".into(), NEW.into())]
        );
    }

    #[tokio::test]
    async fn temp_channels_come_from_the_ticket_and_lock_records() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_800_000_000 + std::process::id() as i64;
        let c = g * 10;
        sqlx::query(
            "INSERT INTO tickets (guild_id, number, channel_id, user_id, status, closed_at)
             VALUES ($1, 1, $2, 5, 'open', NULL), ($1, 2, $2 + 1, 5, 'closed', now()),
                    ($1, 3, $2 + 2, 6, 'closing', NULL)",
        )
        .bind(g)
        .bind(c)
        .execute(&db)
        .await
        .unwrap();
        let ids = [c, c + 1, c + 2, c + 3, c + 4].map(|i| i as u64);
        sqlx::query(
            "INSERT INTO temp_voice_channels (channel_id, guild_id, creator_id, owner_id)
             VALUES ($2 + 4, $1, 5, 5)",
        )
        .bind(g)
        .bind(c)
        .execute(&db)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO lock_snapshots (guild_id, kind, snapshot, state)
             VALUES ($1, 'Some(Server)', jsonb_build_object('locked_channel', $2 + 3), 'locked'),
                    ($1, 'Some(Channels)', '{\"locked_channel\": null}', 'locked')",
        )
        .bind(g)
        .bind(c)
        .execute(&db)
        .await
        .unwrap();
        let t = temp_channels(&db, g, ids.into_iter()).await.unwrap();
        for sql in [
            "DELETE FROM tickets WHERE guild_id = $1",
            "DELETE FROM lock_snapshots WHERE guild_id = $1",
            "DELETE FROM temp_voice_channels WHERE guild_id = $1",
        ] {
            sqlx::query(sql).bind(g).execute(&db).await.unwrap();
        }
        let c = c as u64;
        assert_eq!(t.open, HashSet::from([c, c + 2, c + 3, c + 4]));
        assert_eq!(t.all, HashSet::from([c, c + 1, c + 2, c + 3, c + 4]));
        assert_eq!(t.lock, HashSet::from([c + 3]), "the lock's #server-locked");
        assert_eq!(
            t.voice,
            HashSet::from([c + 4]),
            "a temporary voice channel is no ticket"
        );
        // Another server's ticket record does not count here.
        let none = temp_channels(&db, g + 1, ids.into_iter()).await.unwrap();
        assert!(none.all.is_empty());
    }

    #[test]
    fn the_same_server_has_no_differences() {
        assert!(differences(&server(), &server()).is_empty());
    }

    #[test]
    fn opening_a_staff_channel_and_everyone_perms_are_differences() {
        let mut live = server();
        live.channels[1].overwrites.push(OverwriteImg {
            target: 1,
            is_role: true,
            allow: 1024,
            deny: 0,
        });
        live.roles[0].permissions = 8;
        assert_eq!(
            changes(&server(), &live),
            vec![
                (
                    "@everyone".into(),
                    "Changed in Discord: Discord permissions".into()
                ),
                (
                    "staff-chat".into(),
                    "Changed in Discord: who can see or write".into()
                ),
            ]
        );
    }

    #[test]
    fn made_deleted_renamed_and_moved_objects_are_named() {
        let mut live = server();
        live.roles.retain(|r| r.id != 11);
        live.roles.push(role(13, "Hacker", 4));
        live.channels[5].name = "chat".into();
        live.channels[3].parent = None;
        live.channels.push(ch(25, "spam", 0, None, 1));
        assert_eq!(
            changes(&server(), &live),
            vec![
                ("Hacker".into(), NEW.into()),
                ("Moderators".into(), GONE.into()),
                ("chat".into(), "Changed in Discord: name".into()),
                ("mod-notes".into(), "Changed in Discord: category".into()),
                ("spam".into(), NEW.into()),
            ]
        );
    }

    #[test]
    fn one_moved_item_is_one_difference() {
        let mut live = server();
        // Member moved to the top: Admins and Moderators only shift down, they did not move.
        live.roles[3].position = 4;
        // admin-chat moved to the end of Staff.
        live.channels[2].position = 4;
        assert_eq!(
            changes(&server(), &live),
            vec![
                (
                    "Member".into(),
                    "Changed in Discord: place in the role order".into()
                ),
                (
                    "admin-chat".into(),
                    "Changed in Discord: place in the list".into()
                ),
            ]
        );
    }

    #[test]
    fn server_settings_compare_through_the_id_map_and_managed_roles_are_skipped() {
        let mut live = server();
        // general deleted and made again with a new id: the system channel still points at it.
        live.channels[5].id = 99;
        live.settings.as_mut().unwrap().system_channel = Some(99);
        live.settings.as_mut().unwrap().verification = 0;
        let mut bot = role(50, "SomeBot", 5);
        bot.managed = true;
        live.roles.push(bot);
        assert!(differences(&server(), &live).is_empty());
        live.settings.as_mut().unwrap().verification = 2;
        live.settings.as_mut().unwrap().name = "T".into();
        assert_eq!(
            changes(&server(), &live),
            vec![(
                "T".into(),
                "Changed in Discord: server name, verification level".into()
            )]
        );
        // A saved server detail that Discord no longer has shows by its own name.
        let mut saved = server();
        saved.settings.as_mut().unwrap().name = "T".into();
        saved.settings.as_mut().unwrap().verification = 2;
        saved.settings.as_mut().unwrap().more = [("description".to_string(), json!("Hi"))].into();
        assert_eq!(
            changes(&saved, &live),
            vec![("T".into(), "Changed in Discord: server details".into())]
        );
    }

    #[test]
    fn bot_role_overwrites_match_and_a_new_dangerous_bot_role_shows() {
        let mut saved = server();
        let mut bot = role(50, "Brim", 5);
        bot.managed = true;
        saved.roles.push(bot.clone());
        saved.channels[1].overwrites.push(OverwriteImg {
            target: 50,
            is_role: true,
            allow: 1024,
            deny: 0,
        });
        let mut live = saved.clone();
        assert!(differences(&saved, &live).is_empty());
        let mut evil = role(51, "EvilBot", 6);
        (evil.managed, evil.permissions) = (true, 8);
        let mut calm = role(52, "MusicBot", 6);
        calm.managed = true;
        live.roles.extend([evil, calm]);
        live.roles[4].permissions = 8;
        assert_eq!(
            changes(&saved, &live),
            vec![
                (
                    "Brim".into(),
                    "Changed in Discord: Discord permissions".into()
                ),
                ("EvilBot".into(), NEW_BOT.into()),
            ]
        );
    }

    #[test]
    fn moved_keeps_the_longest_run() {
        assert!(moved(&[1, 2, 3], &[1, 2, 3]).is_empty());
        assert_eq!(moved(&[1, 2, 3, 4], &[4, 1, 2, 3]), HashSet::from([4]));
        assert_eq!(moved(&[1, 2, 3], &[1, 3]), HashSet::new());
    }

    #[test]
    fn only_audit_entries_after_the_save_are_named() {
        let since = snowflake_ms(1 << 40);
        let mut d = vec![
            diff("channel", "a", "x".into(), 5),
            diff("channel", "b", "x".into(), 6),
        ];
        let audit = json!({
            "users": [{"id": "7", "username": "eve", "global_name": null}],
            "audit_log_entries": [
                {"id": (2u64 << 40).to_string(), "target_id": "5", "user_id": "7"},
                {"id": (1u64 << 39).to_string(), "target_id": "6", "user_id": "7"},
            ]
        });
        attribute(&mut d, &audit, since, 9);
        assert_eq!(d[0].by.as_deref(), Some("eve (7)"));
        assert!(d[0].at.is_some());
        assert_eq!(d[1].by, None);
    }

    fn ctx(live: &Image) -> Ctx {
        Ctx {
            guild: 1,
            bot: 7,
            staff: vec![11],
            levels: vec![],
            staff_role: None,
            admins: vec![11],
            owners: vec![],
            locked: false,
            roles: live.roles.clone(),
            setup: brim_antinuke::security::Setup {
                quarantine_role: None,
                log_fallback: true,
                unwhitelisted_staff: vec![],
                bot_roles: vec![],
                mod_log: true,
                modules: vec![],
                main_roles: vec![],
                mod_roles: vec![],
                trusted: vec![7],
                log_channels: vec![],
                bot: 7,
                verification_channel: None,
                quarantine_channel: None,
                enforce_quarantine: true,
                verification_roles: vec![],
                staff_roles: vec![],
            },
            bot_pos: 10,
        }
    }

    fn draft(v: Value) -> Draft {
        serde_json::from_value(json!({ "items": v })).unwrap()
    }

    fn chan<'a>(img: &'a Image, name: &str) -> &'a ChannelImg {
        img.channels.iter().find(|c| c.name == name).unwrap()
    }

    #[test]
    fn a_push_lands_in_the_layout_with_the_new_ids() {
        let saved = server();
        let live = saved.clone();
        let d = draft(json!({
            "24": {"name": "chat"},
            "26": {"delete": true},
            "new-0": {"kind": 4, "name": "Fun"},
            "new-1": {"kind": 0, "name": "memes", "parent": "new-0"},
        }));
        let made = HashMap::from([
            ("new-0".into(), "900".into()),
            ("new-1".into(), "901".into()),
        ]);
        let img = with_draft(&saved, &live, &d, &ctx(&live), &made)
            .unwrap()
            .unwrap();
        assert_eq!(chan(&img, "chat").id, 24);
        assert!(!img.channels.iter().any(|c| c.id == 26));
        assert_eq!(chan(&img, "Fun").id, 900);
        assert_eq!(chan(&img, "memes").id, 901);
        assert_eq!(chan(&img, "memes").parent, Some(900));
        // The push's own changes are no difference afterwards.
        let mut after = live.clone();
        after.channels = img.channels.clone();
        assert!(differences(&img, &after).is_empty());
        // A made channel without its new id is not saved half right.
        assert!(with_draft(&saved, &live, &d, &ctx(&live), &HashMap::new()).is_err());
    }

    /// A Discard makes deleted channels again with new ids: the layout holds each of them once,
    /// and the settings and the channels of a remade category name the new ids.
    #[test]
    fn a_channel_made_again_takes_the_place_of_the_old_one() {
        let saved = server();
        let mut live = server();
        live.channels.retain(|c| ![20, 24].contains(&c.id));
        for c in &mut live.channels {
            c.parent = None;
        }
        let d = draft(json!({
            "new-0": {"kind": 4, "name": "Staff", "position": 0, "was": 20},
            "new-1": {"kind": 0, "name": "general", "position": 0, "was": 24},
            "22": {"parent": "new-0", "position": 1},
        }));
        let made = HashMap::from([
            ("new-0".into(), "900".into()),
            ("new-1".into(), "901".into()),
        ]);
        let img = with_draft(&saved, &live, &d, &ctx(&live), &made)
            .unwrap()
            .unwrap();
        assert_eq!(img.channels.len(), saved.channels.len());
        assert_eq!(chan(&img, "Staff").id, 900);
        assert_eq!(chan(&img, "general").id, 901);
        // 22 is in the draft, 21 keeps its saved category.
        assert_eq!(chan(&img, "staff-chat").parent, Some(900));
        assert_eq!(chan(&img, "admin-chat").parent, Some(900));
        assert_eq!(img.settings.unwrap().system_channel, Some(901));
    }

    #[test]
    fn discord_changes_on_other_channels_are_not_adopted() {
        let saved = server();
        let mut live = server();
        // Opened to everyone in Discord, and general deleted and made again with a new id.
        live.channels[1].overwrites.push(OverwriteImg {
            target: 1,
            is_role: true,
            allow: 1024,
            deny: 0,
        });
        live.channels[5].id = 99;
        live.settings.as_mut().unwrap().system_channel = Some(99);
        let d = draft(json!({"99": {"name": "lobby"}}));
        let img = with_draft(&saved, &live, &d, &ctx(&live), &HashMap::new())
            .unwrap()
            .unwrap();
        assert!(chan(&img, "staff-chat").overwrites.is_empty());
        // The remade channel is the same layout channel, now under its live id.
        assert_eq!(chan(&img, "lobby").id, 99);
        assert_eq!(img.channels.len(), saved.channels.len());
        assert_eq!(img.settings.as_ref().unwrap().system_channel, Some(99));
        assert_eq!(
            changes(&img, &{
                let mut l = live.clone();
                l.channels[5].name = "lobby".into();
                l
            }),
            vec![(
                "staff-chat".into(),
                "Changed in Discord: who can see or write".into()
            )]
        );
    }

    #[test]
    fn a_discord_made_channel_the_push_edits_comes_in_with_its_category() {
        let saved = server();
        let mut live = server();
        live.channels.push(ch(30, "Games", CATEGORY, None, 1));
        live.channels.push(ch(31, "chess", 0, Some(30), 0));
        live.channels.push(ch(32, "spam", 0, None, 1));
        let d = draft(json!({"31": {"name": "chess-club"}}));
        let img = with_draft(&saved, &live, &d, &ctx(&live), &HashMap::new())
            .unwrap()
            .unwrap();
        assert_eq!(chan(&img, "chess-club").parent, Some(30));
        assert!(img.channels.iter().any(|c| c.id == 30));
        assert!(!img.channels.iter().any(|c| c.id == 32));
    }

    #[test]
    fn a_deleted_system_channel_leaves_the_settings() {
        let saved = server();
        let d = draft(json!({"24": {"delete": true}}));
        let img = with_draft(&saved, &saved, &d, &ctx(&saved), &HashMap::new())
            .unwrap()
            .unwrap();
        assert_eq!(img.settings.unwrap().system_channel, None);
    }

    #[test]
    fn a_draft_that_changes_nothing_saves_no_version() {
        let saved = server();
        let d = draft(json!({"24": {"name": "general"}}));
        assert_eq!(
            with_draft(&saved, &saved, &d, &ctx(&saved), &HashMap::new()),
            Ok(None)
        );
    }

    #[test]
    fn a_role_and_server_push_lands_in_the_layout() {
        let mut saved = server();
        saved.channels[0].overwrites.push(OverwriteImg {
            target: 12,
            is_role: true,
            allow: 0,
            deny: 1024,
        });
        let d: Draft = serde_json::from_value(json!({
            "roles": {"11": {"name": "Mods", "color": 255}, "12": {"delete": true}, "new-1": {"name": "Fans"}},
            "role_order": ["new-1", "10", "11"],
            "server": {"name": "Home", "afk_timeout": 900},
        }))
        .unwrap();
        let made = HashMap::from([("new-1".into(), "900".into())]);
        let img = with_draft(&saved, &saved, &d, &ctx(&saved), &made)
            .unwrap()
            .unwrap();
        let names: Vec<(&str, i64)> = img
            .roles
            .iter()
            .map(|r| (r.name.as_str(), r.position))
            .collect();
        assert_eq!(
            names,
            [("Fans", 3), ("Admins", 2), ("Mods", 1), ("@everyone", 0)]
        );
        assert_eq!(img.roles[0].id, 900);
        // The deleted role's overwrite goes with it, as in Discord.
        assert!(img.channels[0].overwrites.is_empty());
        let s = img.settings.clone().unwrap();
        assert_eq!(
            (s.name.as_str(), s.afk_timeout, s.system_channel),
            ("Home", 900, Some(24))
        );
        // What the push made is no difference afterwards.
        let after = Image {
            channels: img.channels.clone(),
            roles: img.roles.clone(),
            ..img.clone()
        };
        assert!(differences(&img, &after).is_empty());
        // A new role without its id is not saved half right.
        assert!(with_draft(&saved, &saved, &d, &ctx(&saved), &HashMap::new()).is_err());
        // A channel-only draft leaves the saved roles exactly as they are.
        let d = draft(json!({"24": {"name": "chat"}}));
        let img = with_draft(&saved, &saved, &d, &ctx(&saved), &HashMap::new())
            .unwrap()
            .unwrap();
        assert_eq!(img.roles, saved.roles);
    }
}
