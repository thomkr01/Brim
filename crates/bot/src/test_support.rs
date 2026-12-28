//! Test harness shared by the DB tests: a scratch Postgres (DATABASE_URL) and a small local mock
//! of Discord's REST API. The tests run only when DATABASE_URL is set.
use crate::app::App;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex as StdMutex},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use twilight_model::id::{marker::GuildMarker, Id};

pub(crate) const ME: u64 = 1;
pub(crate) const BOT_OWNER: u64 = 2;

/// A READY test marks every configured server in the shared test DB as left (as the bot does with
/// the servers a READY leaves out), so it and every test whose sweep skips left servers take turns.
pub(crate) static GUILD_LEFT: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Default)]
pub(crate) struct Mock {
    pub(crate) bans: HashMap<(u64, u64), String>,
    /// The status of every ban of many people in one call; 0: it works.
    pub(crate) fail_bulk: u16,
    /// Messages a read answers in full, by message id (else only the id and channel).
    pub(crate) messages: HashMap<String, Value>,
    /// Members who joined a moment ago (the member reply says so).
    pub(crate) just_joined: Vec<u64>,
    /// When a member joined (unix seconds), by (guild, user); 2020 when not set.
    pub(crate) joined: HashMap<(u64, u64), i64>,
    /// Requests that begin with this text ("GET /guilds/5/roles") fail with 502.
    pub(crate) fail_at: Option<String>,
    /// The same, once this many of them went through.
    pub(crate) fail_after: Option<(String, usize)>,
    /// The next request that begins with this text is done, but its answer is lost (502).
    pub(crate) lose_at: Option<String>,
    pub(crate) owners: HashMap<u64, u64>,
    /// Guild -> its system channel.
    pub(crate) system_channels: HashMap<u64, u64>,
    /// What a member search finds, in Discord's order: (user, username).
    pub(crate) search: Vec<(u64, &'static str)>,
    /// Members by (guild, user) with their role ids.
    pub(crate) members: HashMap<(u64, u64), Vec<u64>>,
    pub(crate) fail_get: bool,
    /// A GET whose path holds this text waits until this changes, so a test can prove who waits.
    pub(crate) hang: Option<String>,
    /// The paths that wait there.
    pub(crate) hung: std::collections::BTreeSet<String>,
    /// Giving this role answers 404: it was deleted.
    pub(crate) gone_role: Option<u64>,
    pub(crate) fail_put: bool,
    /// Every role add answers 403 (Missing Permissions).
    pub(crate) fail_role_add: bool,
    /// Giving this one role is refused, as for a role above the bot's.
    pub(crate) refuse_role: Option<u64>,
    /// Role adds for this one member are refused, for a reason that is not Brim's rank.
    pub(crate) refuse_member: Option<u64>,
    pub(crate) fail_put_5xx: bool,
    pub(crate) fail_member: bool,
    /// Member counts by guild; 500 when not set.
    pub(crate) sizes: HashMap<u64, u64>,
    /// Guilds where the bot (ME) joined only now.
    pub(crate) new_bot: Vec<u64>,
    /// User ids that are bot accounts.
    pub(crate) bots: Vec<u64>,
    pub(crate) fail_user: bool,
    /// Roles by guild: (id, managed, permissions, position). A member role list naming a role
    /// missing here is refused, as Discord does, once the guild has any.
    pub(crate) roles: HashMap<u64, Vec<(u64, bool, u64, i64)>>,
    /// Channels whose messages fail (a log channel the bot cannot see).
    pub(crate) fail_channels: Vec<u64>,
    /// Channels Discord no longer has: a read answers Unknown Channel (10003).
    pub(crate) gone_channels: Vec<u64>,
    /// The embeds of Discord's answer to a new message.
    pub(crate) posted_embeds: Option<Value>,
    /// Messages that were deleted: a read answers Unknown Message (10008).
    pub(crate) gone_messages: Vec<u64>,
    /// Role permission edits fail (the role is above the bot).
    pub(crate) fail_role_edit: bool,
    /// Changes of a `live` server (not its messages) that fail: how many go through first, how many fail then, and the
    /// status they get.
    pub(crate) fail_writes: Option<(usize, usize, u16)>,
    /// Members by (guild, user) timed out until this ISO time.
    pub(crate) timeouts: HashMap<(u64, u64), String>,
    /// Managed role -> the bot it belongs to (its tags.bot_id).
    pub(crate) bot_roles: HashMap<u64, u64>,
    /// Role -> its tags as Discord's JSON, over `bot_roles` (linked or subscription roles).
    pub(crate) role_tags: HashMap<u64, Value>,
    /// Log and DM messages fail with 403.
    pub(crate) fail_message: bool,
    /// DM messages (channel 77) fail with 403 "Cannot send messages to this user".
    pub(crate) dms_closed: bool,
    /// Log and DM messages fail with 502.
    pub(crate) fail_message_5xx: bool,
    /// Messages are not deleted together (400).
    pub(crate) no_bulk: bool,
    /// Channel deletes fail with 500.
    pub(crate) fail_delete_channel: bool,
    /// Audit log entries any audit log lookup returns.
    pub(crate) audit: Vec<Value>,
    /// The next this many audit log lookups fail with 500.
    pub(crate) fail_audit: u32,
    /// Role member count lookups fail with 500.
    pub(crate) fail_counts: bool,
    /// Permission overwrites by channel, as a channel lookup returns them.
    pub(crate) overwrites: HashMap<u64, Vec<Value>>,
    /// The guild an `overwrites` channel answers with; none when not set.
    pub(crate) channel_guild: HashMap<u64, u64>,
    /// Channel -> its category, for `GET /channels/{id}`.
    pub(crate) parents: HashMap<u64, u64>,
    /// Channels the mock can GET: id -> (guild, whether @everyone may view it).
    pub(crate) text_channels: HashMap<u64, (u64, bool)>,
    /// The messages a channel list answers (newest first), whatever the channel.
    pub(crate) recent: Vec<Value>,
    /// Member role-list edits fail with 500.
    pub(crate) fail_member_edit: bool,
    /// Channels by guild, as Discord's JSON array; `[]` when not set.
    pub(crate) channels: HashMap<u64, Value>,
    /// Audit log entries by guild, newest first; `audit` when not set.
    pub(crate) audit_by_guild: HashMap<u64, Vec<Value>>,
    /// Native AutoMod rules by guild, as Discord's JSON.
    pub(crate) rules: HashMap<u64, Vec<Value>>,
    /// Users who reacted to any message, as a reaction list returns them.
    pub(crate) reacted: Vec<u64>,
    /// AutoMod rule lookups fail with 500.
    pub(crate) fail_rules: bool,
    /// Reading the AutoMod rules is held back by Discord for this many seconds.
    pub(crate) rules_wait: Option<u32>,
    /// Onboarding by guild, as Discord's JSON; 404 (none set up) when not set.
    pub(crate) onboarding: HashMap<u64, Value>,
    /// Invites by guild: (code, uses, inviter).
    pub(crate) invites: HashMap<u64, Vec<(&'static str, u64, u64)>>,
    pub(crate) log: Vec<String>,
    /// Guild -> (status, Discord code) its GET answers with instead.
    pub(crate) guild_err: HashMap<u64, (u16, u64)>,
    /// Channels made get this id and the next ones above it; 0 keeps the one fixed id 610.
    pub(crate) next_channel: u64,
    /// Load tests: how long each answer takes (Discord's round trip); also sends large rate limits.
    pub(crate) delay_ms: u64,
    /// Extra wait (ms) for a request whose path holds the text: one slow channel or server.
    pub(crate) slow: Vec<(String, u64)>,
    /// Member list pages asked for so far, and the one (counting from 1; 0 for none) that fails with 500.
    pub(crate) member_pages: usize,
    pub(crate) fail_member_page: usize,
    /// Requests being answered now, and the most at once.
    pub(crate) inflight: usize,
    pub(crate) max_inflight: usize,
    /// When each request came in.
    pub(crate) at: Vec<std::time::Instant>,
    /// Message posts get Discord's limit of 5 per 5 seconds per channel (with `delay_ms`):
    /// channel -> (window start, posts in it).
    pub(crate) post_limit: Option<HashMap<u64, (std::time::Instant, u32)>>,
    /// Calls ("METHOD /path") that Discord holds for these seconds.
    pub(crate) held: Option<(String, u64)>,
    /// Answers with 429.
    pub(crate) too_many: usize,
    /// Whole servers for load tests, by guild: their roles and channels are made, changed and
    /// deleted by the calls, as on Discord. A server here answers before every route below.
    pub(crate) live: HashMap<u64, Live>,
}

/// One whole server of the mock: the guild, its roles and its channels as Discord's JSON.
#[derive(Default, Clone)]
pub(crate) struct Live {
    pub(crate) guild: Value,
    pub(crate) roles: Vec<Value>,
    pub(crate) channels: Vec<Value>,
    pub(crate) emojis: Vec<Value>,
    pub(crate) stickers: Vec<Value>,
    pub(crate) sounds: Vec<Value>,
}

impl Live {
    /// A server with only @everyone (`perms`) and no channels.
    pub(crate) fn new(id: u64, owner: u64, perms: u64) -> Live {
        let mut everyone = new_role(id);
        everyone["name"] = json!("@everyone");
        everyone["permissions"] = json!(perms.to_string());
        everyone["position"] = json!(0);
        Live {
            guild: guild(&id.to_string(), owner, 2),
            roles: vec![everyone],
            ..Default::default()
        }
    }

    /// Adds a role of this JSON over the defaults; its position is the next one up.
    pub(crate) fn role(&mut self, id: u64, fields: Value) -> &mut Self {
        let mut r = new_role(id);
        r["position"] = json!(self.roles.len());
        merge(&mut r, &fields);
        self.roles.push(r);
        self
    }

    /// Adds a channel of this JSON over the defaults; its position is the next one.
    pub(crate) fn channel(&mut self, id: u64, fields: Value) -> &mut Self {
        let gid = self.guild["id"].clone();
        let mut c = new_channel(id, &gid, self.channels.len());
        merge(&mut c, &fields);
        self.channels.push(c);
        self
    }

    pub(crate) fn named(&self, name: &str) -> Option<&Value> {
        self.roles
            .iter()
            .chain(&self.channels)
            .find(|x| x["name"] == name)
    }
}

fn new_role(id: u64) -> Value {
    json!({"id": id.to_string(), "name": "new role", "color": 0,
        "colors": {"primary_color": 0, "secondary_color": null, "tertiary_color": null},
        "hoist": false, "managed": false, "mentionable": false, "permissions": "0", "position": 1,
        "flags": 0, "icon": null, "unicode_emoji": null})
}

fn new_channel(id: u64, guild: &Value, position: usize) -> Value {
    json!({"id": id.to_string(), "type": 0, "guild_id": guild, "name": "new", "position": position,
        "permission_overwrites": [], "parent_id": null, "nsfw": false, "topic": null})
}

/// Sets each key of `body` on `x`, as a Discord PATCH or create does; a new forum tag gets an id.
fn merge(x: &mut Value, body: &Value) {
    for (k, v) in body.as_object().into_iter().flatten() {
        x[k] = v.clone();
    }
    let base = x["id"]
        .as_str()
        .and_then(|i| i.parse::<u64>().ok())
        .unwrap_or(0)
        * 10;
    let tags = x.get_mut("available_tags").and_then(Value::as_array_mut);
    for (n, t) in tags.into_iter().flatten().enumerate() {
        if t.get("id").is_none_or(Value::is_null) {
            t["id"] = json!((base + n as u64).to_string());
        }
        for k in ["emoji_id", "emoji_name"] {
            if t.get(k).is_none() {
                t[k] = Value::Null;
            }
        }
    }
}

fn refusal(status: u16, code: u64) -> (u16, String) {
    (status, json!({"code": code, "message": "x"}).to_string())
}

/// The roles after this position list, each on a place of its own as Discord numbers them (a tie by
/// id, the older role higher). None when Discord refuses it (tests/e2e/strict/guild.py): it changes
/// the order at or above the bot's role, or gives a number that is not below the bot's without
/// naming its role. A server where the bot has no role takes any list.
fn sorted(roles: &[Value], list: &[Value]) -> Option<Vec<Value>> {
    let num = |v: &Value| v.as_str().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    let order = |l: &[Value]| {
        let mut l = l.to_vec();
        l.sort_by_key(|r| (r["position"].as_i64(), std::cmp::Reverse(num(&r["id"]))));
        l.iter().map(|r| r["id"].clone()).collect::<Vec<_>>()
    };
    let mut new = roles.to_vec();
    for r in &mut new {
        if let Some(p) = list.iter().find(|p| p["id"] == r["id"]) {
            r["position"] = p["position"].clone();
        }
    }
    let (was, now) = (order(roles), order(&new));
    if let Some(bot) = new.iter().find(|r| num(&r["tags"]["bot_id"]) == ME) {
        let top = was.iter().position(|i| *i == bot["id"])?;
        let at = bot["position"].as_i64();
        let high = list.iter().all(|p| p["id"] != bot["id"])
            && list.iter().any(|p| p["position"].as_i64() >= at);
        if high || was[top..] != now[top..] {
            return None;
        }
    }
    for r in &mut new {
        r["position"] = json!(now.iter().position(|i| *i == r["id"]));
    }
    Some(new)
}

/// How many channels a position list moves to another category; Discord takes one at most.
fn parent_changes(channels: &[Value], list: &Value) -> usize {
    list.as_array()
        .into_iter()
        .flatten()
        .filter(|p| p.get("parent_id").is_some())
        .filter(|p| {
            channels
                .iter()
                .any(|c| c["id"] == p["id"] && c["parent_id"] != p["parent_id"])
        })
        .count()
}

/// The routes of a server in `Mock::live`; `None` for a call about something else.
fn live_route(m: &mut Mock, method: &str, parts: &[&str], body: &str) -> Option<(u16, String)> {
    let n = |s: &str| s.parse::<u64>().ok();
    let b: Value = serde_json::from_str(body).unwrap_or_default();
    let ok = |v: &Value| (200, v.to_string());
    let gid = match parts {
        ["guilds", g, ..] => n(g).filter(|g| m.live.contains_key(g))?,
        ["channels", c, ..] => {
            *m.live
                .iter()
                .find(|(_, l)| l.channels.iter().any(|x| x["id"] == *c))?
                .0
        }
        _ => return None,
    };
    let fresh = if matches!(
        (method, parts),
        (
            "POST",
            [
                "guilds",
                _,
                "roles" | "channels" | "emojis" | "stickers" | "soundboard-sounds"
            ]
        )
    ) {
        m.next_channel += 1;
        m.next_channel - 1
    } else {
        0
    };
    let change = method != "GET" && parts.last() != Some(&"messages");
    if let Some((after, n, status)) = m.fail_writes.filter(|_| change) {
        m.fail_writes = match (after, n) {
            (0, 0) => None,
            (0, _) => Some((0, n - 1, status)),
            _ => Some((after - 1, n, status)),
        };
        if after == 0 && n > 0 {
            return Some(refusal(status, 50013));
        }
    }
    // What Brim may give; everything when the test puts no Brim in the server.
    let worn = m.members.get(&(gid, ME)).cloned();
    let fail_role_edit = m.fail_role_edit;
    let l = m.live.get_mut(&gid)?;
    let at = |all: &[Value], id: &str| all.iter().position(|x| x["id"] == id);
    let num = |v: &Value| v.as_str().and_then(n).unwrap_or(0);
    let mine = match &worn {
        Some(w) => l
            .roles
            .iter()
            .filter(|r| num(&r["id"]) == gid || w.contains(&num(&r["id"])))
            .fold(0, |a, r| a | num(&r["permissions"])),
        None => 1 << 3,
    };
    // Discord lets nobody give, or set in an overwrite, a permission that they do not have; taking
    // one away is free. An overwrite can be changed only in a channel that they see.
    let may_set = |new: u64| mine & (1 << 3) != 0 || new & !mine == 0;
    let sees = |c: &Value| {
        let of = |r: u64| {
            let mut all = c["permission_overwrites"].as_array().into_iter().flatten();
            let o = all.find(|o| num(&o["id"]) == r);
            o.map_or((0, 0), |o| (num(&o["allow"]), num(&o["deny"])))
        };
        let all = of(gid);
        let own = worn.iter().flatten().map(|r| of(*r));
        let own = own.fold((0, 0), |a, b| (a.0 | b.0, a.1 | b.1));
        mine & (1 << 3) != 0 || ((mine & !all.1 | all.0) & !own.1 | own.0) & (1 << 10) != 0
    };
    let gone = |code: u64| (404, json!({"code": code, "message": "x"}).to_string());
    let whole = |l: &Live| {
        let mut g = l.guild.clone();
        g["roles"] = json!(l.roles);
        g["emojis"] = json!(l.emojis);
        g["stickers"] = json!(l.stickers);
        g
    };
    Some(match (method, parts) {
        ("GET", ["guilds", _]) => ok(&whole(l)),
        ("PATCH", ["guilds", _]) => {
            merge(&mut l.guild, &b);
            ok(&whole(l))
        }
        ("POST", ["guilds", _, "emojis"]) => {
            let e = json!({"id": fresh.to_string(), "name": b["name"], "roles": [],
                "animated": b["image"].as_str().is_some_and(|i| i.starts_with("data:image/gif")),
                "available": true, "managed": false, "require_colons": true});
            l.emojis.push(e.clone());
            ok(&e)
        }
        ("PATCH", ["guilds", _, "emojis", e]) => {
            let i = at(&l.emojis, e)?;
            merge(&mut l.emojis[i], &b);
            ok(&l.emojis[i])
        }
        // A form upload: the mock reads only the name part.
        ("POST", ["guilds", g, "stickers"]) => {
            let name = body
                .split("name=\"name\"")
                .nth(1)
                .and_then(|r| r.trim_start_matches(['\r', '\n']).split("\r\n").next())
                .unwrap_or_default();
            let st = json!({"id": fresh.to_string(), "name": name, "description": "", "tags": "x",
                "type": 2, "format_type": 1, "available": true, "guild_id": g,
                "file": body.contains("filename=\"sticker.png\"")});
            l.stickers.push(st.clone());
            ok(&st)
        }
        ("GET", ["guilds", _, "soundboard-sounds"]) => ok(&json!({"items": l.sounds})),
        ("POST", ["guilds", _, "soundboard-sounds"]) => {
            let mut so = b.clone();
            so["sound_id"] = json!(fresh.to_string());
            l.sounds.push(so.clone());
            ok(&so)
        }
        ("GET", ["guilds", _, "webhooks"]) => ok(&json!([])),
        ("GET", ["guilds", _, "roles"]) => ok(&json!(l.roles)),
        ("POST", ["guilds", _, "roles"]) => {
            let mut r = new_role(fresh);
            merge(&mut r, &b);
            if let Some(c) = b["color"].as_u64() {
                r["colors"]["primary_color"] = json!(c);
            }
            // Discord's defaults (tests/e2e/strict/guild.py says where each comes from): the
            // permissions of @everyone, and position 1, tied with what stands there.
            if b["permissions"].is_null() {
                r["permissions"] =
                    l.roles[at(&l.roles, gid.to_string().as_str())?]["permissions"].clone();
            }
            r["position"] = json!(1);
            l.roles.push(r.clone());
            ok(&r)
        }
        ("PATCH", ["guilds", _, "roles"]) => {
            let list = b.as_array().cloned().unwrap_or_default();
            let unknown = |p: &Value| !l.roles.iter().any(|r| r["id"] == p["id"]);
            if list.iter().any(unknown) {
                return Some(gone(10011));
            }
            let Some(new) = sorted(&l.roles, &list) else {
                return Some(refusal(403, 50013));
            };
            l.roles = new;
            ok(&json!(l.roles))
        }
        ("PATCH", ["guilds", _, "roles", r]) => match at(&l.roles, r) {
            Some(i) => {
                let new = match b.get("permissions") {
                    Some(p) => num(p) & !num(&l.roles[i]["permissions"]),
                    None => 0,
                };
                if fail_role_edit || !may_set(new) {
                    return Some(refusal(403, 50013));
                }
                merge(&mut l.roles[i], &b);
                if let Some(c) = b["color"].as_u64() {
                    l.roles[i]["colors"]["primary_color"] = json!(c);
                }
                ok(&l.roles[i])
            }
            None => gone(10011),
        },
        ("DELETE", ["guilds", _, "roles", r]) => match at(&l.roles, r) {
            Some(i) => {
                l.roles.remove(i);
                (204, String::new())
            }
            None => gone(10011),
        },
        ("GET", ["guilds", _, "channels"]) => ok(&json!(l.channels)),
        ("POST", ["guilds", g, "channels"]) => {
            let mut c = new_channel(fresh, &json!(g), l.channels.len());
            merge(&mut c, &b);
            // With no overwrites named, a channel starts with those of its category.
            if b["permission_overwrites"].is_null() {
                let parent = b["parent_id"].as_str().and_then(|p| at(&l.channels, p));
                c["permission_overwrites"] = parent.map_or(json!([]), |i| {
                    l.channels[i]["permission_overwrites"].clone()
                });
            }
            l.channels.push(c.clone());
            ok(&c)
        }
        ("PATCH", ["guilds", _, "channels"]) => {
            if parent_changes(&l.channels, &b) > 1 {
                return Some(refusal(400, 40009));
            }
            for p in b.as_array().into_iter().flatten() {
                if let Some(i) = p["id"].as_str().and_then(|id| at(&l.channels, id)) {
                    merge(&mut l.channels[i], p);
                }
            }
            (204, String::new())
        }
        ("GET", ["channels", c]) => ok(&l.channels[at(&l.channels, c)?]),
        ("PATCH", ["channels", c]) => {
            let i = at(&l.channels, c)?;
            merge(&mut l.channels[i], &b);
            ok(&l.channels[i])
        }
        ("DELETE", ["channels", c]) => ok(&l.channels.remove(at(&l.channels, c)?)),
        ("PUT", ["guilds", _, "incident-actions"]) => {
            l.guild["incidents_data"] = b.clone();
            ok(&b)
        }
        ("PUT", ["channels", c, "permissions", t]) => {
            let i = at(&l.channels, c)?;
            let synced = synced(&l.channels, c);
            if !sees(&l.channels[i]) {
                return Some(refusal(403, 50001));
            }
            let ows = l.channels[i]["permission_overwrites"].as_array_mut()?;
            let old = ows.iter().find(|o| o["id"] == *t).cloned();
            let old = old.unwrap_or_default();
            let new = |k: &str| num(&b[k]) & !num(&old[k]);
            if !may_set(new("allow") | new("deny")) {
                return Some(refusal(403, 50013));
            }
            ows.retain(|o| o["id"] != *t);
            let mut o = b.clone();
            o["id"] = json!(t);
            ows.push(o);
            follow(&mut l.channels, i, &synced);
            (204, String::new())
        }
        ("DELETE", ["channels", c, "permissions", t]) => {
            let i = at(&l.channels, c)?;
            let synced = synced(&l.channels, c);
            if !sees(&l.channels[i]) {
                return Some(refusal(403, 50001));
            }
            let ows = l.channels[i]["permission_overwrites"].as_array_mut()?;
            ows.retain(|o| o["id"] != *t);
            follow(&mut l.channels, i, &synced);
            (204, String::new())
        }
        _ => return None,
    })
}

/// The places of the channels in category `c` that have its overwrites: Discord calls them synced,
/// and a change of the category's overwrites changes theirs.
fn synced(all: &[Value], c: &str) -> Vec<usize> {
    let ows = |c: &Value| {
        let o = c["permission_overwrites"].as_array().into_iter().flatten();
        let mut o: Vec<String> = o
            .map(|o| format!("{} {} {}", o["id"], o["allow"], o["deny"]))
            .collect();
        o.sort();
        o
    };
    let Some(own) = all.iter().find(|x| x["id"] == c).map(ows) else {
        return vec![];
    };
    (0..all.len())
        .filter(|&i| all[i]["parent_id"] == c && ows(&all[i]) == own)
        .collect()
}

fn follow(all: &mut [Value], category: usize, synced: &[usize]) {
    let new = all[category]["permission_overwrites"].clone();
    for &i in synced {
        all[i]["permission_overwrites"] = new.clone();
    }
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (vec![], 0);
    while i < b.len() {
        match (
            b[i],
            s.get(i + 1..i + 3)
                .and_then(|h| u8::from_str_radix(h, 16).ok()),
        ) {
            (b'%', Some(v)) => {
                out.push(v);
                i += 3;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into()
}

fn guild(id: &str, owner: u64, members: u64) -> Value {
    json!({
        "id": id, "name": format!("Server {id}"), "owner_id": owner.to_string(), "afk_timeout": 300,
        "approximate_member_count": members,
        "default_message_notifications": 0, "emojis": [], "explicit_content_filter": 0, "features": [],
        "large": false, "mfa_level": 0, "nsfw_level": 0, "preferred_locale": "en-US",
        "premium_progress_bar_enabled": false, "roles": [], "stickers": [], "stage_instances": [],
        "system_channel_flags": 0, "verification_level": 0,
    })
}

fn role((id, managed, perms, position): (u64, bool, u64, i64), bot: Option<&u64>) -> Value {
    let tags = bot.map(|b| json!({"bot_id": b.to_string()}));
    json!({"tags": tags, "id": id.to_string(), "name": format!("r{id}"), "color": 0, "colors": {"primary_color": 0}, "hoist": false, "managed": managed,
           "mentionable": false, "permissions": perms.to_string(), "position": position, "flags": 0})
}

/// Role member counts of a guild. Apart from `route`: its debug frame is large and runs on a
/// worker thread with a 2 MB stack.
#[inline(never)]
fn member_counts(m: &Mock, g: u64) -> (u16, String) {
    let mut counts: HashMap<String, u64> = HashMap::new();
    for ((gg, _), roles) in &m.members {
        for r in roles.iter().filter(|_| *gg == g) {
            *counts.entry(r.to_string()).or_default() += 1;
        }
    }
    (200, json!(counts).to_string())
}

fn route(m: &mut Mock, method: &str, target: &str, reason: String, body: &str) -> (u16, String) {
    m.log.push(format!("{method} {target} {body}"));
    m.at.push(std::time::Instant::now());
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let q = |k: &str| {
        query
            .split('&')
            .find_map(|p| p.strip_prefix(&format!("{k}=")))
            .and_then(|v| v.parse::<u64>().ok())
    };
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let fails = |f: &String| format!("{method} {path}").starts_with(f.as_str());
    if m.fail_at.as_ref().is_some_and(fails) {
        return (502, String::new());
    }
    if m.lose_at.as_ref().is_some_and(fails) {
        m.lose_at = None;
        // `route` notes it again.
        m.log.pop();
        m.at.pop();
        let (_, made) = route(m, method, target, reason, body);
        // The audit log has a channel that was made this way.
        if let ("POST", ["guilds", g, "channels"]) = (method, parts.as_slice()) {
            let made: Value = serde_json::from_str(&made).unwrap();
            let entry = json!({"id": made["id"], "action_type": 10, "user_id": ME.to_string(),
                "target_id": made["id"], "changes": []});
            let g = g.parse().unwrap();
            m.audit_by_guild.entry(g).or_default().push(entry);
        }
        return (502, String::new());
    }
    if let Some((f, left)) = &mut m.fail_after {
        if format!("{method} {path}").starts_with(f.as_str()) {
            match *left {
                0 => return (502, String::new()),
                _ => *left -= 1,
            }
        }
    }
    if let Some(answer) = live_route(m, method, &parts, body) {
        return answer;
    }
    let user = |id: &str| json!({"id": id, "username": "u", "discriminator": "0", "avatar": null});
    let err = |s: u16, code: u64| (s, json!({"code": code, "message": "x"}).to_string());
    let n = |s: &str| s.parse::<u64>().unwrap();
    let bot = m.bots.clone();
    let timeouts = m.timeouts.clone();
    let since = m.joined.clone();
    let member = |g: &str, u: &str, roles: &[u64]| {
        let roles: Vec<String> = roles.iter().map(|r| r.to_string()).collect();
        let mut usr = user(u);
        usr["bot"] = json!(bot.iter().any(|b| b.to_string() == u));
        let until = timeouts.get(&(n(g), n(u)));
        let joined = since.get(&(n(g), n(u))).copied().unwrap_or(1_577_836_800);
        let joined = twilight_model::util::Timestamp::from_secs(joined).unwrap();
        json!({"user": usr, "roles": roles, "joined_at": joined.iso_8601().to_string(),
               "deaf": false, "mute": false, "flags": 0, "communication_disabled_until": until})
    };
    match (method, parts.as_slice()) {
        ("GET", ["guilds", _, "bans", _]) if m.fail_get => err(500, 0),
        ("GET", ["guilds", g, "bans", u]) => match m.bans.get(&(n(g), n(u))) {
            Some(r) => (200, json!({"reason": r, "user": user(u)}).to_string()),
            None => err(404, 10026),
        },
        ("GET", ["guilds", g, "bans"]) => {
            let mut all: Vec<_> = m.bans.iter().filter(|b| b.0 .0 == n(g)).collect();
            all.sort_by_key(|b| b.0 .1);
            let page: Vec<Value> = all
                .into_iter()
                .filter(|b| b.0 .1 > q("after").unwrap_or(0))
                .take(q("limit").unwrap_or(1000) as usize)
                .map(|b| json!({"reason": b.1, "user": user(&b.0 .1.to_string())}))
                .collect();
            (200, json!(page).to_string())
        }
        ("PUT", ["guilds", _, "bans", _]) if m.fail_put => err(403, 50013),
        ("PUT", ["guilds", _, "bans", _]) if m.fail_put_5xx => err(502, 0),
        // Discord answers 400 when it banned none of them; who is banned already counts as failed.
        ("POST", ["guilds", _, "bulk-ban"]) if m.fail_bulk != 0 => err(m.fail_bulk, 0),
        ("POST", ["guilds", g, "bulk-ban"]) => {
            let ids: Value = serde_json::from_str(body).unwrap();
            let ids = ids["user_ids"].as_array().unwrap().clone();
            let (old, new): (Vec<Value>, Vec<Value>) = (ids.into_iter())
                .partition(|u| m.bans.contains_key(&(n(g), n(u.as_str().unwrap()))));
            for u in &new {
                m.bans.insert((n(g), n(u.as_str().unwrap())), reason.clone());
            }
            match new.is_empty() {
                true => err(400, 500000),
                false => (200, json!({"banned_users": new, "failed_users": old}).to_string()),
            }
        }
        // Discord keeps the first ban's reason when a banned user is banned again (live 11-13).
        ("PUT", ["guilds", g, "bans", u]) => {
            m.bans.entry((n(g), n(u))).or_insert(reason);
            (204, String::new())
        }
        ("DELETE", ["guilds", g, "bans", u]) => match m.bans.remove(&(n(g), n(u))) {
            Some(_) => (204, String::new()),
            None => err(404, 10026),
        },
        ("GET", ["guilds", g, "members", "search"]) => {
            let limit = q("limit").unwrap_or(1) as usize;
            let hit = |(id, name): &(u64, &str)| {
                let mut j = member(g, &id.to_string(), &[]);
                j["user"]["username"] = json!(name);
                j
            };
            let page: Vec<Value> = m.search.iter().take(limit).map(hit).collect();
            (200, json!(page).to_string())
        }
        ("GET", ["guilds", _, "members", _]) if m.fail_member => err(500, 0),
        ("GET", ["guilds", g, "members", u]) => match m.members.get(&(n(g), n(u))) {
            Some(r) if n(u) == ME && m.new_bot.contains(&n(g)) => {
                let mut j = member(g, u, r);
                j["joined_at"] = json!("2099-01-01T00:00:00.000000+00:00");
                (200, j.to_string())
            }
            Some(r) if m.just_joined.contains(&n(u)) => {
                let mut j = member(g, u, r);
                j["joined_at"] = json!(twilight_model::util::Timestamp::from_secs(
                    crate::app::now_secs()
                )
                .unwrap()
                .iso_8601()
                .to_string());
                (200, j.to_string())
            }
            Some(r) => (200, member(g, u, r).to_string()),
            None => err(404, 10007),
        },
        ("GET", ["guilds", _, "members"])
            if {
                m.member_pages += 1;
                m.member_pages == m.fail_member_page
            } =>
        {
            err(500, 0)
        }
        ("GET", ["guilds", g, "members"]) => {
            let mut all: Vec<_> = m.members.iter().filter(|x| x.0 .0 == n(g)).collect();
            all.sort_by_key(|x| x.0 .1);
            let page: Vec<Value> = all
                .into_iter()
                .filter(|x| x.0 .1 > q("after").unwrap_or(0))
                .take(q("limit").unwrap_or(1) as usize)
                .map(|x| member(g, &x.0 .1.to_string(), x.1))
                .collect();
            (200, json!(page).to_string())
        }
        // Before the timeout arm: a failed member edit fails a timeout too, as on Discord.
        ("PATCH", ["guilds", _, "members", _]) if m.fail_member_edit => err(500, 0),
        ("PATCH", ["guilds", g, "members", u])
            if m.members.contains_key(&(n(g), n(u)))
                && body.contains("communication_disabled_until") =>
        {
            let b: Value = serde_json::from_str(body).unwrap_or_default();
            match b["communication_disabled_until"].as_str() {
                Some(t) => m.timeouts.insert((n(g), n(u)), t.into()),
                None => m.timeouts.remove(&(n(g), n(u))),
            };
            let roles = m.members[&(n(g), n(u))].clone();
            let mut j = member(g, u, &roles);
            j["communication_disabled_until"] = b["communication_disabled_until"].clone();
            (200, j.to_string())
        }
        ("DELETE", ["channels", _]) if m.fail_delete_channel => err(500, 0),
        ("GET", ["guilds", _, "roles", "member-counts"]) if m.fail_counts => err(500, 0),
        ("GET", ["guilds", g, "roles", "member-counts"]) => member_counts(m, n(g)),
        ("GET", ["guilds", _, "audit-logs"]) if m.fail_audit > 0 => {
            m.fail_audit -= 1;
            err(500, 0)
        }
        ("GET", ["guilds", g, "audit-logs"]) => {
            let entries = m
                .audit_by_guild
                .get(&n(g))
                .cloned()
                .unwrap_or_else(|| m.audit.clone());
            let log = json!({"audit_log_entries": entries, "users": [], "webhooks": [],
                "integrations": [], "threads": [], "application_commands": [],
                "auto_moderation_rules": [], "guild_scheduled_events": []});
            (200, log.to_string())
        }
        ("DELETE", ["guilds", g, "members", u]) => match m.members.remove(&(n(g), n(u))) {
            Some(_) => (204, String::new()),
            None => err(404, 10007),
        },
        ("GET", ["channels", c]) if m.gone_channels.contains(&n(c)) => err(404, 10003),
        ("GET", ["channels", c]) if m.text_channels.contains_key(&n(c)) => {
            let (g, open) = m.text_channels[&n(c)];
            let (allow, deny) = if open { ("1024", "0") } else { ("0", "1024") };
            let ch = json!({"id": c, "type": 0, "guild_id": g.to_string(), "name": "log", "position": 0,
                "permission_overwrites": [{"id": g.to_string(), "type": 0, "allow": allow, "deny": deny}]});
            (200, ch.to_string())
        }
        ("GET", ["guilds", g]) if m.guild_err.contains_key(&n(g)) => {
            let (s, code) = m.guild_err[&n(g)];
            err(s, code)
        }
        ("GET", ["guilds", g]) => match m.owners.get(&n(g)) {
            Some(o) => {
                let size = m.sizes.get(&n(g)).copied().unwrap_or(500);
                let mut j = guild(g, *o, size);
                if let Some(c) = m.system_channels.get(&n(g)) {
                    j["system_channel_id"] = json!(c.to_string());
                }
                (200, j.to_string())
            }
            None => err(404, 10004),
        },
        ("GET", ["users", _]) if m.fail_user => err(502, 0),
        ("GET", ["users", u]) => {
            let mut j = user(u);
            j["bot"] = json!(m.bots.iter().any(|b| b.to_string() == *u));
            (200, j.to_string())
        }
        ("GET", ["guilds", _, "auto-moderation", ..]) if m.fail_rules => err(500, 0),
        ("GET", ["guilds", _, "auto-moderation", ..]) if m.rules_wait.is_some() => {
            (429, json!({"retry_after": m.rules_wait}).to_string())
        }
        ("GET", ["guilds", g, "auto-moderation", "rules"]) => (
            200,
            json!(m.rules.get(&n(g)).cloned().unwrap_or_default()).to_string(),
        ),
        ("GET", ["guilds", g, "auto-moderation", "rules", r]) => {
            match m
                .rules
                .get(&n(g))
                .into_iter()
                .flatten()
                .find(|x| x["id"] == *r)
            {
                Some(x) => (200, x.to_string()),
                None => err(404, 10066),
            }
        }
        ("POST", ["guilds", g, "auto-moderation", "rules"]) => {
            let mut rule: Value = serde_json::from_str(body).unwrap();
            rule["id"] = json!("78");
            m.rules.entry(n(g)).or_default().push(rule.clone());
            (200, rule.to_string())
        }
        ("PATCH", ["guilds", g, "auto-moderation", "rules", r]) => {
            let mut rule: Value = serde_json::from_str(body).unwrap();
            rule["id"] = json!(r);
            let rules = m.rules.entry(n(g)).or_default();
            rules.retain(|x| x["id"] != *r);
            rules.push(rule.clone());
            (200, rule.to_string())
        }
        ("GET", ["guilds", g, "roles"]) => {
            let all = m.roles.get(&n(g)).cloned().unwrap_or_default();
            let all: Vec<Value> = all
                .iter()
                .map(|r| {
                    let mut v = role(*r, m.bot_roles.get(&r.0));
                    if let Some(t) = m.role_tags.get(&r.0) {
                        v["tags"] = t.clone();
                    }
                    v
                })
                .collect();
            (200, json!(all).to_string())
        }
        ("GET", ["guilds", g, "invites"]) => {
            let all: Vec<Value> = m
                .invites
                .get(&n(g))
                .into_iter()
                .flatten()
                .map(|(code, uses, by)| {
                    json!({"code": code, "uses": uses, "type": 0,
                    "channel": null, "inviter": user(&by.to_string())})
                })
                .collect();
            (200, json!(all).to_string())
        }
        ("GET", ["guilds", g, "onboarding"]) => match m.onboarding.get(&n(g)) {
            Some(o) => (200, o.to_string()),
            None => err(404, 10004),
        },
        ("GET", ["guilds", g, "channels"]) => match m.channels.get(&n(g)) {
            Some(c) => (200, c.to_string()),
            None => (200, "[]".into()),
        },
        // Only channels a test gave overwrites; others answer 404 as before.
        ("GET", ["channels", c]) if m.overwrites.contains_key(&n(c)) => {
            let ows = m.overwrites[&n(c)].clone();
            let mut j = json!({"id": c, "type": 0, "permission_overwrites": ows});
            if let Some(g) = m.channel_guild.get(&n(c)) {
                j["guild_id"] = json!(g.to_string());
            }
            if let Some(p) = m.parents.get(&n(c)) {
                j["parent_id"] = json!(p.to_string());
            }
            (200, j.to_string())
        }
        ("PATCH", ["guilds", _, "roles", _]) if m.fail_role_edit => err(403, 50013),
        ("PATCH", ["guilds", g, "roles", r]) => {
            let perms = serde_json::from_str::<Value>(body).unwrap_or_default()["permissions"]
                .as_str()
                .and_then(|p| p.parse().ok());
            let bot = m.bot_roles.get(&n(r)).copied();
            let all = m.roles.entry(n(g)).or_default();
            match all.iter_mut().find(|x| x.0 == n(r)) {
                Some(x) => {
                    x.2 = perms.unwrap_or(x.2);
                    (200, role(*x, bot.as_ref()).to_string())
                }
                None => err(404, 10011),
            }
        }
        ("PATCH", ["guilds", g, "members", u]) => {
            let ids: Option<Vec<u64>> = serde_json::from_str::<Value>(body).unwrap_or_default()
                ["roles"]
                .as_array()
                .map(|a| a.iter().filter_map(|r| r.as_str()?.parse().ok()).collect());
            let known = m.roles.get(&n(g)).cloned().unwrap_or_default();
            let Some(have) = m.members.get_mut(&(n(g), n(u))) else {
                return err(404, 10007);
            };
            if let Some(ids) = ids {
                if !known.is_empty() && ids.iter().any(|r| !known.iter().any(|k| k.0 == *r)) {
                    return err(400, 10011);
                }
                *have = ids;
            }
            let have = have.clone();
            if serde_json::from_str::<Value>(body).is_ok_and(|b| {
                b["communication_disabled_until"].is_null()
                    && b.get("communication_disabled_until").is_some()
            }) {
                m.timeouts.remove(&(n(g), n(u)));
            }
            (200, member(g, u, &have).to_string())
        }
        ("PUT", ["guilds", _, "members", _, "roles", _]) if m.fail_role_add => err(403, 50013),
        ("PUT", ["guilds", _, "members", _, "roles", r]) if m.gone_role == Some(n(r)) => {
            err(404, 10011)
        }
        ("PUT", ["guilds", _, "members", _, "roles", r]) if m.refuse_role == Some(n(r)) => {
            err(403, 50013)
        }
        ("PUT", ["guilds", _, "members", u, "roles", _]) if m.refuse_member == Some(n(u)) => {
            err(400, 30001)
        }
        ("PUT", ["guilds", g, "members", u, "roles", r]) => {
            match m.members.get_mut(&(n(g), n(u))) {
                Some(have) => {
                    if !have.contains(&n(r)) {
                        have.push(n(r));
                    }
                    (204, String::new())
                }
                None => err(404, 10007),
            }
        }
        ("DELETE", ["guilds", g, "members", u, "roles", r]) => {
            let managed = m
                .roles
                .get(&n(g))
                .is_some_and(|all| all.iter().any(|x| x.0 == n(r) && x.1));
            match m.members.get_mut(&(n(g), n(u))) {
                _ if managed || m.refuse_member == Some(n(u)) => err(403, 50013),
                Some(have) => {
                    have.retain(|x| *x != n(r));
                    (204, String::new())
                }
                None => err(404, 10007),
            }
        }
        ("PATCH", ["guilds", g, "channels"]) => {
            let all = m.channels.get(&n(g)).and_then(|c| c.as_array());
            let list = serde_json::from_str(body).unwrap_or_default();
            match parent_changes(all.map_or(&[], |a| a), &list) {
                0 | 1 => (204, String::new()),
                _ => refusal(400, 40009),
            }
        }
        ("PUT" | "DELETE", ["channels", _, "permissions", _]) => (204, String::new()),
        ("DELETE", ["channels", c]) => (200, json!({"id": c, "type": 0}).to_string()),
        ("POST", ["guilds", g, "channels"]) => {
            let b: Value = serde_json::from_str(body).unwrap_or_default();
            let id = if m.next_channel > 0 {
                m.next_channel += 1;
                m.next_channel - 1
            } else {
                610
            };
            let kind = b["type"].as_u64().unwrap_or(0);
            let ch = json!({"id": id.to_string(), "type": kind, "guild_id": g, "name": b["name"].as_str().unwrap_or("ticket")});
            (200, ch.to_string())
        }
        ("PUT", ["applications", _, "commands"]) => (200, "[]".into()),
        ("POST", ["channels", c, "messages"]) if m.fail_channels.contains(&n(c)) => err(403, 50001),
        ("PATCH", ["channels", c, "messages", _]) if m.fail_channels.contains(&n(c)) => {
            err(403, 50001)
        }
        ("POST", ["channels", _, "messages"]) if m.fail_message => err(403, 50013),
        ("POST", ["channels", "77", "messages"]) if m.dms_closed => err(403, 50007),
        ("POST", ["channels", _, "messages"]) if m.fail_message_5xx => err(502, 0),
        // Codes c1, c2, ... in the order invites are made.
        ("POST", ["channels", c, "invites"]) => {
            let n = m
                .log
                .iter()
                .filter(|l| l.starts_with("POST /channels/") && l.contains("/invites "))
                .count();
            let inv = json!({"code": format!("c{n}"), "type": 0, "channel": {"id": c, "name": "x", "type": 0}});
            (200, inv.to_string())
        }
        ("DELETE", ["invites", _]) => (204, String::new()),
        ("POST", ["users", "@me", "channels"]) => (200, json!({"id": "77", "type": 1}).to_string()),
        ("POST", ["channels", c, "messages"]) => {
            let msg = json!({"id": "1", "channel_id": c, "author": user("1"), "content": "",
                "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null, "tts": false,
                "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
                "embeds": [], "components": [], "pinned": false, "type": 0});
            let mut msg = msg;
            if let Some(e) = &m.posted_embeds {
                msg["embeds"] = e.clone();
            }
            (200, msg.to_string())
        }
        // A new thread is 880; adding and removing its members, a close and a reaction go through.
        ("POST", ["channels", c, "threads"]) => {
            let th = json!({"id": "880", "type": 12, "parent_id": c, "name": "thread"});
            (200, th.to_string())
        }
        ("PUT" | "DELETE", ["channels", _, "thread-members", _])
        | ("PUT", ["channels", _, "messages", _, "reactions", _, "@me"]) => (204, String::new()),
        ("GET", ["channels", _, "messages", _, "reactions", _]) => {
            let page: Vec<Value> = m
                .reacted
                .iter()
                .filter(|u| **u > q("after").unwrap_or(0))
                .take(q("limit").unwrap_or(25) as usize)
                .map(|u| user(&u.to_string()))
                .collect();
            (200, json!(page).to_string())
        }
        ("PATCH", ["channels", t]) => (200, json!({"id": t, "type": 12}).to_string()),
        // An interaction's first answer, a follow-up and an edit of the answer: taken as sent.
        ("POST", ["interactions", _, _, "callback"]) => (204, String::new()),
        // Two webhooks of the server: 71 made by 424242, 72 by user 1.
        ("GET", ["guilds", _, "webhooks"]) => {
            let hook = |id: &str, by: &str| json!({"id": id, "type": 1, "channel_id": "1000", "name": "h", "avatar": null,
                "user": {"id": by, "username": "maker", "discriminator": "0", "avatar": null}});
            (200, json!([hook("71", "424242"), hook("72", "1")]).to_string())
        }
        ("DELETE", ["webhooks", _]) => (204, String::new()),
        // A feed's new webhook, with the token Discord gives only to its maker.
        ("POST", ["channels", c, "webhooks"]) => (
            200,
            json!({"id": "91", "type": 1, "channel_id": c, "name": "h", "avatar": null, "token": "new-tok"})
                .to_string(),
        ),
        // A webhook Brim made: Discord gives its maker the token again.
        ("GET", ["webhooks", "83"]) => (
            200,
            json!({"id": "83", "type": 1, "channel_id": "1000", "name": "h", "avatar": null, "token": "re-tok"})
                .to_string(),
        ),
        ("GET", ["webhooks", id]) => (
            200,
            json!({"id": id, "type": 1, "channel_id": "1000", "guild_id": "1", "name": "h", "avatar": null,
                   "user": {"id": "424242", "username": "maker", "discriminator": "0", "avatar": null, "bot": false}})
            .to_string(),
        ),
        ("POST", ["webhooks", _, _]) | ("PATCH", ["webhooks", _, _, "messages", "@original"]) => {
            (200, "{}".into())
        }
        // A member's message is still there, and a copy Brim posted goes.
        ("GET", ["channels", c, "messages", ..]) if m.gone_channels.contains(&n(c)) => {
            err(404, 10003)
        }
        ("GET", ["channels", _, "messages", id]) if m.gone_messages.contains(&n(id)) => {
            err(404, 10008)
        }
        ("GET", ["channels", c, "messages", id]) => match m.messages.get(*id) {
            Some(v) => (200, v.to_string()),
            None => (200, json!({"id": id, "channel_id": c}).to_string()),
        },
        ("GET", ["channels", _, "messages"]) => (200, json!(m.recent).to_string()),
        ("PUT", ["channels", _, "pins", _]) => (204, String::new()),
        ("PATCH", ["channels", _, "messages", id]) if m.gone_messages.contains(&n(id)) => {
            err(404, 10008)
        }
        ("PATCH", ["channels", c, "messages", id]) => {
            (200, json!({"id": id, "channel_id": c}).to_string())
        }
        ("DELETE", ["channels", _, "messages", id]) if m.gone_messages.contains(&n(id)) => {
            err(404, 10008)
        }
        ("DELETE", ["channels", _, "messages", _]) => (204, String::new()),
        ("POST", ["channels", _, "messages", "bulk-delete"]) if m.no_bulk => err(400, 50034),
        ("POST", ["channels", _, "messages", "bulk-delete"]) => (204, String::new()),
        _ => err(404, 10004),
    }
}

async fn answer(mut s: TcpStream, mock: Arc<StdMutex<Mock>>) {
    let (mut buf, mut tmp) = (vec![], [0u8; 4096]);
    let end = loop {
        let n = s.read(&mut tmp).await.unwrap_or(0);
        if n == 0 {
            return;
        }
        buf.extend_from_slice(&tmp[..n]);
        if let Some(p) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            break p + 4;
        }
    };
    let head = String::from_utf8_lossy(&buf[..end]).to_string();
    let header = |name: &str| {
        head.lines()
            .find_map(|l| {
                l.split_once(':')
                    .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            })
            .map(|(_, v)| v.trim().to_string())
    };
    let len: usize = header("content-length")
        .and_then(|l| l.parse().ok())
        .unwrap_or(0);
    while buf.len() < end + len {
        let n = s.read(&mut tmp).await.unwrap_or(0);
        if n == 0 {
            break;
        }
        buf.extend_from_slice(&tmp[..n]);
    }
    let body = String::from_utf8_lossy(&buf[end..]).to_string();
    let mut first = head.split_whitespace();
    let (method, target) = (first.next().unwrap_or(""), first.next().unwrap_or(""));
    let target = target.split_once("/api/v10").map_or(target, |p| p.1);
    let reason = decode(&header("x-audit-log-reason").unwrap_or_default());
    let hangs = || {
        let mut m = mock.lock().unwrap();
        let on = method == "GET" && m.hang.as_ref().is_some_and(|h| target.contains(h.as_str()));
        match on {
            true => m.hung.insert(target.to_string()),
            false => m.hung.remove(target),
        };
        on
    };
    while hangs() {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let delay = {
        let mut m = mock.lock().unwrap();
        m.inflight += 1;
        m.max_inflight = m.max_inflight.max(m.inflight);
        m.delay_ms
    };
    if delay > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
    }
    let extra: u64 = mock
        .lock()
        .unwrap()
        .slow
        .iter()
        .filter(|(p, _)| target.contains(p.as_str()))
        .map(|(_, ms)| *ms)
        .sum();
    if extra > 0 {
        tokio::time::sleep(std::time::Duration::from_millis(extra)).await;
    }
    mock.lock().unwrap().inflight -= 1;
    let held = mock.lock().unwrap().held.clone();
    if let Some((_, secs)) = held.filter(|(c, _)| format!("{method} {target}").starts_with(c)) {
        mock.lock().unwrap().too_many += 1;
        let head = "X-RateLimit-Bucket: held\r\nX-RateLimit-Limit: 5\r\nX-RateLimit-Remaining: 4\r\nX-RateLimit-Reset-After: 1\r\nX-RateLimit-Scope: user\r\nConnection: close";
        let resp =
            format!("HTTP/1.1 429 X\r\nRetry-After: {secs}\r\nContent-Length: 0\r\n{head}\r\n\r\n");
        let _ = s.write_all(resp.as_bytes()).await;
        return;
    }
    let post = (method == "POST")
        .then(|| {
            target
                .strip_prefix("/channels/")?
                .strip_suffix("/messages")?
                .parse::<u64>()
                .ok()
        })
        .flatten();
    let channel_limit = post.and_then(|c| {
        let mut m = mock.lock().unwrap();
        let now = std::time::Instant::now();
        let w = m.post_limit.as_mut()?.entry(c).or_insert((now, 0));
        if now.duration_since(w.0) >= std::time::Duration::from_secs(5) {
            *w = (now, 0);
        }
        w.1 += 1;
        let reset = 5.0 - now.duration_since(w.0).as_secs_f64();
        Some((w.1, reset))
    });
    if let Some((_, reset)) = channel_limit.filter(|(n, _)| *n > 5) {
        mock.lock().unwrap().too_many += 1;
        let out = format!(
            r#"{{"message":"You are being rate limited.","retry_after":{reset:.3},"global":false}}"#
        );
        let resp = format!(
            "HTTP/1.1 429 X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nX-RateLimit-Bucket: post\r\nX-RateLimit-Limit: 5\r\nX-RateLimit-Remaining: 0\r\nX-RateLimit-Reset-After: {reset:.3}\r\nRetry-After: {}\r\nX-RateLimit-Scope: user\r\nConnection: close\r\n\r\n{out}",
            out.len(),
            reset.ceil() as u64
        );
        let _ = s.write_all(resp.as_bytes()).await;
        return;
    }
    let (status, out) = route(&mut mock.lock().unwrap(), method, target, reason, &body);
    // Load tests: one large bucket, so only the bot-wide limit of 50 a second binds.
    let posts = channel_limit.map(|(n, reset)| {
        format!("X-RateLimit-Bucket: post\r\nX-RateLimit-Limit: 5\r\nX-RateLimit-Remaining: {}\r\nX-RateLimit-Reset-After: {reset:.3}\r\n", 5 - n)
    });
    let limits = match (delay, &posts) {
        (0, _) => "",
        (_, Some(p)) => p.as_str(),
        _ => "X-RateLimit-Bucket: load\r\nX-RateLimit-Limit: 10000\r\nX-RateLimit-Remaining: 9999\r\nX-RateLimit-Reset-After: 1\r\n",
    };
    let resp = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n{limits}Connection: close\r\n\r\n{out}",
        out.len()
    );
    let _ = s.write_all(resp.as_bytes()).await;
    let _ = s.shutdown().await;
}

/// [`brim_core::db::connect`], one at a time: a new database runs every migration, and those change
/// the database roles, which all databases of the server share.
pub(crate) async fn connect_alone(url: &str) -> sqlx::PgPool {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    brim_core::db::connect(url).await.unwrap()
}

pub(crate) struct T {
    pub(crate) app: Arc<App>,
    pub(crate) mock: Arc<StdMutex<Mock>>,
    pub(crate) base: u64,
    pub(crate) addr: String,
}

fn app_at(
    addr: &str,
    pool: sqlx::PgPool,
    limiter: Option<twilight_http_ratelimiting::RateLimiter>,
) -> App {
    let http = || {
        twilight_http::Client::builder()
            .proxy(addr.to_string(), true)
            .token("Bot test".into())
            .ratelimiter(limiter.clone())
            .build()
    };
    let mut app = App::new(
        http(),
        http(),
        pool,
        brim_automod::discord_api::Api::new("").with_base(&format!("http://{addr}/api/v10")),
        Id::new(ME),
    );
    app.bot_owner = Some(Id::new(BOT_OWNER));
    app
}

impl T {
    /// `n` (below 1000) picks this test's guild ids, so it must be unique across every test file using `T`.
    pub(crate) async fn new(n: u64) -> Option<T> {
        Self::with_limiter(n, false).await
    }

    /// [`T::new`], with twilight's real rate limiter (Discord's 50 requests a second for the
    /// whole bot) when `limited`.
    pub(crate) async fn with_limiter(n: u64, limited: bool) -> Option<T> {
        assert!(
            n < 1000,
            "test number {n} would leave this process's guild ids"
        );
        // Ten guild ids per test number; n < 1000 stays inside this process's 10_000 ids, so
        // test binaries running side by side never share a guild.
        let base = 3_300_000_000_000 + std::process::id() as u64 * 10_000 + n * 10;
        Self::at(base, limited, &brim_core::db::test_url().ok()?).await
    }

    /// [`T::new`] with guild ids that no other test has on their shard: what happens to a whole
    /// shard touches no other test. `n` is unique among the calls of this.
    pub(crate) async fn on_own_shard(n: u64) -> Option<T> {
        let url = brim_core::db::test_url().ok()?;
        Self::at((1_500_000 + n) << 22, false, &url).await
    }

    /// [`T::new`] in a database of its own, for work that goes over every server: it touches no
    /// other test, and no other test touches it. `name` is unique; [`T::drop_database`] ends it.
    pub(crate) async fn in_own_database(name: &str) -> Option<T> {
        let url = brim_core::db::test_url().ok()?;
        let name = format!("brim_{name}_{}_test", std::process::id());
        let admin = brim_core::db::connect(&url).await.unwrap();
        for q in ["DROP DATABASE IF EXISTS", "CREATE DATABASE"] {
            let q = sqlx::AssertSqlSafe(format!("{q} {name}"));
            sqlx::raw_sql(q)
                .execute(&admin)
                .await
                .expect("the DB tests need a login that may create a database");
        }
        admin.close().await;
        let (base, _) = url.split('?').next().unwrap().rsplit_once('/').unwrap();
        Self::at(3_300_000_000_000, false, &format!("{base}/{name}")).await
    }

    /// Ends the database of [`T::in_own_database`].
    pub(crate) async fn drop_database(self) {
        let name: String = sqlx::query_scalar("SELECT current_database()")
            .fetch_one(&self.app.pool)
            .await
            .unwrap();
        self.app.pool.close().await;
        let admin = brim_core::db::connect(&brim_core::db::test_url().unwrap())
            .await
            .unwrap();
        let q = sqlx::AssertSqlSafe(format!("DROP DATABASE {name} WITH (FORCE)"));
        sqlx::raw_sql(q).execute(&admin).await.unwrap();
    }

    async fn at(base: u64, limited: bool, url: &str) -> Option<T> {
        let pool = connect_alone(url).await;
        let mock = Arc::new(StdMutex::new(Mock::default()));
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap().to_string();
        let m = mock.clone();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                tokio::spawn(answer(s, m.clone()));
            }
        });
        // As the bot: one real limiter (Discord's 50 requests a second) for both clients.
        let limiter = limited.then(twilight_http_ratelimiting::RateLimiter::default);
        let t = T {
            app: Arc::new(app_at(&addr, pool, limiter)),
            mock,
            base,
            addr,
        };
        // A channel the mock makes gets an id of this test's own, so two tests that open a ticket at
        // the same time never save the same channel id.
        t.mock.lock().unwrap().next_channel = t.base + 610;
        t.cleanup().await;
        Some(t)
    }

