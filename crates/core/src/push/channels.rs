//! Channel Setup drafts: the draft types, the rules a draft must meet and the plan of Discord steps
//! that turn the live server into the draft. Shared by the dashboard (edits, the checks at Push) and
//! the bot (the push run), so both use one copy of the rules.
use super::live::Live;
use brim_antinuke::{
    security::{self, private_overwrites, stripped_overwrite, synced, GuildSafety, Setup},
    ChannelImg, OverwriteImg, RoleImg, CATEGORY,
};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;
use sqlx::PgPool;
use std::collections::{BTreeMap, HashMap, HashSet};

/// The page title of a config section, for the texts that name a section ("used by Logging").
pub type Titles = fn(&str) -> Option<String>;

pub const VIEW: u64 = 1 << 10;
const SEND: u64 = 1 << 11;
/// Create public and private threads, send in threads: what a read-only channel denies members.
const THREADS: u64 = (1 << 35) | (1 << 36) | (1 << 38);
/// The Discord permissions the Advanced grid sets (plan 3.2, question 4: no dangerous ones): View,
/// Send, Read History, Connect, Speak, Attach Files, Embed Links, Add Reactions, External Emoji.
pub const HARMLESS: u64 =
    VIEW | SEND | (1 << 16) | (1 << 20) | (1 << 21) | (1 << 15) | (1 << 14) | (1 << 6) | (1 << 18);
/// What members may do in a channel, the Advanced switches: Attach Files, Embed Links, Add
/// Reactions, Use External Emojis, Create Public and Private Threads, Speak. On by default (no deny).
pub const LIMITS: u64 =
    (1 << 15) | (1 << 14) | (1 << 6) | (1 << 18) | (1 << 35) | (1 << 36) | (1 << 21);
const MAX_ITEMS: usize = 500;
/// Roles or strip targets one item may name; Discord allows 100 overwrites per channel.
const MAX_LIST: usize = 100;
/// Text, voice, category, announcement.
const KINDS: [u8; 4] = [0, 2, CATEGORY, 5];
/// The `made` key of the server icon's new hash after a push.
pub const ICON: &str = "server-icon";

/// The unpushed changes, keyed by a live channel id or `new-<n>` for a channel made in the draft.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Draft {
    #[serde(default)]
    pub items: BTreeMap<String, Item>,
    /// Lowest `new-<n>` number not yet used: a push raises it past every key it created, so a stale
    /// PUT cannot bring a created key back and create it twice. Kept by the server, the UI's is ignored.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub next: u64,
    /// Role edits (Roles tab), keyed by a live role id or `new-<n>` from the same numbers.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<String, super::roles::RoleItem>,
    /// The movable roles top first, when the Roles tab changed the order.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role_order: Option<Vec<String>>,
    /// Server settings edits (Server tab).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server: Option<super::roles::ServerItem>,
}

impl Draft {
    /// No change in any tab.
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
            && self.roles.is_empty()
            && self.role_order.is_none()
            && self.server.as_ref().is_none_or(|s| s.is_empty())
    }
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// The number of a `new-<n>` key.
pub fn new_num(key: &str) -> Option<u64> {
    key.strip_prefix("new-")?.parse().ok()
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields, default)]
pub struct Item {
    /// Only for a new channel: 0 text, 2 voice, 4 category, 5 announcement.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `null` = no category; a live id or `new-<n>`. Left out = unchanged.
    #[serde(deserialize_with = "some", skip_serializing_if = "Option::is_none")]
    pub parent: Option<Option<String>>,
    /// Order inside the parent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<i64>,
    /// Left out = unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access: Option<Access>,
    /// Drop the channel's own overwrites and take its category's.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub reset: bool,
    /// Keep the channel's own overwrites after a move, also when it followed its old category
    /// ("Permissions after the move: Keep its own"); it becomes an exception.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub keep: bool,
    /// Overwrite targets whose dangerous allows are removed (the Fix of an issue).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub strip: Vec<String>,
    /// The Advanced grid: role id -> [allow, deny] of the `HARMLESS` permissions, set last.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub grid: BTreeMap<String, [u64; 2]>,
    /// The `LIMITS` members may not use here: denied to @everyone, allowed to staff and the bots.
    /// Left out = unchanged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<u64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub delete: bool,
    /// Start from no overwrites, as a channel made in the draft does (its category's with
    /// `reset`): the Save of Edit in Discord never takes an overwrite made by hand.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub clean: bool,
    /// The deleted channel this one stands in for (Discard of Edit in Discord): once it is made,
    /// the settings that named the old one move here (`run::made_again`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub was: Option<u64>,
}

/// Keeps an explicit `null` apart from a missing field.
pub fn some<'de, D: Deserializer<'de>, T: Deserialize<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

/// Who can see a channel.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(deny_unknown_fields)]
pub struct Access {
    #[serde(default)]
    pub roles: Vec<String>,
    /// Staff (the Admins and Moderators permit roles) see a limited channel too.
    #[serde(default = "yes")]
    pub staff: bool,
    /// Only `roles` and staff see it. Left out: limited when `roles` is set, so an empty list is
    /// Everyone; `true` with no roles is staff only.
    #[serde(default)]
    pub limited: Option<bool>,
    /// Open to members, who read but do not write or start threads; staff write (Information).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// A limited channel for one staff tier instead of all staff: "admins" (the admin-chat rule:
    /// Admins permit, Trusted Admin and Owner roles) or "owner" (the Owner role, owner-chat).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only: Option<String>,
}

fn yes() -> bool {
    true
}

impl Access {
    pub fn is_limited(&self) -> bool {
        self.limited.unwrap_or(!self.roles.is_empty())
    }
}

/// What the draft rules need besides the channels.
pub struct Ctx {
    pub guild: u64,
    /// The bot's member id, let into limited channels.
    pub bot: u64,
    pub staff: Vec<u64>,
    /// The Owner and Trusted Admin level roles: staff too, for the badges only.
    pub levels: Vec<u64>,
    /// The common Staff role while it is on and exists. It opens every "Staff" channel next to
    /// the staff permit roles (never in place of them), and no Admins or Owner channel.
    pub staff_role: Option<u64>,
    /// "Admins only": the Admins permit roles and the level roles.
    pub admins: Vec<u64>,
    /// "Owner only": the Owner level role.
    pub owners: Vec<u64>,
    /// A lock, panic mode or a nuke revert is on: its Send denies are not read or changed as
    /// "Read-only", or picking Public would unlock a locked channel.
    pub locked: bool,
    pub roles: Vec<RoleImg>,
    pub setup: Setup,
    pub bot_pos: i64,
}

impl Ctx {
    /// Roles a user picks: not @everyone, staff (the level roles too), the bot's, quarantine, a main or a managed role.
    pub fn pickable(&self, role: u64) -> bool {
        role != self.guild
            && !self.staff.contains(&role)
            && !self.levels.contains(&role)
            && self.staff_role != Some(role)
            && !self.setup.bot_roles.contains(&role)
            && self.setup.quarantine_role != Some(role)
            && !self.setup.main_roles.contains(&role)
            && !self.roles.iter().any(|r| r.id == role && r.bot)
    }

    /// Roles the Advanced grid may set: any role of the server except the quarantine role, the
    /// bot's and managed roles, whose overwrites Brim or their bot keep.
    pub fn grid_role(&self, role: u64) -> bool {
        self.roles.iter().any(|r| r.id == role && !r.managed)
            && self.setup.quarantine_role != Some(role)
            && !self.setup.bot_roles.contains(&role)
    }
}

/// A channel as it will be after Push, with what changed.
#[derive(Serialize, Clone, Debug)]
pub struct Node {
    pub id: String,
    pub name: String,
    pub kind: u8,
    pub parent: Option<String>,
    pub position: i64,
    pub new: bool,
    pub deleted: bool,
    pub renamed: bool,
    pub moved: bool,
    /// Its overwrites differ from its category's.
    pub exception: bool,
    pub access: Access,
    /// The badge on the row: "Unverified", "Staff" or "Members read only"; none for a channel
    /// members use (owner decision 2026-11-18).
    pub tag: Option<&'static str>,
    /// The custom roles a limited channel is limited to, shown instead of `tag`.
    pub tag_roles: Vec<String>,
    /// The Brim feature whose channel this is (logs, verification ...): its permissions stay
    /// its own when it moves.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fixed: Option<&'static str>,
    /// "Ticket", "Form", "Temporary" or "Lockdown" for an open ticket's channel, a form's channel, a temporary voice channel or the lock's `#server-locked`: shown,
    /// but its name, place and existence are not layout.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temp: Option<&'static str>,
    /// Role overwrites as the Advanced grid shows them: [role id, allow, deny], `HARMLESS` bits only.
    pub grid: Vec<(String, u64, u64)>,
    /// The `LIMITS` @everyone is denied: the Advanced switches that are off.
    pub limits: u64,
    pub issues: Vec<Issue>,
    /// The desired channel; a new one has a stand-in id.
    #[serde(skip)]
    pub img: ChannelImg,
    #[serde(skip)]
    pub changed: bool,
    /// A live channel that takes its category's overwrites because it is synced in live.
    #[serde(skip)]
    pub follows: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Issue {
    /// The node id.
    pub channel: String,
    pub id: String,
    pub title: String,
    pub detail: String,
    pub fix: Option<DraftFix>,
    /// On a member overwrite: it stops Push, but the tree's red pulse counts only role overwrites.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub member: bool,
}

/// The draft edit Fix makes on the issue's channel.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct DraftFix {
    /// Add this target to the item's `strip`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strip: Option<String>,
    /// Set the item's `access` to this.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access: Option<Access>,
}

/// Inserts the overwrite when missing, edits it, and drops one the edit leaves empty.
fn edit(
    ows: &mut Vec<OverwriteImg>,
    target: u64,
    is_role: bool,
    f: impl FnOnce(&mut OverwriteImg),
) {
    let at = ows
        .iter()
        .position(|o| o.target == target && o.is_role == is_role);
    let i = at.unwrap_or_else(|| {
        ows.push(OverwriteImg {
            target,
            is_role,
            allow: 0,
            deny: 0,
        });
        ows.len() - 1
    });
    let before = ows[i].clone();
    f(&mut ows[i]);
    if ows[i].allow == 0 && ows[i].deny == 0 && (at.is_none() || ows[i] != before) {
        ows.remove(i);
    }
}

/// `ows` with `a` applied. Only View Channel bits change, and only on @everyone, the main roles,
/// the bot, staff and picked roles: overwrites other features own stay as they are.
fn apply(c: &ChannelImg, ows: Vec<OverwriteImg>, a: &Access, ctx: &Ctx) -> Vec<OverwriteImg> {
    let mut ows = ows;
    let main = &ctx.setup.main_roles;
    if !a.is_limited() {
        // The verification channel stays open to @everyone with the main roles kept out, or
        // nobody could verify (review, 11-18).
        if ctx.setup.verification_channel == Some(c.id) {
            edit(&mut ows, ctx.guild, true, |o| {
                o.allow &= !VIEW;
                o.deny &= !VIEW;
            });
            return ows;
        }
        // With a main role, open means the standard set: the main roles see it and @everyone
        // (not verified yet) does not, so opening a channel never skips verification.
        let hidden = !main.is_empty();
        for &r in main {
            edit(&mut ows, r, true, |o| {
                o.deny &= !VIEW;
                if hidden {
                    o.allow |= VIEW;
                }
            });
        }
        // Hidden from @everyone, so the bot roles keep their view: Brim without Administrator
        // and other bots lose no channel. Booster and integration roles do not: they see a
        // channel only when Channel Setup gives them access.
        let bots = ctx
            .setup
            .bot_roles
            .iter()
            .copied()
            .chain(ctx.roles.iter().filter(|r| r.bot).map(|r| r.id));
        for r in bots.filter(|_| hidden) {
            edit(&mut ows, r, true, |o| {
                o.allow |= VIEW;
                o.deny &= !VIEW;
            });
        }
        edit(&mut ows, ctx.guild, true, |o| {
            o.allow &= !VIEW;
            o.deny = if hidden {
                o.deny | VIEW
            } else {
                o.deny & !VIEW
            };
        });
        // Read-only: members (the main roles, or @everyone without one) read but do not write.
        // Public clears @everyone's write deny too, or a channel made before the main role stays
        // read-only. During a lock its Send denies are the lock's, so nothing here touches them.
        let mut members = main.clone();
        if !a.read_only || main.is_empty() {
            members.push(ctx.guild);
        }
        for r in members.into_iter().filter(|_| !ctx.locked) {
            edit(&mut ows, r, true, |o| {
                if a.read_only {
                    o.allow &= !(SEND | THREADS);
                    o.deny |= SEND | THREADS;
                } else {
                    o.deny &= !(SEND | THREADS);
                }
            });
        }
        if a.read_only && !ctx.locked {
            for &r in ctx.staff.iter().chain(&ctx.levels).chain(&ctx.staff_role) {
                edit(&mut ows, r, true, |o| {
                    o.allow |= VIEW | SEND;
                    o.deny &= !(VIEW | SEND);
                });
            }
        }
        return ows;
    }
    let img = ChannelImg {
        overwrites: ows.clone(),
        ..c.clone()
    };
    for o in private_overwrites(&img, ctx.guild, ctx.bot, main) {
        edit(&mut ows, o.target, o.is_role, |x| *x = o.clone());
    }
    // Also on a channel that was hidden already: the bot member's View marks it as limited on
    // purpose, so the standard set never opens it once its roles are deleted (owner decision 11-18).
    edit(&mut ows, ctx.bot, false, |o| {
        o.allow |= VIEW;
        o.deny &= !VIEW;
    });
    let picked: Vec<u64> = a.roles.iter().filter_map(|r| r.parse().ok()).collect();
    let dropped: Vec<u64> = ows
        .iter()
        .filter(|o| o.is_role && o.allow & VIEW != 0 && ctx.pickable(o.target))
        .map(|o| o.target)
        .filter(|t| !picked.contains(t))
        .collect();
    for r in dropped {
        edit(&mut ows, r, true, |o| o.allow &= !VIEW);
    }
    let let_in = |o: &mut OverwriteImg| {
        o.allow |= VIEW;
        o.deny &= !VIEW;
    };
    for &r in &picked {
        edit(&mut ows, r, true, let_in);
    }
    let tier: Option<&[u64]> = match a.only.as_deref() {
        Some("admins") => Some(&ctx.admins),
        Some("owner") => Some(&ctx.owners),
        _ => None,
    };
    for &r in &ctx.staff {
        if a.staff && tier.is_none_or(|t| t.contains(&r)) {
            edit(&mut ows, r, true, let_in);
        } else if !picked.contains(&r) {
            edit(&mut ows, r, true, |o| o.allow &= !VIEW);
        }
    }
    // The level roles are staff: a "Staff" channel keeps them, whatever the roles picked.
    if a.staff && tier.is_none() {
        for &r in &ctx.levels {
            edit(&mut ows, r, true, let_in);
        }
    }
    if let Some(r) = ctx.staff_role {
        if a.staff && tier.is_none() {
            edit(&mut ows, r, true, let_in);
        } else {
            edit(&mut ows, r, true, |o| o.allow &= !VIEW);
        }
    }
    if let Some(t) = tier {
        for &r in t {
            edit(&mut ows, r, true, let_in);
        }
        // A Trusted Admin role is not let into an Owner-only channel.
        for &r in ctx
            .levels
            .iter()
            .filter(|r| !t.contains(r) && !picked.contains(r))
        {
            edit(&mut ows, r, true, |o| o.allow &= !VIEW);
        }
    }
    ows
}

/// Sets the Advanced switches: @everyone is denied `limits` and keeps the other `LIMITS`; staff and
/// the bot roles are allowed what is limited, so they keep it. A read-only channel keeps its thread
/// denies (members do not write there).
fn limit(ows: &mut Vec<OverwriteImg>, limits: u64, ctx: &Ctx) {
    // A lock's denies (SILENCE) and a read-only channel's thread denies are not the switches'.
    let keep = if ctx.locked {
        LIMITS
    } else if access_of(ows, ctx).read_only {
        THREADS
    } else {
        0
    };
    edit(ows, ctx.guild, true, |o| {
        o.allow &= !limits;
        o.deny = (o.deny & !(LIMITS & !keep)) | limits;
    });
    if limits == 0 {
        return;
    }
    // A quarantined member keeps only the quarantine role and their managed roles (the bot's
    // `role_list`), and a role allow beats the quarantine role's deny: so a managed staff
    // role never gets one. Brim's own roles are held by the bot only.
    let managed = |r: &u64| ctx.roles.iter().any(|x| x.id == *r && x.managed);
    let keepers: Vec<u64> = ctx
        .staff
        .iter()
        .chain(&ctx.levels)
        .chain(&ctx.staff_role)
        .filter(|r| !managed(r))
        .chain(&ctx.setup.bot_roles)
        .copied()
        .collect();
    for r in keepers {
        // Discord takes at most 100 overwrites on a channel.
        if ows.len() >= MAX_LIST && !ows.iter().any(|o| o.is_role && o.target == r) {
            continue;
        }
        edit(ows, r, true, |o| {
            o.allow |= limits;
            o.deny &= !limits;
        });
    }
}

/// The row's badge and the custom roles it shows (owner decision 2026-11-18): the verification channel
/// "Unverified", a limited one its custom roles or else "Staff", a members' channel where the
/// main roles cannot send "Members read only" (Information), any other members' channel none. A lock
/// takes the sending everywhere, so while it is on no channel reads "Members read only".
fn tag_of(c: &ChannelImg, a: &Access, ctx: &Ctx) -> (Option<&'static str>, Vec<String>) {
    if ctx.setup.verification_channel == Some(c.id) {
        return (Some("Unverified"), vec![]);
    }
    if a.is_limited() {
        let custom: Vec<String> = a
            .roles
            .iter()
            .filter(|r| r.parse().is_ok_and(|r: u64| !ctx.levels.contains(&r)))
            .cloned()
            .collect();
        return match (custom.is_empty(), a.only.as_deref()) {
            (true, Some("admins")) => (Some("Admins"), vec![]),
            (true, Some("owner")) => (Some("Owner"), vec![]),
            (true, _) => (Some("Staff"), vec![]),
            (false, _) => (None, custom),
        };
    }
    (a.read_only.then_some("Members read only"), vec![])
}

/// Whether no main role (@everyone when there is none) can send with these overwrites.
fn members_cannot_send(ows: &[OverwriteImg], ctx: &Ctx) -> bool {
    let ow = |t: u64| ows.iter().find(|o| o.is_role && o.target == t);
    let denied = |t: u64| ow(t).is_some_and(|o| o.deny & SEND != 0);
    let members = match ctx.setup.main_roles.is_empty() {
        true => std::slice::from_ref(&ctx.guild),
        false => &ctx.setup.main_roles[..],
    };
    members
        .iter()
        .all(|&r| ow(r).is_none_or(|o| o.allow & SEND == 0) && (denied(r) || denied(ctx.guild)))
}

/// Who can see a channel with these overwrites.
pub fn access_of(ows: &[OverwriteImg], ctx: &Ctx) -> Access {
    let ow = |t: u64| ows.iter().find(|o| o.is_role && o.target == t);
    let sees = |t: u64| ow(t).is_some_and(|o| o.allow & VIEW != 0);
    // Hidden from @everyone with a main role let in is a members' channel (verification).
    let limited = ow(ctx.guild).is_some_and(|o| o.deny & VIEW != 0)
        && !ctx.setup.main_roles.iter().any(|&r| sees(r));
    // The Staff role alone counts too: a channel Channel Setup opened to staff stays a staff one.
    let staff = !limited || ctx.staff.iter().all(|&r| sees(r)) || ctx.staff_role.is_some_and(sees);
    // One tier sees it and no staff or level role outside that tier does.
    let tier_only = |t: &[u64]| {
        !t.is_empty()
            && t.iter().all(|&r| sees(r))
            && !ctx
                .staff
                .iter()
                .chain(&ctx.levels)
                .chain(&ctx.staff_role)
                .any(|r| !t.contains(r) && sees(*r))
    };
    let only = match limited && !staff {
        true if tier_only(&ctx.owners) => Some("owner".into()),
        true if tier_only(&ctx.admins) => Some("admins".into()),
        _ => None,
    };
    let read_only = !limited && !ctx.locked && members_cannot_send(ows, ctx);
    Access {
        roles: ows
            .iter()
            .filter(|o| limited && o.is_role && o.allow & VIEW != 0 && ctx.pickable(o.target))
            .filter(|o| !ctx.levels.contains(&o.target))
            .map(|o| o.target.to_string())
            .collect(),
        staff,
        limited: Some(limited),
        read_only,
        only,
    }
}

pub fn is_new(key: &str) -> bool {
    key.strip_prefix("new-")
        .is_some_and(|n| (1..=9).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_digit()))
}

/// Drops edits of channels deleted in Discord since, and moves into categories that are gone.
pub fn prune(draft: &mut Draft, live: &[ChannelImg]) {
    let ids: HashSet<String> = live.iter().map(|c| c.id.to_string()).collect();
    draft.items.retain(|k, _| is_new(k) || ids.contains(k));
    let keys: HashSet<String> = draft.items.keys().cloned().collect();
    for it in draft.items.values_mut() {
        if let Some(Some(p)) = &it.parent {
            if !ids.contains(p) && !keys.contains(p) {
                it.parent = None;
            }
        }
    }
}

/// Discord's rules for a text channel name: lowercase, no spaces.
fn channel_name(name: &str, kind: u8) -> String {
    let name = name.trim();
    if matches!(kind, 0 | 5) {
        name.split_whitespace()
            .collect::<Vec<_>>()
            .join("-")
            .to_lowercase()
    } else {
        name.into()
    }
}