    /// A second Brim against the same mock and database, with connections of its own: closing its
    /// pool is a database that goes away.
    pub(crate) async fn second_app(&self) -> App {
        let url = brim_core::db::test_url().unwrap();
        app_at(&self.addr, sqlx::PgPool::connect(&url).await.unwrap(), None)
    }

    /// Opens every database connection the pool may have. A new one hashes the password in hundreds of
    /// small steps, and between two steps each waiting task of a flood goes first: on a busy machine a
    /// connection that opens inside the flood takes longer than the pool waits.
    pub(crate) async fn open_connections(&self) {
        let pool = &self.app.pool;
        let all = (0..pool.options().get_max_connections()).map(|_| pool.acquire());
        futures_util::future::try_join_all(all).await.unwrap();
    }

    pub(crate) fn g(&self, i: u64) -> Id<GuildMarker> {
        Id::new(self.base + i)
    }

    pub(crate) fn owner(&self) -> u64 {
        self.base + 9
    }

    /// Server `i` with the whole config `cfg`, owned by `owner` in the DB, Discord and the cache.
    pub(crate) async fn server_config(&self, i: u64, owner: u64, cfg: Value) {
        sqlx::query("INSERT INTO guild_config (guild_id, version, config) VALUES ($1, 1, $2)")
            .bind(self.g(i).get() as i64)
            .bind(cfg)
            .execute(&self.app.pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO guild_owners (guild_id, owner_id) VALUES ($1, $2)")
            .bind(self.g(i).get() as i64)
            .bind(owner as i64)
            .execute(&self.app.pool)
            .await
            .unwrap();
        self.app.seed_guild(self.g(i), Id::new(owner));
        self.mock
            .lock()
            .unwrap()
            .owners
            .insert(self.g(i).get(), owner);
    }

    /// Caches server `i` with these channels as (id, category; 0 for none).
    pub(crate) fn cache_channels(&self, i: u64, channels: &[(u64, u64)]) {
        let info = crate::hierarchy::GuildInfo {
            owner: Id::new(self.owner()),
            roles: Default::default(),
            role_perms: Default::default(),
            managed: Default::default(),
            bots: Default::default(),
            unpermittable: Default::default(),
            parents: channels
                .iter()
                .filter(|c| c.1 != 0)
                .map(|c| (Id::new(c.0), Id::new(c.1)))
                .collect(),
            channels: channels.iter().map(|c| Id::new(c.0)).collect(),
            nsfw: Default::default(),
            voice: Default::default(),
            bot_top: 10,
            bot_perms: 1 << 3,
            fetched: std::time::Instant::now(),
        };
        let mut all = self.app.guilds.lock().unwrap();
        all.insert(self.g(i), std::sync::Arc::new(info));
    }

    pub(crate) fn ban(&self, i: u64, user: u64, reason: &str) {
        let mut m = self.mock.lock().unwrap();
        m.bans.insert((self.g(i).get(), user), reason.into());
    }

    pub(crate) fn banned(&self, i: u64, user: u64) -> Option<String> {
        self.mock
            .lock()
            .unwrap()
            .bans
            .get(&(self.g(i).get(), user))
            .cloned()
    }

    pub(crate) fn set(&self, f: impl FnOnce(&mut Mock)) {
        f(&mut self.mock.lock().unwrap())
    }

    pub(crate) fn calls(&self, what: &str) -> usize {
        let m = self.mock.lock().unwrap();
        m.log.iter().filter(|l| l.contains(what)).count()
    }

    /// The verification time limit of this member as a worker claims it when it runs out: the
    /// member had their whole time.
    pub(crate) async fn limit_of(&self, i: u64, user: u64) -> brim_core::jobs::Job {
        let g = self.g(i).get() as i64;
        let pool = &self.app.pool;
        let payload = json!({"user": user, "from": crate::app::now_secs() - 100_000});
        brim_core::jobs::cancel_user(pool, g, &["verify_deadline"], user, None)
            .await
            .unwrap();
        let id = sqlx::query_scalar(
            "INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at, locked_until, attempts)
             VALUES ($1, 'verify_deadline', $2, now(), now() + interval '1 minute', 1) RETURNING id",
        )
        .bind(g)
        .bind(&payload)
        .fetch_one(pool)
        .await
        .unwrap();
        brim_core::jobs::Job {
            id,
            guild_id: g,
            kind: "verify_deadline".into(),
            payload,
            attempts: 1,
        }
    }

    /// The time limit of this member runs out, and a worker runs it.
    pub(crate) async fn run_out(&self, i: u64, user: u64) {
        let job = self.limit_of(i, user).await;
        crate::scheduler::run_claimed(&self.app, vec![job]).await;
    }

    /// (server index, payload, seconds until it runs) of the queued `kind` jobs, which are removed.
    pub(crate) async fn take(&self, kind: &str) -> Vec<(u64, Value, i64)> {
        let jobs: Vec<(i64, Value, i64)> = sqlx::query_as(
            "DELETE FROM scheduled_jobs WHERE kind = $1 AND guild_id BETWEEN $2 AND $2 + 9
             RETURNING guild_id, payload, extract(epoch FROM run_at - now())::bigint",
        )
        .bind(kind)
        .bind(self.base as i64)
        .fetch_all(&self.app.pool)
        .await
        .unwrap();
        jobs.into_iter()
            .map(|(g, p, s)| (g as u64 - self.base, p, s))
            .collect()
    }

    pub(crate) async fn exec(&self, sql: &'static str) {
        sqlx::query(sql)
            .bind(self.base as i64)
            .execute(&self.app.pool)
            .await
            .unwrap();
    }

    pub(crate) async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .bind(self.base as i64)
            .fetch_one(&self.app.pool)
            .await
            .unwrap()
    }