/// Checks a draft from the UI against the live server and normalizes its names.
pub fn validate(draft: &mut Draft, live: &[ChannelImg], ctx: &Ctx) -> Result<(), String> {
    if draft.items.len() > MAX_ITEMS {
        return Err(format!("at most {MAX_ITEMS} changes"));
    }
    let by_id: HashMap<String, &ChannelImg> = live.iter().map(|c| (c.id.to_string(), c)).collect();
    let kinds: HashMap<String, u8> = draft
        .items
        .iter()
        .filter_map(|(k, it)| Some((k.clone(), it.kind?)))
        .chain(by_id.iter().map(|(k, c)| (k.clone(), c.kind)))
        .collect();
    for (key, it) in &mut draft.items {
        let live_c = by_id.get(key);
        let kind = match (live_c, it.kind) {
            (Some(_), Some(_)) => return Err(format!("{key}: only a new channel has a kind")),
            (Some(c), None) => c.kind,
            (None, Some(k)) if is_new(key) && KINDS.contains(&k) => k,
            (None, _) => return Err(format!("{key}: not a channel of this server")),
        };
        match &it.name {
            Some(n) => {
                let n = channel_name(n, kind);
                if !(1..=100).contains(&n.chars().count()) {
                    return Err(format!("{key}: a name needs 1-100 characters"));
                }
                it.name = Some(n);
            }
            None if live_c.is_none() => return Err(format!("{key}: a new channel needs a name")),
            None => {}
        }
        if let Some(Some(p)) = &it.parent {
            if kind == CATEGORY {
                return Err(format!("{key}: a category cannot be in a category"));
            }
            if kinds.get(p) != Some(&CATEGORY) {
                return Err(format!("{key}: {p} is not a category"));
            }
        }
        if it.was.is_some_and(|w| by_id.contains_key(&w.to_string())) {
            return Err(format!("{key}: the channel it stands in for is still here"));
        }
        if it.position.is_some_and(|p| !(0..=10_000).contains(&p)) {
            return Err(format!("{key}: position must be 0-10000"));
        }
        let digits =
            |s: &String| !s.is_empty() && s.len() <= 20 && s.bytes().all(|b| b.is_ascii_digit());
        if it.strip.len() > MAX_LIST || !it.strip.iter().all(digits) {
            return Err(format!("{key}: strip takes up to {MAX_LIST} ids"));
        }
        if it.grid.len() > MAX_LIST {
            return Err(format!("{key}: the grid takes up to {MAX_LIST} roles"));
        }
        if !it.grid.is_empty()
            && ctx
                .setup
                .verification_channel
                .is_some_and(|v| v.to_string() == *key)
        {
            return Err(format!(
                "{key}: the verification channel keeps the permissions verification needs"
            ));
        }
        for (t, [allow, deny]) in &it.grid {
            let role = t.parse::<u64>().ok().filter(|r| ctx.grid_role(*r));
            if role == Some(ctx.guild) && allow & VIEW != 0 && !ctx.setup.main_roles.is_empty() {
                return Err(format!("{key}: @everyone cannot be let in by the grid: members who have not verified would see it. Use Public"));
            }
            if role.is_none() || (allow | deny) & !HARMLESS != 0 || allow & deny != 0 {
                return Err(format!(
                    "{key}: the grid takes roles of this server and only View, Send, Read History, Connect, Speak, Attach Files, Embed Links, Add Reactions and External Emoji"
                ));
            }
        }
        if let Some(l) = it.limits {
            if l & !LIMITS != 0 {
                return Err(format!("{key}: limits takes only Attach Files, Embed Links, Add Reactions, Use External Emojis, Create Threads and Speak"));
            }
            if ctx
                .setup
                .verification_channel
                .is_some_and(|v| v.to_string() == *key)
            {
                return Err(format!(
                    "{key}: the verification channel keeps the permissions verification needs"
                ));
            }
        }
        if let Some(a) = &it.access {
            let tier_empty = match a.only.as_deref() {
                None => false,
                Some("admins") => ctx.admins.is_empty(),
                Some("owner") => ctx.owners.is_empty(),
                Some(_) => return Err(format!("{key}: only is \"admins\" or \"owner\"")),
            };
            if tier_empty {
                return Err(format!("{key}: no role is set for that level yet. Set the roles of the permits and levels first"));
            }
            if (a.only.is_some() && !a.is_limited()) || (a.read_only && a.is_limited()) {
                return Err(format!("{key}: read-only is for a channel members see, Admins and Owner only for a limited one"));
            }
            // Quarantine, bot, main, managed roles and @everyone are not given access by hand.
            let known = |r: &String| {
                r.parse::<u64>()
                    .is_ok_and(|r| ctx.pickable(r) && ctx.roles.iter().any(|x| x.id == r))
            };
            if a.roles.len() > MAX_LIST || !a.roles.iter().all(known) {
                return Err(format!(
                    "{key}: access takes up to {MAX_LIST} roles of this server that you can pick"
                ));
            }
        }
    }
    for (key, it) in &draft.items {
        let cat = kinds.get(key) == Some(&CATEGORY);
        if !(it.delete && cat) {
            continue;
        }
        let kept_child = live
            .iter()
            .map(|c| (c.id.to_string(), c.parent.map(|p| p.to_string())))
            .chain(
                draft
                    .items
                    .keys()
                    .filter(|k| is_new(k))
                    .map(|k| (k.clone(), None)),
            )
            .any(|(k, live_parent)| {
                let item = draft.items.get(&k);
                let parent = item.and_then(|i| i.parent.clone()).unwrap_or(live_parent);
                parent.as_ref() == Some(key) && !item.is_some_and(|i| i.delete)
            });
        if kept_child {
            return Err("move or delete its channels first".into());
        }
    }
    Ok(())
}

/// The feature that owns channel `id` and keeps its permissions fixed (plan 3.2a): log channels,
/// the appeal, verification and golden channels, and the channels in a ticket category.
pub fn fixed_by(config: &Value, id: &str, parent: Option<&str>) -> Option<&'static str> {
    let is = |v: &Value| v.as_str() == Some(id);
    let logs = serde_json::from_value::<brim_logging::LogConfig>(config["logging"].clone())
        .unwrap_or_default();
    if is(&config["tickets"]["log_channel"])
        || logs.channels().iter().any(|c| c.get().to_string() == id)
    {
        Some("Logging")
    } else if is(&config["verification"]["channel"]) {
        Some("Verification")
    } else if is(&config["appeals"]["channel"]) {
        Some("Appeals")
    } else if is(&config["catch"]["channel"]) {
        Some("Golden Channel")
    } else if parent.is_some_and(|p| crate::sections::ticket_categories(config).contains(&p)) {
        Some("Tickets")
    } else {
        None
    }
}

/// [`fixed_by`] with the live category, so a draft move out of the ticket category does not
/// free a ticket channel.
pub fn fixed_of(w: &World, id: &str) -> Option<&'static str> {
    let live = w.channels.iter().find(|c| c.id.to_string() == id);
    let parent = live.and_then(|c| c.parent).map(|p| p.to_string());
    fixed_by(&w.config, id, parent.as_deref())
}

/// A feature's channel keeps its own permissions: a move keeps them and a reset is dropped. An open
/// ticket's channel and the lock's channel are temporary: a draft cannot rename, move or delete them.
pub fn hold_fixed(draft: &mut Draft, w: &World) {
    for (k, it) in draft.items.iter_mut() {
        if k.parse().is_ok_and(|id| w.temp.open.contains(&id)) {
            (it.name, it.parent, it.position, it.delete) = (None, None, None, false);
        }
        if fixed_of(w, k).is_some() {
            it.reset = false;
            it.keep |= it.parent.is_some();
        }
    }
}

/// Positions as the index inside the parent, the order the UI edits. Discord's own positions have
/// gaps and ties; text-like channels sort above voice ones in a category.
pub fn normalized(mut live: Vec<ChannelImg>) -> Vec<ChannelImg> {
    let voice = |c: &ChannelImg| matches!(c.kind, 2 | 13);
    live.sort_by_key(|c| (c.parent, c.kind == CATEGORY, voice(c), c.position, c.id));
    let mut at: HashMap<(Option<u64>, bool), i64> = HashMap::new();
    for c in &mut live {
        let i = at.entry((c.parent, c.kind == CATEGORY)).or_default();
        c.position = *i;
        *i += 1;
    }
    live
}

/// The draft applied to the live channels. Category changes reach the channels synced with the
/// category; a channel with its own overwrites (an exception) keeps them.
pub fn desired(live: &[ChannelImg], draft: &Draft, ctx: &Ctx) -> Vec<Node> {
    let none = Item::default();
    let new_keys: Vec<&String> = draft
        .items
        .iter()
        .filter(|(k, it)| is_new(k) && !it.delete)
        .map(|(k, _)| k)
        .collect();
    // New channels get stand-in ids from the top of the range, far from any snowflake.
    let id_of: HashMap<String, u64> = live
        .iter()
        .map(|c| (c.id.to_string(), c.id))
        .chain(
            new_keys
                .iter()
                .enumerate()
                .map(|(i, k)| ((*k).clone(), u64::MAX - i as u64)),
        )
        .collect();
    let next = live.iter().map(|c| c.position).max().unwrap_or(0) + 1;
    let mut rows: Vec<(String, Option<&ChannelImg>, &Item)> = live
        .iter()
        .map(|c| {
            let key = c.id.to_string();
            let it = draft.items.get(&key).unwrap_or(&none);
            (key, Some(c), it)
        })
        .chain(
            new_keys
                .iter()
                .map(|k| ((*k).clone(), None, &draft.items[*k])),
        )
        .collect();
    let spots = ctx.setup.spots();
    // A new or clean channel gets the quarantine role's shape (`QuarantineSpots`).
    let quarantine = |mut ows: Vec<OverwriteImg>, id: u64| {
        if let Some(q) = ctx.setup.quarantine_role {
            if !ows.iter().any(|o| o.is_role && o.target == q) {
                let (allow, deny) = spots.shape(id, ctx.locked);
                ows.push(OverwriteImg {
                    target: q,
                    is_role: true,
                    allow,
                    deny,
                });
            }
        }
        ows
    };
    // Categories first, so their channels can follow them.
    let kind_of = |c: Option<&ChannelImg>, it: &Item| c.map_or(it.kind.unwrap_or(0), |c| c.kind);
    rows.sort_by_key(|(_, c, it)| kind_of(*c, it) != CATEGORY);
    let mut done: HashMap<String, Vec<OverwriteImg>> = HashMap::new();
    let mut nodes = vec![];
    for (key, c, it) in rows {
        let kind = kind_of(c, it);
        let name = it
            .name
            .clone()
            .or(c.map(|c| c.name.clone()))
            .unwrap_or_default();
        let parent = match (&it.parent, c) {
            (Some(p), _) => p.clone(),
            (None, c) => c.and_then(|c| c.parent).map(|p| p.to_string()),
        };
        let position = it.position.or(c.map(|c| c.position)).unwrap_or(next);
        let parent_ows = parent.as_ref().and_then(|p| done.get(p)).cloned();
        let live_cat = c
            .and_then(|c| c.parent)
            .and_then(|p| live.iter().find(|x| x.id == p));
        let follows = c.is_some_and(|c| live_cat.is_some_and(|cat| synced(c, cat)));
        let follows = follows && parent_ows.is_some() && !it.keep;
        let base = match (c, parent_ows) {
            (None, p) => quarantine(p.unwrap_or_default(), id_of[&key]),
            (Some(_), p) if it.clean => {
                quarantine(p.filter(|_| it.reset).unwrap_or_default(), id_of[&key])
            }
            (Some(_), Some(p)) if it.reset || follows => p,
            (Some(c), _) => c.overwrites.clone(),
        };
        let img = ChannelImg {
            more: Default::default(),
            id: id_of[&key],
            name: name.clone(),
            kind,
            parent: parent.as_ref().and_then(|p| id_of.get(p).copied()),
            position,
            topic: c.and_then(|c| c.topic.clone()),
            nsfw: c.is_some_and(|c| c.nsfw),
            overwrites: base,
        };
        let mut ows = match &it.access {
            Some(a) => apply(&img, img.overwrites.clone(), a, ctx),
            None => img.overwrites.clone(),
        };
        // The switches go before the grid, so a role's own cell wins.
        if let Some(l) = it.limits {
            limit(&mut ows, l, ctx);
        }
        // The grid goes before the quarantine and verification shapes, which always win.
        for (t, [allow, deny]) in &it.grid {
            if let Ok(t) = t.parse() {
                edit(&mut ows, t, true, |o| {
                    o.allow = (o.allow & !HARMLESS) | allow;
                    o.deny = (o.deny & !HARMLESS) | deny;
                });
            }
        }

        // Taking a category's overwrites (reset, move, follow) must not drop the quarantine deny.
        let q = ctx.setup.quarantine_role;
        let held = c.and_then(|c| {
            c.overwrites
                .iter()
                .find(|o| o.is_role && Some(o.target) == q)
        });
        if let Some(o) = held.filter(|o| !ows.iter().any(|x| x.is_role && x.target == o.target)) {
            ows.push(o.clone());
        }
        // The verification channel keeps the shape the join quarantine reads, and the quarantine
        // channel its own, whatever they take.
        let id = id_of[&key];
        if let Some(q) = q.filter(|_| [spots.verification, spots.open].contains(&Some(id))) {
            ows.retain(|o| !(o.is_role && o.target == q));
            let (allow, deny) = spots.shape(id, ctx.locked);
            ows.push(OverwriteImg {
                target: q,
                is_role: true,
                allow,
                deny,
            });
        }
        for o in ows.iter_mut() {
            if it.strip.contains(&o.target.to_string()) {
                *o = stripped_overwrite(o, ctx.guild, &ctx.setup);
            }
        }
        let mut img = ChannelImg {
            overwrites: ows,
            ..img
        };
        let renamed = c.is_some_and(|c| c.name != name);
        let moved =
            c.is_some_and(|c| c.parent.map(|p| p.to_string()) != parent || c.position != position);
        let changed = c.is_none_or(|c| !synced(&img, c)) || it.delete || renamed || moved;
        // A log channel the draft changes goes out locked, whatever the draft gave it: nobody
        // but Brim deletes there. One the draft leaves alone stays as it is (the bot locks it).
        if changed
            && id_of
                .get(&key)
                .is_some_and(|id| ctx.setup.log_channels.contains(id))
        {
            for o in security::lock_overwrites(&img, ctx.guild, ctx.setup.bot) {
                edit(&mut img.overwrites, o.target, o.is_role, |x| *x = o.clone());
            }
        }
        // @everyone goes last in every shape: Push writes the role allows first, and a refused
        // allow never leaves the channel hidden from members or from Brim and staff.
        crate::shapes::everyone_last(&mut img.overwrites, ctx.guild);
        done.insert(key.clone(), img.overwrites.clone());
        let access = access_of(&img.overwrites, ctx);
        let read_only = access.read_only;
        let (tag, tag_roles) = tag_of(&img, &access, ctx);
        nodes.push(Node {
            id: key,
            name,
            kind,
            parent,
            position,
            new: c.is_none(),
            deleted: it.delete,
            renamed,
            moved,
            exception: false,
            access,
            tag,
            tag_roles,
            fixed: None,
            temp: None,
            grid: img
                .overwrites
                .iter()
                .filter(|o| o.is_role && (o.allow | o.deny) & HARMLESS != 0)
                .map(|o| (o.target.to_string(), o.allow & HARMLESS, o.deny & HARMLESS))
                .collect(),
            limits: img
                .overwrites
                .iter()
                .find(|o| o.is_role && o.target == ctx.guild)
                // A read-only channel's thread denies are its own, not a switch.
                .map_or(0, |o| {
                    o.deny & LIMITS & if read_only { !THREADS } else { !0 }
                }),
            issues: vec![],
            img,
            changed,
            follows,
        });
    }
    let cats: HashMap<String, ChannelImg> = nodes
        .iter()
        .filter(|n| n.kind == CATEGORY)
        .map(|n| (n.id.clone(), n.img.clone()))
        .collect();
    for n in &mut nodes {
        n.exception = n
            .parent
            .as_ref()
            .and_then(|p| cats.get(p))
            .is_some_and(|cat| !synced(&n.img, cat));
    }
    // The order Discord shows: channels without a category on top, then each category and its channels.
    let pos: HashMap<String, i64> = nodes.iter().map(|n| (n.id.clone(), n.position)).collect();
    nodes.sort_by_key(|n| {
        let group = match (&n.parent, n.kind == CATEGORY) {
            (_, true) => (1, n.position, n.id.clone()),
            (Some(p), _) => (1, pos.get(p).copied().unwrap_or(0), p.clone()),
            (None, _) => (0, 0, String::new()),
        };
        (group, n.kind != CATEGORY, n.position, n.id.clone())
    });
    nodes
}

/// The section of `config` that uses channel `id`, by its page title.
pub fn used_by(config: &Value, id: &str, titles: Titles) -> Option<String> {
    let needle = format!("\"{id}\"");
    let (key, _) = config.as_object()?.iter().find(|(k, v)| {
        // Old role-profile data is ignored since Channel Setup replaced it.
        k.as_str() != "channel_profiles" && v.to_string().contains(&needle)
    })?;
    Some(titles(key).unwrap_or_else(|| key.clone()))
}

/// What makes the draft unsafe: the security score's channel rows on the desired channels (role
/// overwrites only), plus deleting a channel the config still uses.
/// The issues of what the draft changes (owner decision 2026-11-11): a channel the draft touches, or an
/// issue the draft brings. Problems that are already on the server are the Overview's to show.
pub fn draft_issues(
    live: &[ChannelImg],
    nodes: &[Node],
    ctx: &Ctx,
    config: &Value,
    titles: Titles,
) -> Vec<Issue> {
    let before: HashSet<String> =
        issues(&desired(live, &Draft::default(), ctx), ctx, config, titles)
            .into_iter()
            .map(|i| i.id)
            .collect();
    let changed: HashSet<&str> = nodes
        .iter()
        .filter(|n| n.changed)
        .map(|n| n.id.as_str())
        .collect();
    issues(nodes, ctx, config, titles)
        .into_iter()
        .filter(|i| changed.contains(i.channel.as_str()) || !before.contains(&i.id))
        .collect()
}

pub fn issues(nodes: &[Node], ctx: &Ctx, config: &Value, titles: Titles) -> Vec<Issue> {
    let kept: Vec<&Node> = nodes.iter().filter(|n| !n.deleted).collect();
    let key: HashMap<u64, &str> = kept.iter().map(|n| (n.img.id, n.id.as_str())).collect();
    let imgs: Vec<ChannelImg> = kept.iter().map(|n| n.img.clone()).collect();
    // Only the channel rows are kept, so the server settings here do not matter.
    let g = GuildSafety {
        id: ctx.guild,
        mfa: 1,
        verification: 2,
        content_filter: 2,
        notifications: 1,
    };
    let mut out = vec![];
    for row in security::checks(&g, &ctx.roles, &imgs, ctx.bot_pos, &ctx.setup) {
        let mut member = false;
        let (channel, id, fix) = if let Some(rest) = row.id.strip_prefix("overwrite_") {
            let Some((c, t)) = rest.split_once('_') else {
                continue;
            };
            let (Ok(c), Ok(t)) = (c.parse::<u64>(), t.parse::<u64>()) else {
                continue;
            };
            member = imgs
                .iter()
                .find(|x| x.id == c)
                .is_some_and(|x| x.overwrites.iter().any(|o| o.target == t && !o.is_role));
            let fix = DraftFix {
                strip: Some(t.to_string()),
                access: None,
            };
            (key[&c], format!("overwrite_{}_{t}", key[&c]), Some(fix))
        } else if let Some(c) = row.id.strip_prefix("log_channel_public_") {
            let Some(k) = c.parse::<u64>().ok().and_then(|c| key.get(&c)) else {
                continue;
            };
            let fix = row.fix.as_ref().map(|_| DraftFix {
                strip: None,
                access: Some(Access {
                    roles: vec![],
                    staff: true,
                    limited: Some(true),
                    ..Default::default()
                }),
            });
            (*k, format!("log_channel_public_{k}"), fix)
        } else {
            continue;
        };
        out.push(Issue {
            channel: channel.into(),
            id,
            title: row.title.into(),
            detail: row.detail,
            fix,
            member,
        });
    }
    for n in nodes.iter().filter(|n| n.deleted && !n.new) {
        if let Some(by) = used_by(config, &n.id, titles) {
            let what = if n.kind == CATEGORY {
                format!("Category {}", n.name)
            } else {
                format!("#{}", n.name)
            };
            out.push(Issue {
                channel: n.id.clone(),
                id: format!("in_use_{}", n.id),
                title: "Channel is in use".into(),
                detail: format!("{what} is used by {by}; pick another channel first."),
                fix: None,
                member: false,
            });
        }
    }
    out
}

#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    pub id: u64,
    pub position: i64,
    /// `Some(None)` = out of its category; a live id or a `new-<n>` key.
    pub parent: Option<Option<String>>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    Create {
        key: String,
        kind: u8,
        name: String,
        parent: Option<String>,
        position: i64,
        overwrites: Vec<OverwriteImg>,
    },
    Rename {
        id: u64,
        name: String,
    },
    /// One bulk call for moved channels. Discord takes one change of category in a list.
    Positions(Vec<Move>),
    Overwrite {
        channel: u64,
        ow: OverwriteImg,
    },
    DropOverwrite {
        channel: u64,
        target: u64,
    },
    Delete {
        id: u64,
    },
    /// A new role (draft key) with Discord's role body.
    RoleCreate {
        key: String,
        body: Value,
    },
    RoleEdit {
        id: u64,
        body: Value,
    },
    /// The movable roles in their new order, highest first: live ids or `new-<n>` keys. The
    /// positions are worked out when it is sent (`run::role_order`).
    RoleOrder(Vec<String>),
    RoleDelete {
        id: u64,
    },
    /// The guild PATCH body of the Server tab.
    Server(Value),
}

/// The position lists for `moves`. Discord refuses a list that changes the category of more than
/// one channel, so each one before the last goes on its own first. The last list holds every place
/// once more.
pub(super) fn place_steps(mut moves: Vec<Move>) -> Vec<Step> {
    let changes = |m: &&mut Move| m.parent.is_some();
    let alone = moves.iter_mut().filter(changes).count().saturating_sub(1);
    let mut steps = vec![];
    for m in moves.iter_mut().filter(changes).take(alone) {
        steps.push(Step::Positions(vec![m.clone()]));
        m.parent = None;
    }
    if !moves.is_empty() {
        steps.push(Step::Positions(moves));
    }
    steps
}

/// The Discord calls that turn `live` into `nodes`, in a safe order: categories, channels, names,
/// positions, overwrites, deletes last. Only differences, so a second run resumes a failed one.
pub fn plan(live: &[ChannelImg], nodes: &[Node]) -> Vec<Step> {
    let by_id: HashMap<String, &ChannelImg> = live.iter().map(|c| (c.id.to_string(), c)).collect();
    let mut steps = vec![];
    let mut fresh: Vec<&Node> = nodes.iter().filter(|n| n.new && !n.deleted).collect();
    fresh.sort_by_key(|n| n.kind != CATEGORY);
    steps.extend(fresh.iter().map(|n| Step::Create {
        key: n.id.clone(),
        kind: n.kind,
        name: n.name.clone(),
        parent: n.parent.clone(),
        position: n.position,
        overwrites: n.img.overwrites.clone(),
    }));
    let kept: Vec<(&Node, &ChannelImg)> = nodes
        .iter()
        .filter(|n| !n.new && !n.deleted)
        .filter_map(|n| Some((n, *by_id.get(&n.id)?)))
        .collect();
    for (n, c) in &kept {
        if n.renamed {
            steps.push(Step::Rename {
                id: c.id,
                name: n.name.clone(),
            });
        }
    }
    // Positions are indexes inside a parent, so every sibling of a moved channel is sent too.
    let group = |n: &Node| (n.parent.clone(), n.kind == CATEGORY);
    // A new channel takes an index position, so its kept siblings need index positions too.
    let touched: HashSet<_> = kept
        .iter()
        .filter(|(n, _)| n.moved)
        .map(|(n, _)| group(n))
        .chain(fresh.iter().map(|n| group(n)))
        .collect();
    let moves: Vec<Move> = kept
        .iter()
        .filter(|(n, _)| n.moved || touched.contains(&group(n)))
        .map(|(n, c)| Move {
            id: c.id,
            position: n.position,
            parent: (c.parent.map(|p| p.to_string()) != n.parent).then(|| n.parent.clone()),
        })
        .collect();
    steps.extend(place_steps(moves));
    for (n, c) in &kept {
        let same =
            |a: &OverwriteImg, b: &OverwriteImg| a.target == b.target && a.is_role == b.is_role;
        for o in &n.img.overwrites {
            if !c.overwrites.contains(o) {
                steps.push(Step::Overwrite {
                    channel: c.id,
                    ow: o.clone(),
                });
            }
        }
        for o in &c.overwrites {
            if !n.img.overwrites.iter().any(|x| same(x, o)) {
                steps.push(Step::DropOverwrite {
                    channel: c.id,
                    target: o.target,
                });
            }
        }
    }
    let mut gone: Vec<&Node> = nodes.iter().filter(|n| n.deleted && !n.new).collect();
    gone.sort_by_key(|n| n.kind == CATEGORY);
    steps.extend(
        gone.iter()
            .filter_map(|n| by_id.get(&n.id))
            .map(|c| Step::Delete { id: c.id }),
    );
    steps
}