    pub(crate) async fn cleanup(&self) {
        for sql in [
            "DELETE FROM guild_config WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM guild_owners WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM scheduled_jobs WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM cases WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM action_log WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM quarantines WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM joingate_actions WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM extra_owners WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM trusted_admins WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM permits WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM nuke_incidents WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM dash_session WHERE user_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM raider_actions WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM raider_allow WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM automod_rule_untrusted WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM automod_rule_approved WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM guild_left WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM owner_handovers WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM rescue_owners WHERE server_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM unpermittable_roles WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM invite_joins WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM invite_members WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM invite_links WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM permit_members_migrated WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM verify_timeouts WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM level_roles WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM profile_snapshot WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM forms WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM form_panels WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM reaction_posts WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM rr_made_roles WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM rr_dropped_roles WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM rr_given WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM role_give_runs WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM rr_held_roles WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM temp_voice_channels WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM discord_edit WHERE guild_id BETWEEN $1 AND $1 + 9",
            // After the permits: deleting them notes their members in permit_strip.
            "DELETE FROM permit_strip WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM permit_audit_seen WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM member_reads WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM embeds WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM message_sends WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM message_webhooks WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM message_dms WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM sticky_runs WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM message_runs WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM message_tag_runs WHERE guild_id BETWEEN $1 AND $1 + 9",
            "DELETE FROM dashboard_audit WHERE guild_id BETWEEN $1 AND $1 + 9",
        ] {
            self.exec(sql).await;
        }
    }
}