/// After `key` was created as `id`: the item becomes a live one, and channels moving into it point
/// at it. A made role does the same in the role edits and the order.
pub fn remap(draft: &mut Draft, key: &str, id: &str) {
    if let Some(mut it) = draft.items.remove(key) {
        it.kind = None;
        draft.items.insert(id.into(), it);
    }
    if let Some(it) = draft.roles.remove(key) {
        // Kept under its id, so the layout takes the made role in also when a later step fails.
        draft.roles.insert(id.into(), it);
        for k in draft.role_order.iter_mut().flatten() {
            if k == key {
                *k = id.into();
            }
        }
    }
    for it in draft.items.values_mut() {
        if it
            .parent
            .as_ref()
            .is_some_and(|p| p.as_deref() == Some(key))
        {
            it.parent = Some(Some(id.into()));
        }
    }
}

/// Writes "follow the category" into the draft for every channel that follows it only because it
/// is synced in live. Push saves this first: once the category is pushed, a child whose step
/// failed is no longer synced in live and would otherwise read as an exception on the next push.
pub fn pin_follows(draft: &mut Draft, nodes: &[Node]) {
    for n in nodes.iter().filter(|n| n.follows && !n.deleted) {
        draft.items.entry(n.id.clone()).or_default().reset = true;
    }
}

/// The live server as the draft rules see it.
pub struct World {
    pub config: Value,
    pub ctx: Ctx,
    pub channels: Vec<ChannelImg>,
    /// Roles a permit or a level uses: tagged, never deleted.
    pub permit: Vec<u64>,
    /// The live server settings.
    pub settings: brim_antinuke::Settings,
    /// Raw Discord JSON for the backup Push takes first.
    pub raw: (Value, Value),
    /// Channels of open tickets and of a held lock, by Brim's own records: not part of the layout.
    pub temp: super::layout::Temp,
}

impl World {
    pub fn rc(&self) -> super::roles::RoleCtx<'_> {
        super::roles::RoleCtx {
            ctx: &self.ctx,
            permit: &self.permit,
        }
    }
}

/// The draft rules' view of the server, from a [`Live`] already read with `config`. `bot` is the
/// bot's user id.
pub async fn world_of(
    db: &PgPool,
    guild: i64,
    bot: u64,
    config: Value,
    l: &Live,
) -> sqlx::Result<World> {
    let staff: Vec<u64> = crate::permits::staff_roles(db, guild)
        .await?
        .into_iter()
        .map(|r| r as u64)
        .collect();
    let mut level_roles = crate::permits::level_roles(db, guild).await?;
    // Only roles that still exist: a deleted Owner role must not be the one let in.
    let alive = |r: &u64| l.image.roles.iter().any(|x| x.id == *r);
    // The Staff role has its own rule (`Ctx::staff_role`); a deleted one counts as off.
    let staff_role = level_roles
        .iter()
        .find(|(l, _)| l == crate::permits::STAFF)
        .map(|(_, r)| *r as u64)
        .filter(alive);
    level_roles.retain(|(l, _)| l != crate::permits::STAFF);
    let levels: Vec<u64> = level_roles.iter().map(|(_, r)| *r as u64).collect();
    let owners = level_roles
        .iter()
        .filter(|(l, _)| l == "owner")
        .map(|(_, r)| *r as u64)
        .filter(alive)
        .collect();
    // Admins and Moderators share `staff`; the Moderators-only roles are the rest.
    let mut admins: Vec<u64> = crate::permits::admin_roles(db, guild)
        .await?
        .into_iter()
        .map(|r| r as u64)
        .chain(levels.iter().copied())
        .filter(alive)
        .collect();
    admins.sort_unstable();
    admins.dedup();
    Ok(World {
        config,
        ctx: Ctx {
            guild: guild as u64,
            bot,
            staff,
            levels,
            staff_role,
            admins,
            owners,
            locked: super::live::no_backup_now(db, guild).await?,
            roles: l.image.roles.clone(),
            setup: l.setup.clone(),
            bot_pos: l.bot_pos,
        },
        channels: normalized(l.image.channels.clone()),
        permit: crate::permits::permit_roles(db, guild)
            .await?
            .into_iter()
            .map(|r| r as u64)
            .collect(),
        settings: super::layout::settings_of(&l.guild),
        raw: (l.roles.clone(), l.channels.clone()),
        temp: super::layout::temp_channels(db, guild, l.image.channels.iter().map(|c| c.id))
            .await?,
    })
}

/// Counts of what the steps do, with the names of the channels they delete.
pub fn outline(steps: &[Step], tree: &[Node]) -> String {
    let count = |f: fn(&Step) -> bool| steps.iter().filter(|s| f(s)).count();
    // A channel can stand in two lists (`plan`): it is one move.
    let moved = steps.iter().flat_map(|s| match s {
        Step::Positions(m) => m.as_slice(),
        _ => &[],
    });
    let moves = moved.map(|m| m.id).collect::<HashSet<_>>().len();
    let gone: Vec<String> = steps
        .iter()
        .filter_map(|s| match s {
            Step::Delete { id } => tree
                .iter()
                .find(|n| n.img.id == *id)
                .map(|n| n.name.clone()),
            _ => None,
        })
        .collect();
    let roles = match count(|s| {
        matches!(
            s,
            Step::RoleCreate { .. } | Step::RoleEdit { .. } | Step::RoleDelete { .. }
        )
    }) + count(|s| matches!(s, Step::RoleOrder(_)))
    {
        0 => String::new(),
        n => format!(", {n} role change(s)"),
    };
    format!(
        "{} create(s), {} rename(s), {moves} move(s), {} permission change(s), {} delete(s){}{roles}{}",
        count(|s| matches!(s, Step::Create { .. })),
        count(|s| matches!(s, Step::Rename { .. })),
        count(|s| matches!(s, Step::Overwrite { .. } | Step::DropOverwrite { .. })),
        gone.len(),
        if gone.is_empty() {
            String::new()
        } else {
            format!(" ({})", gone.join(", "))
        },
        if count(|s| matches!(s, Step::Server(_))) > 0 {
            ", server settings"
        } else {
            ""
        }
    )
}

pub fn what(step: &Step) -> String {
    match step {
        Step::Create { name, .. } => format!("create {name}"),
        Step::Rename { id, name } => format!("rename <#{id}> to {name}"),
        Step::Positions(m) => format!("move {} channel(s)", m.len()),
        Step::Overwrite { channel, ow } => format!("permissions of {} on <#{channel}>", ow.target),
        Step::DropOverwrite { channel, target } => {
            format!("remove permissions of {target} on <#{channel}>")
        }
        Step::Delete { id } => format!("delete <#{id}>"),
        Step::RoleCreate { body, .. } => format!("create role {}", body["name"]),
        Step::RoleEdit { id, .. } => format!("edit role <@&{id}>"),
        Step::RoleOrder(l) => format!("move {} role(s)", l.len()),
        Step::RoleDelete { id } => format!("delete role <@&{id}>"),
        Step::Server(_) => "server settings".into(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::sections::QUARANTINE_DENY;
    use serde_json::json;

    /// The page title the dashboard gives the Logging section.
    fn titles(key: &str) -> Option<String> {
        (key == "logging").then(|| "Logging".into())
    }

    const G: u64 = 1;
    const STAFF: u64 = 50;
    const MAIN: u64 = 99;
    const Q: u64 = 60;
    const MANAGE_CHANNELS: u64 = 0x10;

    fn role(id: u64, permissions: u64) -> RoleImg {
        RoleImg {
            more: Default::default(),
            id,
            name: format!("r{id}"),
            color: 0,
            permissions,
            position: 1,
            hoist: false,
            mentionable: false,
            managed: false,
            bot: false,
        }
    }

    fn ow(target: u64, allow: u64, deny: u64) -> OverwriteImg {
        OverwriteImg {
            target,
            is_role: true,
            allow,
            deny,
        }
    }

    fn ch(id: u64, kind: u8, parent: Option<u64>, overwrites: Vec<OverwriteImg>) -> ChannelImg {
        ChannelImg {
            more: Default::default(),
            id,
            name: format!("c{id}"),
            kind,
            parent,
            position: id as i64,
            topic: None,
            nsfw: false,
            overwrites,
        }
    }

    pub fn ctx() -> Ctx {
        Ctx {
            guild: G,
            bot: 7,
            staff: vec![STAFF],
            levels: vec![],
            staff_role: None,
            admins: vec![STAFF],
            owners: vec![],
            locked: false,
            roles: [G, 5, 6, STAFF, MAIN, Q]
                .map(|r| role(r, if r == G { VIEW } else { 0 }))
                .to_vec(),
            setup: Setup {
                quarantine_role: Some(Q),
                log_fallback: true,
                unwhitelisted_staff: vec![],
                bot_roles: vec![],
                mod_log: true,
                modules: vec![],
                main_roles: vec![MAIN],
                mod_roles: vec![],
                trusted: vec![7],
                log_channels: vec![13],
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

    /// The Staff role opens a Staff channel next to the staff permit roles, never in place of them;
    /// it stays out of an Admins channel, is no custom role, and alone it still reads as staff.
    #[test]
    fn the_staff_role_opens_staff_channels_next_to_the_permit_roles() {
        const ROLE: u64 = 77;
        let mut c = ctx();
        c.staff_role = Some(ROLE);
        c.roles.push(role(ROLE, 0));
        let hidden = || ow(G, 0, VIEW);
        let staff_only = ch(30, 0, None, vec![hidden(), ow(STAFF, VIEW, 0)]);
        let a = access_of(&staff_only.overwrites, &c);
        assert!(a.staff && a.is_limited() && a.only.is_none() && a.roles.is_empty());
        let out = apply(&staff_only, staff_only.overwrites.clone(), &a, &c);
        let sees =
            |ows: &[OverwriteImg], r: u64| ows.iter().any(|o| o.target == r && o.allow & VIEW != 0);
        assert!(sees(&out, STAFF) && sees(&out, ROLE), "{out:?}");
        // The Staff role alone (permit roles taken off by hand) is still a Staff channel.
        let only_role = ch(31, 0, None, vec![hidden(), ow(ROLE, VIEW, 0)]);
        let a = access_of(&only_role.overwrites, &c);
        assert!(a.staff && a.roles.is_empty() && a.only.is_none());
        // Admins only: the Staff role is let out, the Admins roles in.
        let mut admins = a.clone();
        admins.only = Some("admins".into());
        let out = apply(&only_role, only_role.overwrites.clone(), &admins, &c);
        assert!(!sees(&out, ROLE) && sees(&out, STAFF), "{out:?}");
        // Off (no Staff role): the same channel takes the old overwrites only.
        let off = ctx();
        let a = access_of(&staff_only.overwrites, &off);
        let out = apply(&staff_only, staff_only.overwrites.clone(), &a, &off);
        assert!(sees(&out, STAFF) && !sees(&out, ROLE));
        assert!(!c.pickable(ROLE));
    }

    /// 10 a category with synced 11 and exception 12; 20 a category with the quarantine deny;
    /// 13 a public log channel.
    fn live() -> Vec<ChannelImg> {
        vec![
            ch(10, CATEGORY, None, vec![]),
            ch(11, 0, Some(10), vec![]),
            ch(12, 0, Some(10), vec![ow(5, VIEW, 0)]),
            ch(20, CATEGORY, None, vec![ow(Q, 0, QUARANTINE_DENY)]),
            ch(13, 0, None, vec![]),
        ]
    }

    fn draft(v: Value) -> Draft {
        serde_json::from_value(json!({ "items": v })).unwrap()
    }

    fn node<'a>(nodes: &'a [Node], id: &str) -> &'a Node {
        nodes.iter().find(|n| n.id == id).unwrap()
    }

    #[test]
    fn draft_json_keeps_null_parent_apart_and_refuses_unknown_fields() {
        let d = draft(json!({"11": {"parent": null}, "12": {"name": "x"}}));
        assert_eq!(d.items["11"].parent, Some(None));
        assert_eq!(d.items["12"].parent, None);
        assert_eq!(
            serde_json::to_value(&d).unwrap(),
            json!({"items": {"11": {"parent": null}, "12": {"name": "x"}}})
        );
        assert!(serde_json::from_value::<Draft>(json!({"items": {"11": {"perms": 8}}})).is_err());
    }

    /// S23, S24: @everyone's deny goes last in every shape, a picked-roles limit keeps Brim's
    /// level roles, and an open channel keeps the bot roles in.
    #[test]
    fn everyone_goes_last_level_roles_stay_and_bot_roles_are_let_in() {
        let (mut c, level, bot_role) = (ctx(), 88, 89);
        c.levels = vec![level];
        c.setup.bot_roles = vec![bot_role];
        c.roles.extend([role(level, 0), role(bot_role, 0)]);
        let last = |n: &Node| {
            let t: Vec<u64> = n.img.overwrites.iter().map(|o| o.target).collect();
            assert_eq!(
                t.iter().rposition(|x| *x == G),
                t.len().checked_sub(1),
                "{t:?}"
            );
        };
        let sees = |n: &Node, r: u64| {
            n.img
                .overwrites
                .iter()
                .any(|o| o.target == r && o.allow & VIEW != 0)
        };
        // A limited channel that holds @everyone's deny already, then picked roles and staff.
        let mut l = live();
        l[4].overwrites = vec![ow(G, 0, VIEW), ow(level, VIEW, 0)];
        let d = draft(json!({"13": {"access": {"roles": ["5"], "staff": true, "limited": true}}}));
        let n = desired(&l, &d, &c);
        last(node(&n, "13"));
        assert!(sees(node(&n, "13"), level), "the level role stays in");
        assert!(sees(node(&n, "13"), STAFF) && sees(node(&n, "13"), 5));
        // Staff off takes the staff roles out but not the level roles' reason to be there:
        // they were never picked roles, so a roles-only limit keeps them.
        let d = draft(json!({"13": {"access": {"roles": ["5"], "staff": false, "limited": true}}}));
        let n = desired(&l, &d, &c);
        last(node(&n, "13"));
        assert!(sees(node(&n, "13"), level));
        // An open channel: main and bot roles in, @everyone last.
        let d = draft(json!({"13": {"access": {"roles": [], "limited": false}}}));
        let n = desired(&live(), &d, &c);
        last(node(&n, "13"));
        assert!(sees(node(&n, "13"), MAIN) && sees(node(&n, "13"), bot_role));
        // A grid edit does not move @everyone off the end.
        let d = draft(json!({"13": {"grid": {"5": [0, 0], G.to_string(): [0, 1 << 6]}}}));
        last(node(&desired(&live(), &d, &c), "13"));
    }

    #[test]
    fn a_moved_channel_follows_its_new_category_unless_it_keeps_its_own() {
        let c = ctx();
        let follows = desired(&live(), &draft(json!({"11": {"parent": "20"}})), &c);
        assert_eq!(
            node(&follows, "11").img.overwrites,
            vec![ow(Q, 0, QUARANTINE_DENY)]
        );
        assert!(!node(&follows, "11").exception);
        let kept = desired(
            &live(),
            &draft(json!({"11": {"parent": "20", "keep": true}})),
            &c,
        );
        // It keeps what it had (nothing), not the new category's overwrites.
        assert!(node(&kept, "11").exception);
        assert!(node(&kept, "11").img.overwrites.is_empty());
    }

    #[test]
    fn a_feature_channel_keeps_its_permissions_whatever_the_draft_says() {
        let w = World {
            config: json!({"tickets": {"category": "10"}}),
            ctx: ctx(),
            channels: live(),
            permit: vec![],
            settings: Default::default(),
            raw: (json!([]), json!([])),
            temp: Default::default(),
        };
        let mut d = draft(json!({"11": {"parent": "20", "reset": true}, "13": {"reset": true}}));
        hold_fixed(&mut d, &w);
        // 11 is in the ticket category in Discord: it moves but keeps its own.
        assert!(d.items["11"].keep && !d.items["11"].reset);
        assert!(d.items["13"].reset, "not a feature's channel");
    }

    #[test]
    fn an_open_tickets_channel_is_not_renamed_moved_or_deleted_by_a_draft() {
        let w = World {
            config: json!({}),
            ctx: ctx(),
            channels: live(),
            permit: vec![],
            settings: Default::default(),
            raw: (json!([]), json!([])),
            temp: crate::push::layout::Temp {
                open: HashSet::from([11]),
                ..Default::default()
            },
        };
        let access = json!({"roles": [], "staff": true, "limited": true});
        let mut d = draft(json!({
            "11": {"name": "x", "parent": "20", "position": 3, "delete": true, "access": access},
            "13": {"name": "y"}
        }));
        hold_fixed(&mut d, &w);
        let t = &d.items["11"];
        assert!(t.name.is_none() && t.parent.is_none() && t.position.is_none() && !t.delete);
        assert!(t.access.is_some(), "who can see it stays editable");
        assert_eq!(
            d.items["13"].name.as_deref(),
            Some("y"),
            "not a ticket channel"
        );
    }

    #[test]
    fn advanced_switches_deny_everyone_and_staff_keep_them() {
        let c = ctx();
        const FILES: u64 = 1 << 15;
        let n = desired(&live(), &draft(json!({"13": {"limits": FILES}})), &c);
        let ows = &node(&n, "13").img.overwrites;
        let of = |t: u64| {
            ows.iter()
                .find(|o| o.is_role && o.target == t)
                .cloned()
                .unwrap()
        };
        assert_eq!(of(G).deny & LIMITS, FILES);
        assert_eq!(of(STAFF).allow & FILES, FILES);
        assert_eq!(node(&n, "13").limits, FILES);
        // The access stays as it was.
        assert_eq!(
            node(&n, "13").access,
            node(&desired(&live(), &draft(json!({})), &c), "13").access
        );
        // On again: the deny goes, the rest is left.
        let back = desired(
            &n.iter()
                .filter(|x| !x.new)
                .map(|x| x.img.clone())
                .collect::<Vec<_>>(),
            &draft(json!({"13": {"limits": 0}})),
            &c,
        );
        assert_eq!(node(&back, "13").limits, 0);
        // A read-only channel keeps the members' thread denies whatever the switches say.
        let mut c = ctx();
        c.setup.main_roles = vec![];
        let ro = desired(
            &live(),
            &draft(json!({"13": {"access": {"read_only": true}, "limits": 0}})),
            &c,
        );
        let e = node(&ro, "13")
            .img
            .overwrites
            .iter()
            .find(|o| o.target == G)
            .cloned()
            .unwrap();
        assert_eq!(e.deny & THREADS, THREADS);
        // A managed staff role stays with a quarantined member: it gets no allow.
        let mut m = ctx();
        m.roles.iter_mut().find(|r| r.id == STAFF).unwrap().managed = true;
        let n = desired(&live(), &draft(json!({"13": {"limits": FILES}})), &m);
        let ows = &node(&n, "13").img.overwrites;
        assert!(!ows
            .iter()
            .any(|o| o.target == STAFF && o.allow & FILES != 0));
        // A lock's denies stay when a switch goes back on.
        let mut c = ctx();
        c.locked = true;
        let mut l = live();
        let i = l.iter().position(|x| x.id == 13).unwrap();
        l[i].overwrites.push(ow(G, 0, 1 << 6));
        let n = desired(&l, &draft(json!({"13": {"limits": 0}})), &c);
        let e = node(&n, "13")
            .img
            .overwrites
            .iter()
            .find(|o| o.target == G)
            .cloned()
            .unwrap();
        assert_eq!(e.deny & (1 << 6), 1 << 6);
        // A role's own grid cell wins over a switch.
        let c = ctx();
        let n = desired(
            &live(),
            &draft(json!({"13": {"limits": FILES, "grid": {STAFF.to_string(): [0, FILES]}}})),
            &c,
        );
        let s = node(&n, "13")
            .img
            .overwrites
            .iter()
            .find(|o| o.target == STAFF)
            .cloned()
            .unwrap();
        assert_eq!((s.allow & FILES, s.deny & FILES), (0, FILES));
        // A read-only channel's thread denies are not shown as a switch that is off.
        let mut c = ctx();
        c.setup.main_roles = vec![];
        let ro = desired(
            &live(),
            &draft(json!({"13": {"access": {"read_only": true}}})),
            &c,
        );
        assert_eq!(node(&ro, "13").limits, 0);
        // Only the switches' permissions, and never on the verification channel.
        assert!(validate(&mut draft(json!({"13": {"limits": 8}})), &live(), &c).is_err());
        c.setup.verification_channel = Some(13);
        assert!(validate(&mut draft(json!({"13": {"limits": FILES}})), &live(), &c).is_err());
    }

    #[test]
    fn read_only_admins_only_and_the_grid() {
        let mut c = ctx();
        // 13 read-only: members (the main role) read, do not write; staff write.
        let n = desired(
            &live(),
            &draft(json!({"13": {"access": {"read_only": true}}})),
            &c,
        );
        let ows = &node(&n, "13").img.overwrites;
        let of = |t: u64| ows.iter().find(|o| o.target == t).cloned().unwrap();
        assert_eq!(of(MAIN).deny & (SEND | THREADS), SEND | THREADS);
        assert_eq!(of(STAFF).allow & SEND, SEND);
        assert!(node(&n, "13").access.read_only);
        assert_eq!(node(&n, "13").tag, Some("Members read only"));
        // Public again takes the members' write deny away.
        let back = desired(
            &n.iter()
                .filter(|x| !x.new)
                .map(|x| x.img.clone())
                .collect::<Vec<_>>(),
            &draft(json!({"13": {"access": {}}})),
            &c,
        );
        assert!(!node(&back, "13").access.read_only);
        // Admins only: a Moderators-only role (6) is kept out.
        c.staff = vec![STAFF, 6];
        c.setup.mod_roles = vec![6];
        let a = desired(
            &live(),
            &draft(json!({"13": {"access": {"limited": true, "only": "admins"}}})),
            &c,
        );
        let ows = &node(&a, "13").img.overwrites;
        assert!(ows.iter().any(|o| o.target == STAFF && o.allow & VIEW != 0));
        assert!(!ows.iter().any(|o| o.target == 6 && o.allow & VIEW != 0));
        assert_eq!(node(&a, "13").access.only.as_deref(), Some("admins"));
        assert_eq!(node(&a, "13").tag, Some("Admins"));
        // Owner only needs an Owner role; a grid takes harmless bits of known roles only.
        let mut bad = draft(json!({"13": {"access": {"limited": true, "only": "owner"}}}));
        assert!(validate(&mut bad, &live(), &c).is_err());
        let mut bad = draft(json!({"13": {"grid": {"5": [8, 0]}}}));
        assert!(
            validate(&mut bad, &live(), &c).is_err(),
            "Administrator is not in the grid"
        );
        let mut ok = draft(json!({"13": {"grid": {"5": [SEND, VIEW]}}}));
        assert!(validate(&mut ok, &live(), &c).is_ok());
        let g = desired(&live(), &ok, &c);
        let o = node(&g, "13")
            .img
            .overwrites
            .iter()
            .find(|o| o.target == 5)
            .cloned()
            .unwrap();
        assert_eq!((o.allow, o.deny), (SEND, VIEW));
        assert_eq!(node(&g, "13").grid, vec![("5".to_string(), SEND, VIEW)]);
        // The grid cannot set the quarantine role, let @everyone in past verification, or touch
        // the verification channel.
        for bad in [
            json!({"13": {"grid": {Q.to_string(): [VIEW, 0]}}}),
            json!({"13": {"grid": {G.to_string(): [VIEW, 0]}}}),
        ] {
            assert!(validate(&mut draft(bad), &live(), &c).is_err());
        }
        c.setup.verification_channel = Some(13);
        assert!(validate(&mut ok.clone(), &live(), &c).is_err());
        c.setup.verification_channel = None;
        // During a lock, Public leaves the members' Send deny alone.
        let mut l = live();
        let i = l.iter().position(|x| x.id == 13).unwrap();
        l[i].overwrites.push(ow(MAIN, 0, SEND));
        c.locked = true;
        let n = desired(&l, &draft(json!({"13": {"access": {}}})), &c);
        let o = node(&n, "13")
            .img
            .overwrites
            .iter()
            .find(|o| o.target == MAIN)
            .cloned()
            .unwrap();
        assert_eq!(o.deny & SEND, SEND);
    }

    #[test]
    fn feature_channels_are_fixed() {
        let cfg = json!({"verification": {"channel": "13"}, "tickets": {"category": "20", "panels": [{"category": "21"}, {"category": null}]}, "catch": {"channel": "9"}});
        assert_eq!(fixed_by(&cfg, "13", None), Some("Verification"));
        assert_eq!(fixed_by(&cfg, "11", Some("20")), Some("Tickets"));
        assert_eq!(fixed_by(&cfg, "9", None), Some("Golden Channel"));
        assert_eq!(fixed_by(&cfg, "11", Some("10")), None);
        // A panel's own category holds ticket channels too.
        assert_eq!(fixed_by(&cfg, "11", Some("21")), Some("Tickets"));
    }

    #[test]
    fn category_change_skips_exceptions_and_reset_follows_again() {
        let (live, ctx) = (live(), ctx());
        let d = draft(json!({"10": {"access": {"roles": ["6"]}}}));
        let n = desired(&live, &d, &ctx);
        let cat = node(&n, "10");
        assert_eq!(
            (
                cat.access.is_limited(),
                cat.access.roles.clone(),
                cat.access.staff
            ),
            (true, vec!["6".to_string()], true)
        );
        assert_eq!(node(&n, "11").img.overwrites, cat.img.overwrites);
        assert!(!node(&n, "11").exception);
        let ex = node(&n, "12");
        assert!(ex.exception && !ex.access.is_limited());
        assert_eq!(ex.img.overwrites, live[2].overwrites);
        // Reset to category: the exception takes the category's overwrites.
        let d = draft(json!({"10": {"access": {"roles": ["6"]}}, "12": {"reset": true}}));
        let n = desired(&live, &d, &ctx);
        assert_eq!(node(&n, "12").img.overwrites, node(&n, "10").img.overwrites);
        assert!(!node(&n, "12").exception);
        // Back to Everyone: the main role (99) sees it, @everyone (not verified) still does not,
        // other bits and targets stay (owner decision 11-18: opening never skips verification).
        let mut locked = live.clone();
        locked[0].overwrites = vec![ow(G, 0, VIEW | 0x800), ow(MAIN, 0, VIEW), ow(6, VIEW, 0)];
        let n = desired(
            &locked,
            &draft(json!({"10": {"access": {"roles": []}}})),
            &ctx,
        );
        assert_eq!(
            node(&n, "10").img.overwrites,
            // Public clears @everyone's Send deny too (or it would still read as read-only).
            vec![ow(MAIN, VIEW, 0), ow(6, VIEW, 0), ow(G, 0, VIEW)]
        );
    }

    /// Owner decision 2026-11-18: a members' channel on a server with verification (@everyone denied,
    /// the main role let in) has no badge; Information reads "Members read only", the
    /// verification channel "Unverified", a staff-only one "Staff", a custom role its name.
    #[test]
    fn badges_tell_who_uses_a_channel() {
        let mut ctx = ctx();
        ctx.setup.verification_channel = Some(34);
        ctx.levels = vec![5];
        let live = vec![
            ch(30, 0, None, vec![ow(G, 0, VIEW), ow(MAIN, VIEW, 0)]),
            ch(
                31,
                0,
                None,
                vec![ow(G, 0, VIEW), ow(MAIN, VIEW | (1 << 16), SEND)],
            ),
            ch(
                32,
                0,
                None,
                vec![ow(G, 0, VIEW), ow(MAIN, 0, VIEW), ow(5, VIEW, 0)],
            ),
            ch(
                33,
                0,
                None,
                vec![
                    ow(G, 0, VIEW),
                    ow(MAIN, 0, VIEW),
                    ow(5, VIEW, 0),
                    ow(6, VIEW, 0),
                ],
            ),
            ch(34, 0, None, vec![ow(MAIN, 0, VIEW)]),
        ];
        let n = desired(&live, &draft(json!({})), &ctx);
        let tag = |id| (node(&n, id).tag, node(&n, id).tag_roles.clone());
        assert!(!node(&n, "30").access.is_limited());
        assert_eq!(tag("30"), (None, vec![]));
        assert_eq!(tag("31"), (Some("Members read only"), vec![]));
        assert_eq!(tag("32"), (Some("Staff"), vec![]));
        assert_eq!(tag("33"), (None, vec!["6".to_string()]));
        assert_eq!(tag("34"), (Some("Unverified"), vec![]));
        ctx.locked = true;
        let n = desired(&live, &draft(json!({})), &ctx);
        assert_eq!(node(&n, "31").tag, None, "a lock closed it");
        assert_eq!(node(&n, "32").tag, Some("Staff"));
        ctx.locked = false;
        // "Everyone" on the verification channel keeps it open to @everyone and the main role
        // out; on another channel the main role allow comes before @everyone's deny.
        let d = draft(
            json!({"34": {"access": {"roles": [], "limited": false}}, "32": {"access": {"roles": [], "limited": false}}}),
        );
        let n = desired(&live, &d, &ctx);
        let v = &node(&n, "34").img.overwrites;
        assert!(
            v.iter().any(|o| o.target == MAIN && o.deny & VIEW != 0),
            "{v:?}"
        );
        assert!(
            !v.iter().any(|o| o.target == G && o.deny & VIEW != 0),
            "{v:?}"
        );
        let o = &node(&n, "32").img.overwrites;
        let at = |t| o.iter().position(|x| x.target == t).unwrap();
        assert!(
            at(MAIN) < at(G) && o[at(MAIN)].allow & VIEW != 0 && o[at(G)].deny & VIEW != 0,
            "{o:?}"
        );
    }

    #[test]
    fn new_channel_inherits_and_gets_the_quarantine_deny() {
        let (live, ctx) = (live(), ctx());
        let mut d = draft(json!({
            "new-1": {"kind": 0, "name": "My  Chat", "parent": "10"},
            "new-2": {"kind": 0, "name": "x", "parent": "20"},
            "new-3": {"kind": 2, "name": "Voice Room"},
        }));
        validate(&mut d, &live, &ctx).unwrap();
        assert_eq!(d.items["new-1"].name.as_deref(), Some("my-chat"));
        assert_eq!(d.items["new-3"].name.as_deref(), Some("Voice Room"));
        let n = desired(&live, &d, &ctx);
        let qdeny = ow(Q, 0, QUARANTINE_DENY);
        assert_eq!(node(&n, "new-1").img.overwrites, vec![qdeny.clone()]);
        assert!(node(&n, "new-1").exception, "10 lacks the quarantine deny");
        assert!(!node(&n, "new-2").exception && node(&n, "new-2").new);
        assert_eq!(node(&n, "new-3").img.overwrites, vec![qdeny]);
    }

    #[test]
    fn the_verification_channel_keeps_its_shape_when_it_follows_a_category() {
        use crate::sections::{VERIFY_ALLOW, VERIFY_DENY};
        let (live, mut ctx) = (live(), ctx());
        ctx.setup.verification_channel = Some(11);
        let d = draft(json!({"11": {"parent": "20"}, "12": {"parent": "20"}}));
        let n = desired(&live, &d, &ctx);
        assert_eq!(
            node(&n, "11").img.overwrites,
            vec![ow(Q, VERIFY_ALLOW, VERIFY_DENY)]
        );
        let other = &node(&n, "12").img.overwrites;
        assert!(
            !other.iter().any(|o| o.allow == VERIFY_ALLOW),
            "only the verification channel"
        );
    }

    #[test]
    fn the_quarantine_channel_keeps_its_shape_and_a_lock_makes_it_read_only() {
        let (live, mut ctx) = (live(), ctx());
        ctx.setup.quarantine_channel = Some(11);
        let spots = ctx.setup.spots();
        let d = draft(json!({"11": {"parent": "20"}, "12": {"parent": "20"}}));
        let (allow, deny) = spots.shape(11, false);
        let n = desired(&live, &d, &ctx);
        assert_eq!(node(&n, "11").img.overwrites, vec![ow(Q, allow, deny)]);
        assert!(!node(&n, "12")
            .img
            .overwrites
            .iter()
            .any(|o| o.target == Q && o.allow != 0));
        ctx.locked = true;
        let (allow, deny) = spots.shape(11, true);
        assert_eq!(allow & (1 << 11), 0);
        let n = desired(&live, &d, &ctx);
        assert_eq!(node(&n, "11").img.overwrites, vec![ow(Q, allow, deny)]);
    }

    #[test]
    fn a_synced_channel_follows_its_new_category_an_exception_keeps_its_own() {
        let (live, ctx) = (live(), ctx());
        let d = draft(json!({"11": {"parent": "20"}, "12": {"parent": "20"}}));
        let n = desired(&live, &d, &ctx);
        assert_eq!(node(&n, "11").img.overwrites, live[3].overwrites);
        assert!(node(&n, "11").moved && !node(&n, "11").exception);
        assert_eq!(node(&n, "12").img.overwrites, live[2].overwrites);
        assert!(node(&n, "12").exception);
    }

    #[test]
    fn deleting_a_category_with_channels_or_a_used_channel_is_refused() {
        let (live, ctx) = (live(), ctx());
        let mut d = draft(json!({"10": {"delete": true}}));
        let e = validate(&mut d, &live, &ctx).unwrap_err();
        assert_eq!(e, "move or delete its channels first");
        let mut d =
            draft(json!({"10": {"delete": true}, "11": {"delete": true}, "12": {"parent": null}}));
        validate(&mut d, &live, &ctx).unwrap();
        let mut d = draft(json!({"new-1": {"kind": 0, "name": "x", "parent": "11"}}));
        assert!(validate(&mut d, &live, &ctx).is_err(), "11 is no category");
        let mut d = draft(json!({"11": {"access": {"roles": ["999"]}}}));
        assert!(validate(&mut d, &live, &ctx).is_err(), "not a role here");
        let mut d = draft(json!({"11": {"kind": 0}}));
        assert!(
            validate(&mut d, &live, &ctx).is_err(),
            "kind is for new ones"
        );
        // The config's log channel cannot go.
        let config = json!({"logging": {"fallback": "11"}});
        let n = desired(&live, &draft(json!({"11": {"delete": true}})), &ctx);
        let i = issues(&n, &ctx, &config, titles);
        let used = i.iter().find(|i| i.channel == "11").unwrap();
        assert_eq!(
            used.detail,
            "#c11 is used by Logging; pick another channel first."
        );
        assert!(used.fix.is_none());
    }

    #[test]
    fn push_only_stops_for_what_the_draft_changes() {
        let (live, ctx) = (live(), ctx());
        // #13 is a public log channel already; changing something else does not stop Push.
        let d = draft(json!({"11": {"name": "chat"}}));
        assert!(
            draft_issues(&live, &desired(&live, &d, &ctx), &ctx, &json!({}), titles).is_empty()
        );
        // Touching #13 does.
        let d = draft(json!({"13": {"name": "logs"}}));
        let i = draft_issues(&live, &desired(&live, &d, &ctx), &ctx, &json!({}), titles);
        let ids: Vec<_> = i.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["log_channel_public_13"]);
    }

    #[test]
    fn a_limited_category_is_no_overview_problem() {
        // What Channel Setup writes for "only these roles" must pass the Overview's own rules.
        let (live, ctx) = (live(), ctx());
        let d = draft(json!({"10": {"access": {"roles": ["6"], "staff": true}}}));
        let n = desired(&live, &d, &ctx);
        let imgs: Vec<ChannelImg> = n.iter().map(|n| n.img.clone()).collect();
        let g = GuildSafety {
            id: ctx.guild,
            mfa: 1,
            verification: 2,
            content_filter: 2,
            notifications: 1,
        };
        let rows = security::checks(&g, &ctx.roles, &imgs, ctx.bot_pos, &ctx.setup);
        assert!(!rows.iter().any(|r| r.id.starts_with("overwrite_10")
            || r.id.starts_with("overwrite_11")
            || r.id.starts_with("overwrite_12")));
    }

    /// A channel hidden by hand before Channel Setup limited it still gets the bot member's View:
    /// with its staff role deleted in Discord it would otherwise read as hidden by a failed run,
    /// and Overview Fix would open it to members (owner decision 11-18).
    #[test]
    fn limiting_an_already_hidden_channel_marks_it_with_the_bot() {
        let ctx = ctx();
        let live = vec![ch(30, 0, None, vec![ow(G, 0, VIEW), ow(STAFF, VIEW, 0)])];
        let d = draft(json!({"30": {"access": {"roles": [], "limited": true, "staff": true}}}));
        let n = desired(&live, &d, &ctx);
        let bot = node(&n, "30")
            .img
            .overwrites
            .iter()
            .find(|o| !o.is_role && o.target == ctx.bot)
            .cloned();
        assert!(
            bot.is_some_and(|o| o.allow & VIEW != 0),
            "{:?}",
            node(&n, "30").img.overwrites
        );
    }

    #[test]
    fn a_public_log_channel_is_an_issue_until_fixed() {
        let (live, ctx) = (live(), ctx());
        let n = desired(&live, &Draft::default(), &ctx);
        let i = issues(&n, &ctx, &json!({}), titles);
        assert_eq!(i.len(), 1);
        assert_eq!(i[0].id, "log_channel_public_13");
        let fix = i[0].fix.clone().unwrap().access.unwrap();
        assert_eq!(
            fix,
            Access {
                roles: vec![],
                staff: true,
                limited: Some(true),
                ..Default::default()
            }
        );
        let item = Item {
            access: Some(fix),
            ..Default::default()
        };
        let d = Draft {
            items: [("13".to_string(), item)].into(),
            ..Default::default()
        };
        let n = desired(&live, &d, &ctx);
        assert!(issues(&n, &ctx, &json!({}), titles).is_empty());
        let a = &node(&n, "13").access;
        assert!(a.is_limited() && a.staff && a.roles.is_empty());
    }

    #[test]
    fn a_dangerous_overwrite_is_an_issue_a_member_one_only_stops_push() {
        let (mut live, mut ctx) = (live(), ctx());
        ctx.setup.log_channels.clear();
        live.push(ch(14, 0, None, vec![ow(5, MANAGE_CHANNELS | VIEW, 0)]));
        let member = OverwriteImg {
            is_role: false,
            ..ow(8, MANAGE_CHANNELS, 0)
        };
        live.push(ch(15, 0, None, vec![member]));
        let n = desired(&live, &Draft::default(), &ctx);
        let i = issues(&n, &ctx, &json!({}), titles);
        assert_eq!(i.len(), 2);
        assert_eq!(
            (i[0].id.as_str(), i[0].channel.as_str(), i[0].member),
            ("overwrite_14_5", "14", false)
        );
        assert_eq!(i[0].fix.as_ref().unwrap().strip.as_deref(), Some("5"));
        // The member overwrite stops Push too; only the pulse (view) leaves it out.
        assert_eq!((i[1].id.as_str(), i[1].member), ("overwrite_15_8", true));
        let n = desired(
            &live,
            &draft(json!({"14": {"strip": ["5"]}, "15": {"strip": ["8"]}})),
            &ctx,
        );
        assert!(issues(&n, &ctx, &json!({}), titles).is_empty());
        assert_eq!(node(&n, "14").img.overwrites, vec![ow(5, VIEW, 0)]);
    }

    #[test]
    fn a_swap_sends_index_positions_for_the_whole_category() {
        let ctx = ctx();
        let mut raw = live();
        raw[1].position = 40; // Discord positions have gaps
        raw[2].position = 41;
        let live = normalized(raw);
        let pos = |id: u64| live.iter().find(|c| c.id == id).unwrap().position;
        assert_eq!(
            (pos(11), pos(12), pos(10), pos(20), pos(13)),
            (0, 1, 0, 1, 0)
        );
        let n = desired(
            &live,
            &draft(json!({"12": {"position": 0}, "11": {"position": 1}})),
            &ctx,
        );
        let Some(Step::Positions(m)) = plan(&live, &n)
            .into_iter()
            .find(|s| matches!(s, Step::Positions(_)))
        else {
            panic!("no positions step");
        };
        let mut got: Vec<_> = m.iter().map(|m| (m.id, m.position)).collect();
        got.sort();
        assert_eq!(got, [(11, 1), (12, 0)]);
        assert!(plan(&live, &desired(&live, &Draft::default(), &ctx)).is_empty());
    }

    #[test]
    fn a_resumed_push_still_moves_a_child_whose_category_went_through() {
        let (live, ctx) = (live(), ctx());
        let mut d = draft(json!({"10": {"access": {"roles": ["6"]}}}));
        let n = desired(&live, &d, &ctx);
        pin_follows(&mut d, &n);
        assert!(d.items["11"].reset, "11 follows 10 in live");
        assert!(!d.items.contains_key("12"), "12 is an exception");
        // The category's overwrites were pushed, 11's step failed.
        let mut half = live.clone();
        half[0].overwrites = node(&n, "10").img.overwrites.clone();
        let rest = plan(&half, &desired(&half, &d, &ctx));
        assert!(
            rest.iter()
                .any(|s| matches!(s, Step::Overwrite { channel: 11, .. })),
            "{rest:?}"
        );
        assert!(rest.iter().all(|s| !matches!(
            s,
            Step::Overwrite {
                channel: 10 | 12,
                ..
            }
        )));
    }

    #[test]
    fn a_new_channel_gives_its_siblings_index_positions() {
        let ctx = ctx();
        let mut raw = live();
        raw[1].position = 40;
        raw[2].position = 41;
        let live = normalized(raw);
        let d = draft(json!({"new-1": {"kind": 0, "name": "x", "parent": "10", "position": 2}}));
        let Some(Step::Positions(m)) = plan(&live, &desired(&live, &d, &ctx))
            .into_iter()
            .find(|s| matches!(s, Step::Positions(_)))
        else {
            panic!("no positions step");
        };
        let mut got: Vec<_> = m.iter().map(|m| (m.id, m.position)).collect();
        got.sort();
        assert_eq!(got, [(11, 0), (12, 1)]);
    }

    #[test]
    fn quarantine_bot_main_and_managed_roles_cannot_be_picked_and_the_deny_stays() {
        let (mut live, mut ctx) = (live(), ctx());
        ctx.setup.bot_roles = vec![5];
        ctx.roles.push(RoleImg {
            managed: true,
            bot: true,
            ..role(8, 0)
        });
        // A booster or integration role (managed, no bot) may be picked: it sees a channel only so.
        ctx.roles.push(RoleImg {
            managed: true,
            ..role(9, 0)
        });
        assert!(ctx.pickable(9) && !ctx.pickable(8));
        // Channel Setup gives such a role access only through a limited channel's picked roles:
        // the Advanced grid (the one way to write a role onto an open channel) leaves it out, so
        // an allow of it on an open channel is never one Channel Setup made.
        assert!(!ctx.grid_role(9) && !ctx.grid_role(8));
        let mut g = draft(json!({"11": {"grid": {"9": [1 << 10, 0]}}}));
        assert!(validate(&mut g, &live, &ctx).is_err());
        for r in [Q, 5, G, 8, MAIN] {
            let mut d = draft(json!({"11": {"access": {"roles": [r.to_string()]}}}));
            assert!(validate(&mut d, &live, &ctx).is_err(), "role {r}");
        }
        let mut d = draft(json!({"11": {"access": {"roles": ["6"]}}}));
        validate(&mut d, &live, &ctx).unwrap();
        // 14 has the deny as an exception in 10, 21 is synced with 20: reset and move keep it.
        let qdeny = ow(Q, 0, QUARANTINE_DENY);
        live.push(ch(14, 0, Some(10), vec![qdeny.clone()]));
        live.push(ch(21, 0, Some(20), vec![qdeny.clone()]));
        let d = draft(json!({"14": {"reset": true}, "21": {"parent": "10"}}));
        let n = desired(&live, &d, &ctx);
        assert_eq!(node(&n, "14").img.overwrites, vec![qdeny.clone()]);
        assert_eq!(node(&n, "21").img.overwrites, vec![qdeny]);
    }

    #[test]
    fn plan_runs_in_order_and_is_empty_once_applied() {
        let (live, ctx) = (live(), ctx());
        let mut d = draft(json!({
            "new-1": {"kind": 4, "name": "Events"},
            "new-2": {"kind": 0, "name": "news", "parent": "new-1"},
            "10": {"access": {"roles": ["6"]}},
            "11": {"name": "renamed"},
            "12": {"parent": "new-1", "position": 0},
            "13": {"delete": true},
        }));
        validate(&mut d, &live, &ctx).unwrap();
        let n = desired(&live, &d, &ctx);
        let steps = plan(&live, &n);
        let rank = |s: &Step| match s {
            Step::Create { kind, .. } if *kind == CATEGORY => 0,
            Step::Create { .. } => 1,
            Step::Rename { .. } => 2,
            Step::Positions(_) => 3,
            Step::Overwrite { .. } | Step::DropOverwrite { .. } => 4,
            Step::Delete { .. } => 5,
            _ => 6,
        };
        let order: Vec<_> = steps.iter().map(rank).collect();
        assert!(order.windows(2).all(|w| w[0] <= w[1]), "{order:?}");
        assert_eq!(order.iter().filter(|k| **k == 5).count(), 1);
        let moved = Move {
            id: 12,
            position: 0,
            parent: Some(Some("new-1".into())),
        };
        // New channels give their groups index positions too (here the categories).
        assert!(steps
            .iter()
            .any(|s| matches!(s, Step::Positions(m) if m.contains(&moved))));
        // Only the creates went through: the rest is still planned, nothing is created twice.
        let made: HashMap<u64, u64> = n
            .iter()
            .filter(|x| x.new)
            .enumerate()
            .map(|(i, x)| (x.img.id, 1000 + i as u64))
            .collect();
        let mut d2 = d.clone();
        for x in n.iter().filter(|x| x.new) {
            remap(&mut d2, &x.id, &made[&x.img.id].to_string());
        }
        let as_live = |x: &Node| {
            let mut c = x.img.clone();
            c.id = *made.get(&c.id).unwrap_or(&c.id);
            c.parent = c.parent.map(|p| *made.get(&p).unwrap_or(&p));
            c
        };
        let mut half = live.clone();
        half.extend(n.iter().filter(|x| x.new).map(as_live));
        let rest = plan(&half, &desired(&half, &d2, &ctx));
        assert!(rest.iter().all(|s| !matches!(s, Step::Create { .. })));
        assert_eq!(rest.len(), steps.len() - 2);
        // Everything went through: nothing is left.
        let all: Vec<ChannelImg> = n.iter().filter(|x| !x.deleted).map(as_live).collect();
        assert!(plan(&all, &desired(&all, &d2, &ctx)).is_empty());
    }
}