#[cfg(test)]
mod number_tests {
    use std::collections::BTreeMap;

    /// Numbers that more than one test already uses, with how many tests use each. The number picks a
    /// test's guild and channel ids, so two tests with one number can make rows with the same id when
    /// they run together. A new test takes a number that is not used (the failure names the free
    /// ones); this list only shrinks.
    const SHARED: &[(u64, usize)] = &[
        (203, 2),
        (620, 2),
        (632, 2),
        (736, 2),
        (903, 2),
        (904, 2),
        (905, 2),
        (906, 2),
        (960, 2),
        (962, 2),
        (963, 2),
        (964, 2),
        (965, 2),
        (966, 2),
        (967, 2),
        (968, 4),
        (969, 4),
        (970, 3),
        (972, 2),
        (976, 2),
        (977, 2),
        (979, 2),
        (987, 2),
        (988, 3),
        (989, 2),
        (990, 2),
        (991, 2),
        (992, 4),
        (993, 4),
        (994, 4),
        (995, 3),
        (996, 3),
        (997, 2),
    ];

    fn walk(dir: &std::path::Path, out: &mut BTreeMap<u64, usize>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let src = std::fs::read_to_string(&p).unwrap();
                for mark in ["T::new(", "with_limiter("] {
                    for part in src.split(mark).skip(1) {
                        let digits: String =
                            part.chars().take_while(char::is_ascii_digit).collect();
                        // A call with a name in place of a number is not counted.
                        if let Ok(n) = digits.parse::<u64>() {
                            if part[digits.len()..].starts_with([')', ',']) {
                                *out.entry(n).or_default() += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn no_new_test_shares_a_test_number() {
        let mut used = BTreeMap::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut used,
        );
        // This file names the marks in its own code; those are not calls.
        used.remove(&0);
        let clashes: Vec<String> = used
            .iter()
            .filter(|(n, c)| **c > SHARED.iter().find(|s| s.0 == **n).map_or(1, |s| s.1))
            .map(|(n, c)| format!("{n} ({c} tests)"))
            .collect();
        let free: Vec<u64> = (900..1000)
            .filter(|n| !used.contains_key(n))
            .take(8)
            .collect();
        assert!(
            clashes.is_empty(),
            "test numbers used by more tests than before: {clashes:?}. Free numbers: {free:?}"
        );
    }

    /// A channel the mock makes gets an id from the test's own base. A fixed id is the same in every
    /// test, and `tickets.channel_id` is unique over all servers, so two tests that ran together saved
    /// the same id and one failed by chance (pitfalls/tests/shared-ids-or-rows.md, "Tickets tests failed with a duplicate channel id").
    #[test]
    fn a_made_channel_id_comes_from_the_test_base() {
        fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let src = std::fs::read_to_string(&p).unwrap();
                    for (i, line) in src.lines().enumerate() {
                        if let Some((_, rest)) = line.split_once(concat!("next_", "channel = ")) {
                            if !rest.contains("base") {
                                out.push(format!("{}:{}", p.display(), i + 1));
                            }
                        }
                    }
                }
            }
        }
        let mut fixed = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut fixed,
        );
        assert!(
            fixed.is_empty(),
            "a fixed id for the channels the mock makes: {fixed:?}. Use t.base + n"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn call(m: &mut Mock, method: &str, path: &str, body: Value) -> (u16, Value) {
        let (status, text) = route(m, method, path, String::new(), &body.to_string());
        (status, serde_json::from_str(&text).unwrap_or_default())
    }

    /// The rules of Discord that setup and restore met, as in tests/e2e/strict.
    #[test]
    fn the_mock_refuses_what_discord_refuses() {
        let mut m = Mock::default();
        let mut l = Live::new(1, BOT_OWNER, 1 << 17);
        l.role(
            5,
            json!({"name": "Brim", "managed": true, "tags": {"bot_id": "1"}}),
        )
        .channel(8, json!({"type": 4, "permission_overwrites": [{"id": "1", "type": 0, "allow": "0", "deny": "1024"}]}))
        .channel(9, json!({}))
        .channel(10, json!({}));
        m.live.insert(1, l);
        // Newer than Brim's role.
        let base = 100;
        m.next_channel = base;

        let (_, r) = call(&mut m, "POST", "/guilds/1/roles", json!({"name": "a"}));
        assert_eq!(
            (&r["permissions"], &r["position"]),
            (&json!("131072"), &json!(1))
        );
        // Never sorted: Brim stands at raw position 1 too, so a list needs its role.
        let list = json!([{"id": r["id"], "position": 1}]);
        let (status, e) = call(&mut m, "PATCH", "/guilds/1/roles", list.clone());
        assert_eq!((status, &e["code"]), (403, &json!(50013)));
        let all = json!([{"id": r["id"], "position": 1}, {"id": "5", "position": 7}]);
        let (status, now) = call(&mut m, "PATCH", "/guilds/1/roles", all);
        assert_eq!(
            (status, &now[1]["position"]),
            (200, &json!(2)),
            "numbered 1 to n"
        );
        assert_eq!(call(&mut m, "PATCH", "/guilds/1/roles", list).0, 200);
        let own = json!([{"id": "5", "position": 0}]);
        assert_eq!(call(&mut m, "PATCH", "/guilds/1/roles", own).0, 403);

        let both = json!([{"id": "9", "parent_id": "8"}, {"id": "10", "parent_id": "8"}]);
        let (status, e) = call(&mut m, "PATCH", "/guilds/1/channels", both.clone());
        assert_eq!((status, &e["code"]), (400, &json!(40009)));
        let one = json!([{"id": "9", "parent_id": "8"}, {"id": "10", "position": 0}]);
        assert_eq!(call(&mut m, "PATCH", "/guilds/1/channels", one).0, 204);

        let new = json!({"name": "in", "parent_id": "8"});
        let (_, c) = call(&mut m, "POST", "/guilds/1/channels", new);
        assert_eq!(c["permission_overwrites"][0]["deny"], "1024");

        // The same for a server a test gave only a channel list.
        m.channels.insert(2, json!([{"id": "9"}, {"id": "10"}]));
        assert_eq!(call(&mut m, "PATCH", "/guilds/2/channels", both).0, 400);
    }
}
