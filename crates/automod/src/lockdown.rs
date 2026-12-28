//! Role-level lockdown: few API calls, exact restore from a snapshot (spec 4.5).
//! `plan` turns the guild's role list into a set of ops; the bot executes them and stores the snapshot.
use crate::window::Window;
use serde::{Deserialize, Serialize};

pub const VIEW_CHANNEL: u64 = 1 << 10;
pub const SEND_MESSAGES: u64 = 1 << 11;
const CONNECT: u64 = 1 << 20;
/// Writing in channels and threads, new threads, reactions, polls and external apps: what the
/// troubleshooter looks for on other roles and channel overwrites.
const WRITE: u64 = SEND_MESSAGES
    | SEND_IN_THREADS
    | PUBLIC_THREADS
    | PRIVATE_THREADS
    | REACTIONS
    | POLLS
    | EXTERNAL_APPS;
/// What a channel lock takes from main roles: writing, plus mentioning @everyone and setting voice
/// channel status.
pub const SILENCE: u64 = WRITE | MENTION_EVERYONE | VOICE_STATUS;
const SEND_IN_THREADS: u64 = 1 << 38;
const PUBLIC_THREADS: u64 = 1 << 35;
const PRIVATE_THREADS: u64 = 1 << 36;
const REACTIONS: u64 = 1 << 6;
const POLLS: u64 = 1 << 49;
const EXTERNAL_APPS: u64 = 1 << 50;
const MENTION_EVERYONE: u64 = 1 << 17;
const VOICE_STATUS: u64 = 1 << 48;
/// Taken too when the voice option is on: connect, speak, soundboard, stream.
pub const VOICE: u64 = CONNECT | (1 << 21) | (1 << 42) | (1 << 9);
/// Perms stripped by role lock: the one list of dangerous Discord permissions.
pub const DANGEROUS: u64 = brim_antinuke::DANGEROUS_PERMS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JoinLock {
    Kick,
    Ban,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum LockKind {
    /// Members lose Send Messages: the main roles, and @everyone where it has it ([`locked_roles`]).
    Server,
    /// They lose View Channel too; a public `#server-locked` channel is created.
    Blind,
    Channel(u64),
    /// Every role below the bot loses dangerous perms.
    Role,
    Join(JoinLock),
    /// Server + role + join (ban).
    All,
    Mixed {
        channels: bool,
        roles: bool,
        joins: bool,
    },
}

impl LockKind {
    pub fn covers(&self) -> (bool, bool, Option<JoinLock>) {
        match self {
            LockKind::Server | LockKind::Blind => (true, false, None),
            LockKind::Role => (false, true, None),
            LockKind::Join(j) => (false, false, Some(*j)),
            LockKind::All => (true, true, Some(JoinLock::Ban)),
            LockKind::Mixed {
                channels,
                roles,
                joins,
            } => (*channels, *roles, joins.then_some(JoinLock::Ban)),
            LockKind::Channel(_) => (false, false, None),
        }
    }

    /// Two locks that touch the same thing cannot both be active: unlocking one would undo the other.
    pub fn overlaps(&self, other: &LockKind) -> bool {
        let (a, b) = (self.covers(), other.covers());
        (a.0 && b.0)
            || (a.1 && b.1)
            || (a.2.is_some() && b.2.is_some())
            || matches!((self, other), (LockKind::Channel(x), LockKind::Channel(y)) if x == y)
    }

    /// This lock without the parts `active` locks already cover, so a raid's combined lock during
    /// panic still gets its join lock. `None` when nothing is left, or the lock cannot be split.
    pub fn rest(&self, active: &[LockKind]) -> Option<LockKind> {
        if !active.iter().any(|k| k.overlaps(self)) {
            return Some(self.clone());
        }
        let (c, r, j) = match self {
            LockKind::Mixed {
                channels,
                roles,
                joins,
            } => (*channels, *roles, *joins),
            LockKind::All => (true, true, true),
            _ => return None,
        };
        let covered = |part: fn(&(bool, bool, Option<JoinLock>)) -> bool| {
            active.iter().any(|k| part(&k.covers()))
        };
        let rest = LockKind::Mixed {
            channels: c && !covered(|x| x.0),
            roles: r && !covered(|x| x.1),
            joins: j && !covered(|x| x.2.is_some()),
        };
        (rest.covers() != (false, false, None)).then_some(rest)
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(default)]
pub struct LockdownPrefs {
    pub channels: bool,
    pub roles: bool,
    pub joins: bool,
    /// A kick lock also pauses Discord invites.
    pub pause_invites: bool,
    /// A channel lock also takes voice from members.
    pub voice: bool,
}

impl Default for LockdownPrefs {
    fn default() -> Self {
        Self {
            channels: true,
            roles: false,
            joins: false,
            pause_invites: true,
            voice: false,
        }
    }
}

impl LockdownPrefs {
    /// What a lock with these settings takes from the members in every channel, for the check.
    pub fn takes(&self) -> u64 {
        SILENCE | if self.voice { VOICE } else { 0 }
    }

    pub fn kind(&self) -> LockKind {
        if self.channels || self.roles || self.joins {
            LockKind::Mixed {
                channels: self.channels,
                roles: self.roles,
                joins: self.joins,
            }
        } else {
            LockKind::Server
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct RoleInfo {
    pub id: u64,
    pub perms: u64,
    pub position: i32,
    pub managed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    SetRolePerms {
        role: u64,
        perms: u64,
    },
    /// Writes the overwrite of `role` on `channel` as the lock has it
    /// ([`Snapshot::locked_overwrite`]).
    Overwrite {
        channel: u64,
        role: u64,
    },
    CreateLockedChannel,
    PauseInvites,
}

/// A lock: what it changes ([`lock_ops`]) and the exact state to restore on unlock.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Snapshot {
    pub kind: Option<LockKind>,
    /// (role, perms before the lock)
    pub role_perms: Vec<(u64, u64)>,
    /// (role, bits) what the lock takes from each role in `role_perms`.
    #[serde(default)]
    pub masks: Vec<(u64, u64)>,
    /// (role, bits) a staff role got for the time of the lock, because staff had them only through
    /// @everyone or a main role; the unlock takes them back.
    #[serde(default)]
    pub given: Vec<(u64, u64)>,
    /// (channel, role) of every overwrite the lock writes, those in `shown` too.
    pub channel_denies: Vec<(u64, u64)>,
    /// (channel, role, bits) of the overwrites that let a role go on there: staff, Brim, or
    /// @everyone in the verification channel.
    #[serde(default)]
    pub shown: Vec<(u64, u64, u64)>,
    /// (channel, role, bits) what the lock denies in its other overwrites.
    #[serde(default)]
    pub denied: Vec<(u64, u64, u64)>,
    pub join_lock: bool,
    pub invites_paused: bool,
    /// (channel, role, allow, deny) of overwrites a channel lock changed; missing ones are deleted on unlock.
    #[serde(default)]
    pub prior: Vec<(u64, u64, u64, u64)>,
    /// The blind lock's `#server-locked` channel, deleted on unlock.
    #[serde(default)]
    pub locked_channel: Option<u64>,
    /// Set before the notice channel is made, and kept while Discord may have made one that Brim got
    /// no answer about: the newest channel id from before. A later `#server-locked` is the lock's own.
    #[serde(default)]
    pub notice_since: Option<u64>,
    /// The channel lock took voice perms too.
    #[serde(default)]
    pub voice: bool,
    /// Invite and DM pauses already on before the lock paused invites; the unlock puts them back.
    #[serde(default)]
    pub prior_pauses: crate::discord_api::Pauses,
    /// How often the unlock was tried and Discord refused a part of it. Not 0: this is no lock any
    /// more, but what is left to put back ([`Snapshot::is_left`]).
    #[serde(default)]
    pub tries: u8,
}

/// The bits that `all` holds for `role`.
fn bits_of(all: &[(u64, u64)], role: u64) -> u64 {
    all.iter().find(|r| r.0 == role).map_or(0, |r| r.1)
}

fn add_bits(all: &mut Vec<(u64, u64)>, role: u64, bits: u64) {
    match all.iter_mut().find(|r| r.0 == role) {
        Some(r) => r.1 |= bits,
        None => all.push((role, bits)),
    }
}

fn overwrite_bits(all: &[(u64, u64, u64)], at: (u64, u64)) -> Option<u64> {
    all.iter().find(|o| (o.0, o.1) == at).map(|o| o.2)
}

impl Snapshot {
    /// What an unlock could not put back. It locks nothing: joins are free, and a new lock of the
    /// same part takes its saved values over ([`Snapshot::take_over`]).
    pub fn is_left(&self) -> bool {
        self.tries > 0
    }

    /// What the lock lets `role` go on doing in `channel`; None when it locks it.
    pub fn shown_in(&self, channel: u64, role: u64) -> Option<u64> {
        overwrite_bits(&self.shown, (channel, role))
    }

    /// The bits a lock of this kind takes from the roles it covers (union of both parts).
    fn takes(&self) -> u64 {
        let Some(kind) = &self.kind else { return 0 };
        let (channels, roles, _) = kind.covers();
        let silence = SILENCE
            | if matches!(kind, LockKind::Blind) {
                VIEW_CHANNEL
            } else {
                0
            }
            | if self.voice { VOICE } else { 0 };
        (if channels { silence } else { 0 }) | (if roles { DANGEROUS } else { 0 })
    }

    /// What the lock takes from `role`. Locks saved before `masks` existed took all of their kind.
    fn mask_of(&self, role: u64) -> u64 {
        let mut masks = self.masks.iter();
        match masks.find(|m| m.0 == role) {
            Some(m) => m.1,
            None if self.role_perms.iter().any(|r| r.0 == role) => self.takes(),
            None => 0,
        }
    }

    /// `role`'s permissions during the lock, from what it has without it.
    pub fn locked_role(&self, role: u64, perms: u64) -> u64 {
        perms & !self.mask_of(role) | bits_of(&self.given, role)
    }

    /// `role`'s permissions without the lock, from what it has now: only the bits the lock took
    /// come back, so permissions changed meanwhile, or held by another active lock, are kept.
    pub fn unlocked_role(&self, role: u64, now: u64) -> u64 {
        let before = bits_of(&self.role_perms, role) & self.mask_of(role);
        (now | before) & !bits_of(&self.given, role)
    }

    /// The (allow, deny) the lock writes for `role` on `channel`. Other bits of the overwrite from
    /// before the lock stay.
    pub fn locked_overwrite(&self, channel: u64, role: u64) -> (u64, u64) {
        let at = (channel, role);
        let mut prior = self.prior.iter().filter(|p| (p.0, p.1) == at);
        let (allow, deny) = prior.next().map_or((0, 0), |p| (p.2, p.3));
        if let Some(give) = self.shown_in(channel, role) {
            return (allow | give, deny & !give);
        }
        // A lock saved before `denied` existed: a blind one hid what the role could see.
        let hid = match self.kind {
            Some(LockKind::Blind) => VIEW_CHANNEL & allow,
            _ => 0,
        };
        let take = overwrite_bits(&self.denied, at).unwrap_or(SILENCE | hid);
        (allow & !take, deny | take)
    }

    /// Takes over what `left`, the rest of a refused unlock, still has to put back of the roles
    /// and overwrites this lock changes, so this lock's unlock does it. All of it when both have
    /// the same kind: they share one place in the database.
    pub fn take_over(&mut self, left: &mut Snapshot) {
        let all = left.kind == self.kind;
        let was = left.clone();
        (left.role_perms, left.masks, left.given) = Default::default();
        left.channel_denies.clear();
        for &(role, before) in &was.role_perms {
            let mask = was.mask_of(role);
            let shared = if all { mask } else { mask & self.mask_of(role) };
            if shared != 0 {
                add_bits(&mut self.role_perms, role, before & shared);
                add_bits(&mut self.masks, role, shared);
            }
            if before & mask & !shared != 0 {
                left.role_perms.push((role, before));
                left.masks.push((role, mask & !shared));
            }
        }
        for &(role, bits) in &was.given {
            let shared = if all {
                bits
            } else {
                bits & bits_of(&self.given, role)
            };
            if shared != 0 {
                add_bits(&mut self.given, role, shared);
            }
            if bits & !shared != 0 {
                left.given.push((role, bits & !shared));
            }
        }
        for &(channel, role) in &was.channel_denies {
            let at = (channel, role);
            if self.channel_denies.contains(&at) {
                continue;
            }
            if !all {
                left.channel_denies.push(at);
                continue;
            }
            self.channel_denies.push(at);
            let prior = was.prior.iter().filter(|p| (p.0, p.1) == at);
            self.prior.extend(prior.copied());
            let bits = |b| (channel, role, b);
            self.shown.extend(was.shown_in(channel, role).map(bits));
            self.denied
                .extend(overwrite_bits(&was.denied, at).map(bits));
        }
        // The pause that this lock found was the old lock's own.
        if was.invites_paused && (all || self.invites_paused) {
            self.invites_paused = true;
            self.prior_pauses = was.prior_pauses;
            left.invites_paused = false;
        }
        if all {
            self.locked_channel = self.locked_channel.or(left.locked_channel.take());
            let since = left.notice_since.take();
            self.notice_since = self.notice_since.into_iter().chain(since).min();
        }
    }

    /// Nothing is left to put back.
    pub fn is_empty(&self) -> bool {
        self.role_perms.is_empty()
            && self.given.is_empty()
            && self.channel_denies.is_empty()
            && !self.invites_paused
            && self.locked_channel.is_none()
            && self.notice_since.is_none()
    }

    /// An unlock put `role` back: it is no part of what is left.
    pub fn role_done(&mut self, role: u64) {
        for all in [&mut self.role_perms, &mut self.masks, &mut self.given] {
            all.retain(|r| r.0 != role);
        }
    }

    /// An unlock put this overwrite (channel, role) back.
    pub fn overwrite_done(&mut self, at: (u64, u64)) {
        self.channel_denies.retain(|o| *o != at);
        self.prior.retain(|o| (o.0, o.1) != at);
        self.shown.retain(|o| (o.0, o.1) != at);
        self.denied.retain(|o| (o.0, o.1) != at);
    }

    /// For an unlock that goes on after a stop, with the overwrites as they are `now` (channel, role,
    /// allow, deny): keeps those the lock still holds, and changes only the lock's own bits in them,
    /// so what somebody else changed there since stays. A deny counts as the lock's while all it took
    /// is still denied. An overwrite with nothing of the lock in it is left as it is.
    pub fn keep_locked(&mut self, now: &[(u64, u64, u64, u64)]) {
        for at in self.channel_denies.clone() {
            let find = |all: &[(u64, u64, u64, u64)]| {
                let o = all.iter().find(|o| (o.0, o.1) == at);
                o.map(|o| (o.2, o.3))
            };
            let had = find(&self.prior);
            let (before, locked) = (had.unwrap_or_default(), self.locked_overwrite(at.0, at.1));
            let live = find(now).unwrap_or_default();
            let took = locked.1 & !before.1;
            let gave = locked.0 & !before.0;
            let shown = self.shown_in(at.0, at.1).is_some();
            let ours = shown || (live.1 & took == took && live.0 & took == 0);
            let back = match shown {
                true => (live.0 & !gave, live.1 | (before.1 & !locked.1 & live.0)),
                false => (live.0 | (before.0 & !locked.0), live.1 & !took),
            };
            if !ours || back == live {
                self.overwrite_done(at);
                continue;
            }
            self.prior.retain(|o| (o.0, o.1) != at);
            if had.is_some() || back != (0, 0) {
                self.prior.push((at.0, at.1, back.0, back.1));
            }
        }
    }
}

/// The permissions the active `locks` hold `role` to; None when none of them locks it.
pub fn held_role(locks: &[Snapshot], role: u64) -> Option<u64> {
    let on = || locks.iter().filter(|l| !l.is_left());
    let saved = |l: &Snapshot| Some(l.role_perms.iter().find(|r| r.0 == role)?.1);
    // Every lock that holds the role: the lowest saved value, then what each of them does to it.
    let before = on().filter_map(saved).reduce(|a, b| a & b)?;
    let taken = on().fold(before, |p, l| p & !l.mask_of(role));
    Some(on().fold(taken, |p, l| p | bits_of(&l.given, role)))
}

/// The (allow, deny) the active `locks` hold an overwrite to; None when none of them locks it. One
/// that lets staff go on is no lock on them.
pub fn held_overwrite(locks: &[Snapshot], channel: u64, role: u64) -> Option<(u64, u64)> {
    let mut on = locks.iter().filter(|l| {
        !l.is_left()
            && l.channel_denies.contains(&(channel, role))
            && l.shown_in(channel, role).is_none()
    });
    on.next().map(|l| l.locked_overwrite(channel, role))
}

/// What the lock `s` still has to do on a server whose roles have `live` (role, permissions): right
/// after it was planned, or again after it was cut off. Staff get what they keep first, then
/// writing goes from the roles, and in a channel an allow comes before the denies. The channels
/// come in the order of the plan.
pub fn lock_ops(s: &Snapshot, live: &[(u64, u64)]) -> Vec<Op> {
    let taken = s.role_perms.iter().filter(|r| bits_of(&s.given, r.0) == 0);
    let mut ops: Vec<Op> = s
        .given
        .iter()
        .chain(taken)
        .filter_map(|&(role, _)| {
            let now = live.iter().find(|r| r.0 == role)?.1;
            let perms = s.locked_role(role, now);
            (perms != now).then_some(Op::SetRolePerms { role, perms })
        })
        .collect();
    if s.kind == Some(LockKind::Blind) && s.locked_channel.is_none() {
        ops.push(Op::CreateLockedChannel);
    }
    let mut all = s.channel_denies.clone();
    let mut place = std::collections::HashMap::new();
    for (n, o) in all.iter().enumerate() {
        place.entry(o.0).or_insert(n);
    }
    all.sort_by_key(|o| (place[&o.0], s.shown_in(o.0, o.1).is_none()));
    let write = |(channel, role)| Op::Overwrite { channel, role };
    ops.extend(all.into_iter().map(write));
    if s.invites_paused {
        ops.push(Op::PauseInvites);
    }
    ops
}

#[derive(Default)]
pub struct Plan {
    pub snapshot: Snapshot,
    /// What the lock leaves, because Brim could not give it back at the unlock ([`plan`]).
    pub kept: u64,
    /// What Brim has itself during the lock: the lock takes and gives nothing else.
    pub own: u64,
    /// The staff roles whose server-wide permissions the lock may change.
    pub staff: Vec<u64>,
    /// The staff roles above Brim's role that write only through the members' roles: the lock
    /// takes that, and Brim cannot give them writing of their own.
    pub above: Vec<u64>,
    /// The channels that members go on seeing during a blind lock, because another lock holds the
    /// overwrite that shows them.
    pub visible: Vec<u64>,
}

/// The roles a lock takes writing from: the main roles and @everyone, whose role id is the guild
/// id. A lock of the main roles alone stops nobody where @everyone may write too, or where nobody
/// holds a main role yet.
pub fn locked_roles(guild_id: u64, main_roles: &[u64]) -> Vec<u64> {
    let everyone = (!main_roles.contains(&guild_id)).then_some(guild_id);
    main_roles.iter().copied().chain(everyone).collect()
}

/// The roles that count in a lock beside the members' own.
#[derive(Clone, Copy)]
pub struct Who<'a> {
    pub main: &'a [u64],
    /// Brim's staff roles: they keep writing.
    pub staff: &'a [u64],
    /// The roles Brim wears.
    pub brim: &'a [u64],
}

const ADMIN: u64 = 1 << 3;

/// What Brim has itself while a lock of `kind` is on, so what Discord lets it give back. What it has
/// through a role the lock strips (as @everyone is) does not count.
pub fn own(kind: &LockKind, guild_id: u64, who: Who, roles: &[RoleInfo]) -> u64 {
    let (channels, role_lock, _) = kind.covers();
    let top = top_of(who, roles);
    let stripped = |r: &RoleInfo| {
        (channels && (r.id == guild_id || who.main.contains(&r.id))) || (role_lock && under(r, top))
    };
    let own = roles
        .iter()
        .filter(|r| (r.id == guild_id || who.brim.contains(&r.id)) && !stripped(r))
        .fold(0, |a, r| a | r.perms);
    if own & ADMIN != 0 {
        u64::MAX
    } else {
        own
    }
}

/// The place of Brim's highest role.
fn top_of(who: Who, roles: &[RoleInfo]) -> i32 {
    let worn = roles.iter().filter(|r| who.brim.contains(&r.id));
    worn.map(|r| r.position).max().unwrap_or(0)
}

/// Bot-managed roles and anything at/above the bot are left alone by a role lock.
fn under(r: &RoleInfo, top: i32) -> bool {
    r.position < top && !r.managed
}

/// `voice` makes a channel lock take voice perms too. Discord lets Brim give back only what Brim
/// has itself ([`own`]), so every role keeps the rest. A lock of one channel is only begun here:
/// [`lock_channel`] fills it.
pub fn plan(kind: &LockKind, guild_id: u64, who: Who, roles: &[RoleInfo], voice: bool) -> Plan {
    let main = locked_roles(guild_id, who.main);
    let (channels, role_lock, join) = kind.covers();
    let top = top_of(who, roles);
    let mut p = Plan {
        snapshot: Snapshot {
            kind: Some(kind.clone()),
            voice: channels && voice,
            join_lock: join.is_some(),
            invites_paused: join == Some(JoinLock::Kick),
            ..Default::default()
        },
        own: own(kind, guild_id, who, roles),
        ..Default::default()
    };
    let blind = matches!(kind, LockKind::Blind);
    let silence = SILENCE | if blind { VIEW_CHANNEL } else { 0 } | if voice { VOICE } else { 0 };
    let mut taken = 0;
    for r in roles {
        let member = channels && main.contains(&r.id);
        let mask = if member { silence } else { 0 }
            | if role_lock && under(r, top) {
                DANGEROUS
            } else {
                0
            };
        p.kept |= r.perms & mask & !p.own;
        if r.perms & mask & p.own != 0 {
            p.snapshot.role_perms.push((r.id, r.perms));
            p.snapshot.masks.push((r.id, mask & p.own));
        }
        // Staff wear the main role too. Its View is not for a server-wide give: `hide_allowed`.
        let view = if r.id == guild_id { VIEW_CHANNEL } else { 0 };
        if member {
            taken |= r.perms & silence & p.own & (WRITE | view);
        }
    }
    for r in roles
        .iter()
        .filter(|r| who.staff.contains(&r.id) && !main.contains(&r.id) && r.perms & ADMIN == 0)
    {
        if r.position >= top {
            if taken & SEND_MESSAGES & !r.perms != 0 {
                p.above.push(r.id);
            }
            continue;
        }
        p.staff.push(r.id);
        if taken & !r.perms != 0 {
            p.snapshot.given.push((r.id, taken & !r.perms));
        }
    }
    p
}

/// The channels a lock changes, and who keeps working in them. Permissions as before the lock.
#[derive(Clone, Copy)]
pub struct There<'a> {
    pub guild: u64,
    pub main: &'a [u64],
    /// Server-wide permissions of @everyone, and of the main roles together.
    pub everyone: u64,
    pub members: u64,
    /// (role, permissions) of the staff roles without Administrator.
    pub staff: &'a [(u64, u64)],
    /// The roles Brim wears, its own first; empty with Administrator.
    pub brim: &'a [u64],
    pub channels: &'a [u64],
    /// The role overwrites there: (channel, role, allow, deny).
    pub overwrites: &'a [(u64, u64, u64, u64)],
    /// (channel, role) other active locks hold: left as they are.
    pub held: &'a [(u64, u64)],
    /// (channel, its category) of the channels that have the overwrites of their category: Discord
    /// changes theirs with each change of the category's.
    pub synced: &'a [(u64, u64)],
}

impl There<'_> {
    /// The (allow, deny) of `role`'s own overwrite.
    fn bits(&self, channel: u64, role: u64) -> (u64, u64) {
        let mut all = self.overwrites.iter();
        let own = all.find(|o| (o.0, o.1) == (channel, role));
        own.map_or((0, 0), |o| (o.2, o.3))
    }

    /// What a member with `roles`, whose server-wide permissions are `base`, may do in `channel`.
    fn may(&self, channel: u64, base: u64, roles: impl Iterator<Item = u64>) -> u64 {
        let (allow, deny) = self.bits(channel, self.guild);
        let all = roles
            .filter(|&r| r != self.guild)
            .map(|r| self.bits(channel, r))
            .fold((0, 0), |a, b| (a.0 | b.0, a.1 | b.1));
        ((base & !deny) | allow) & !all.1 | all.0
    }

    /// What staff with `role` may do in `channel`: they wear the main roles too.
    fn staff_may(&self, channel: u64, (role, perms): (u64, u64)) -> u64 {
        let roles = self.main.iter().copied().chain([role]);
        self.may(channel, self.everyone | self.members | perms, roles)
    }

    fn taken(&self, p: &Plan, at: (u64, u64)) -> bool {
        p.snapshot.channel_denies.contains(&at) || self.held.contains(&at)
    }

    /// Adds an overwrite to the plan, saved as it is now.
    fn write(&self, p: &mut Plan, at: (u64, u64)) {
        p.snapshot.channel_denies.push(at);
        let own = self.overwrites.iter().find(|o| (o.0, o.1) == at);
        p.snapshot.prior.extend(own.copied());
    }

    fn show(&self, p: &mut Plan, channel: u64, role: u64, allow: u64) {
        self.write(p, (channel, role));
        p.snapshot.shown.push((channel, role, allow));
    }

    /// Denies `role` `bits` in `channel`, but not what Brim could not give back.
    pub fn deny(&self, p: &mut Plan, channel: u64, role: u64, bits: u64) {
        self.write(p, (channel, role));
        p.snapshot.denied.push((channel, role, bits & p.own));
    }
}

/// Locks one channel for the main roles and @everyone; staff go on ([`show_staff`]).
pub fn lock_channel(p: &mut Plan, channel: u64, there: There) {
    let (allow, deny) = there.bits(channel, there.guild);
    let everyone_writes = ((there.everyone & !deny) | allow) & SILENCE != 0;
    let members = there.everyone | there.members;
    let could = there.may(channel, members, there.main.iter().copied());
    p.kept |= could & SILENCE & !p.own;
    for role in locked_roles(there.guild, there.main) {
        // A deny for @everyone reaches staff and bots too, so none where it takes nothing.
        if role == there.guild && !there.main.is_empty() && !everyone_writes {
            continue;
        }
        there.deny(p, channel, role, SILENCE);
    }
    for &s in there.staff {
        show_staff(p, channel, s, false, there);
    }
}

/// Lets a staff role go on in a channel the plan locks (`hidden`: and hides). A role deny there
/// beats a role's server-wide permissions, so staff would be locked too. The role is allowed what
/// staff had there ([`There::staff_may`]), unless its own overwrite keeps it out.
fn show_staff(p: &mut Plan, channel: u64, s: (u64, u64), hidden: bool, there: There) {
    if there.main.contains(&s.0) || there.taken(p, (channel, s.0)) {
        return;
    }
    let (allow, deny) = there.bits(channel, s.0);
    let had = there.staff_may(channel, s) & p.own;
    let give = match hidden {
        true if had & !deny & VIEW_CHANNEL == 0 => return,
        true => had & (VIEW_CHANNEL | SILENCE),
        false => had & WRITE,
    };
    if allow & give != give {
        there.show(p, channel, s.0, give);
    }
}

/// Adds to a blind lock's plan the channels whose own overwrite lets a main role or @everyone
/// see them: taking View Channel from the role does not hide those (the standard
/// set gives every open channel such an allow). Each is saved in the snapshot as it is, so the
/// unlock puts it back exactly. With main roles @everyone keeps the verification channel (`door`),
/// by an allow of its own when it has none: a new member who cannot see it would run out of time
/// and be removed. Staff go on seeing what they saw.
pub fn hide_allowed(p: &mut Plan, door: Option<u64>, there: There) {
    let guild = there.guild;
    let main = locked_roles(guild, there.main);
    let door = door.filter(|_| !there.main.is_empty());
    if p.own & VIEW_CHANNEL == 0 {
        let sees = |o: &(u64, u64, u64, u64)| main.contains(&o.1) && o.2 & VIEW_CHANNEL != 0;
        if there.overwrites.iter().any(sees) {
            p.kept |= VIEW_CHANNEL;
        }
        return;
    }
    if let Some(d) = door.filter(|_| there.everyone & VIEW_CHANNEL != 0) {
        let (allow, deny) = there.bits(d, guild);
        if (allow | deny) & VIEW_CHANNEL == 0 && !there.taken(p, (d, guild)) {
            there.show(p, d, guild, VIEW_CHANNEL);
        }
    }
    // The category of the door first, then the door: a change of the category reaches a synced
    // door too, so what the door keeps is written after it.
    let mut synced = there.synced.iter();
    let above_door = synced.find(|s| Some(s.0) == door).map(|s| s.1);
    let rank = |c: u64| match Some(c) {
        c if c == above_door => 0,
        c if c == door => 1,
        _ => 2,
    };
    for &(channel, role, allow, _) in there.overwrites {
        let shows = main.contains(&role) && allow & VIEW_CHANNEL != 0;
        if shows && Some(channel) != door && there.held.contains(&(channel, role)) {
            // A main role that may not see the channel is hidden from it whatever @everyone may.
            let mut roles = there.main.iter().filter(|&&r| r != guild);
            let hidden =
                role == guild && roles.any(|&r| there.bits(channel, r).1 & VIEW_CHANNEL != 0);
            if !hidden && !p.visible.contains(&channel) {
                p.visible.push(channel);
            }
        }
        if !main.contains(&role)
            || allow & VIEW_CHANNEL == 0
            || there.taken(p, (channel, role))
            || (role == guild && Some(channel) == door)
        {
            continue;
        }
        // Brim without Administrator needs an allow of its own there: Discord lets nobody change
        // a channel they cannot see, so it could not open it again.
        let of = |r: &u64| there.bits(channel, *r);
        let sees = there.brim.iter().any(|r| of(r).0 & VIEW_CHANNEL != 0);
        if (role == guild || there.brim.contains(&role)) && !sees {
            let mut mine = there.brim.iter().filter(|r| !main.contains(r));
            if let Some(&r) = mine.next().filter(|r| !there.taken(p, (channel, **r))) {
                there.show(p, channel, r, VIEW_CHANNEL);
            }
        }
        there.deny(p, channel, role, SILENCE | VIEW_CHANNEL);
        for &s in there.staff {
            show_staff(p, channel, s, true, there);
        }
    }
    if let Some((d, parent)) = door.zip(above_door) {
        let all = p.snapshot.channel_denies.clone();
        for (_, role) in all.into_iter().filter(|o| o.0 == parent) {
            if there.taken(p, (d, role)) {
                continue;
            }
            let denied = overwrite_bits(&p.snapshot.denied, (parent, role));
            match p.snapshot.shown_in(parent, role) {
                _ if role == guild => there.show(p, d, role, VIEW_CHANNEL),
                Some(give) => there.show(p, d, role, give),
                None => there.deny(p, d, role, denied.unwrap_or_default()),
            }
        }
    }
    p.snapshot.channel_denies.sort_by_key(|o| rank(o.0));
    // Staff who see channels only by the server-wide View of a main role (that of @everyone is in
    // `given` already, unless Brim may not change the staff role).
    if (there.members | there.everyone) & VIEW_CHANNEL == 0 {
        return;
    }
    for &(s, perms) in there.staff.iter().filter(|s| s.1 & VIEW_CHANNEL == 0) {
        if main.contains(&s) || bits_of(&p.snapshot.given, s) & VIEW_CHANNEL != 0 {
            continue;
        }
        let saw = |c: u64| there.staff_may(c, (s, perms)) & VIEW_CHANNEL != 0;
        let alone = |c: u64, more: u64| {
            let base = there.everyone | perms | more;
            there.may(c, base, [s].into_iter()) & VIEW_CHANNEL != 0
        };
        // One change of the role does it for every channel, unless that opens one they did not see.
        let mut all = there.channels.iter();
        let opens = all.any(|&c| alone(c, VIEW_CHANNEL) && !saw(c) && !alone(c, 0));
        if p.staff.contains(&s) && !opens {
            add_bits(&mut p.snapshot.given, s, VIEW_CHANNEL);
            continue;
        }
        for &c in there.channels.iter().filter(|&&c| saw(c)) {
            show_staff(p, c, (s, perms), true, there);
        }
    }
}

/// The first lock permit `kind` needs that the actor lacks (`has` answers per permit).
pub fn missing(has: impl Fn(&str) -> bool, kind: &LockKind) -> Option<&'static str> {
    let (channels, roles, joins) = kind.covers();
    [
        (
            channels || matches!(kind, LockKind::Channel(_)),
            "lock_channels",
        ),
        (roles, "lock_staff_roles"),
        (joins.is_some(), "lock_joins"),
    ]
    .into_iter()
    .find(|(on, p)| *on && !has(p))
    .map(|(_, p)| p)
}

pub fn kind_from(name: &str, channel: Option<u64>) -> Option<LockKind> {
    Some(match name {
        // Codes: c channel, sc channels (server), k kick, b ban, r roles, s/all everything.
        "server" | "sc" => LockKind::Server,
        "blind" => LockKind::Blind,
        "role" | "roles" | "r" => LockKind::Role,
        "all" | "s" => LockKind::All,
        "kick" | "k" => LockKind::Join(JoinLock::Kick),
        "ban" | "b" => LockKind::Join(JoinLock::Ban),
        "channel" | "c" => LockKind::Channel(channel?),
        _ => return None,
    })
}

/// A permission overwrite on a channel; `role` is the member's id when `member` is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Overwrite {
    pub channel: u64,
    pub role: u64,
    pub allow: u64,
    pub deny: u64,
    pub member: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum Fix {
    SetRolePerms { role: u64, perms: u64 },
    SetOverwrite(Overwrite),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub id: String,
    /// A short name for the line, as an Overview row shows it.
    pub title: String,
    pub text: String,
    /// What Fix issues changes for this line; empty when it only reports. A security issue gets
    /// no choice on its line (owner rule 2026-12-08): what Brim can fix, Fix issues fixes.
    pub fixes: Vec<Fix>,
    /// Its fix waits for its own press: Fix issues and Fix all leave it. Another role or one member
    /// allowed in one channel, and a role's Administrator (owner decision 2026-12-08).
    #[serde(default)]
    pub own: bool,
    /// What its Fix changes, in one sentence each, for the question before it runs.
    #[serde(default)]
    pub does: String,
    /// What is true after its Fix, for the done notice.
    #[serde(default)]
    pub done: String,
}

/// What stops a lock from holding. A lock takes writing from the main roles and @everyone, so staff
/// with a role of their own keep writing (owner decision 2026-12-08): `staff` are Brim's staff roles (Admins, Moderators and the
/// level roles), and their role perms and channel allows are never an issue or a fix. `place`
/// names a channel as Discord shows it ("#rules", "Category Staff").
#[allow(clippy::too_many_arguments)]
pub fn tshoot(
    guild_id: u64,
    main_roles: &[u64],
    staff: &[u64],
    roles: &[RoleInfo],
    overwrites: &[Overwrite],
    place: impl Fn(u64) -> String,
    bot_position: i32,
    takes: u64,
    intended: &[(u64, u64)],
) -> Vec<Problem> {
    // What the lock takes from the main roles: writing always, plus `takes` (`LockdownPrefs::takes`).
    let takes = takes | WRITE;
    let main = locked_roles(guild_id, main_roles);
    // A main role is always locked, even when it is a staff role too.
    let staff: Vec<u64> = staff
        .iter()
        .filter(|r| !main.contains(r))
        .copied()
        .collect();
    let mut out = main_role_faults(guild_id, &main, roles, overwrites, bot_position, intended);
    let others = bypass_roles(guild_id, main_roles, &staff, roles, takes, bot_position);
    out.extend(others);
    out.extend(staff_above_bot(&main, &staff, roles, bot_position));
    out.extend(intended_missing(
        guild_id, &main, overwrites, &place, intended,
    ));
    out.extend(allows_past_lock(
        guild_id, &main, &staff, roles, overwrites, takes, intended, &place,
    ));
    out
}

/// Main roles that a lock cannot change or has nothing to take from.
fn main_role_faults(
    guild_id: u64,
    main: &[u64],
    roles: &[RoleInfo],
    overwrites: &[Overwrite],
    bot_position: i32,
    intended: &[(u64, u64)],
) -> Vec<Problem> {
    let everyone = roles
        .iter()
        .find(|r| r.id == guild_id)
        .map_or(0, |r| r.perms);
    let meant_there = |ch: u64| intended.iter().any(|(c, _)| *c == ch);
    let by_allow = |o: &Overwrite| {
        !o.member
            && main.contains(&o.role)
            && o.allow & SEND_MESSAGES != 0
            && !meant_there(o.channel)
    };
    let by_allow = overwrites.iter().any(by_allow);
    let mut out = vec![];
    for r in roles
        .iter()
        .filter(|r| main.contains(&r.id) && r.id != guild_id)
    {
        if r.position >= bot_position {
            out.push(Problem {
                id: format!("main_above_bot_{}", r.id),
                title: format!("Brim cannot lock <@&{}>", r.id),
                text: "It is a main role above Brim's role, so a lock cannot change it. Move Brim's role above it in Discord.".into(),
                fixes: vec![],
                own: false,
                does: String::new(),
                done: String::new(),
            });
        } else if by_allow
            && (r.perms | everyone) & (VIEW_CHANNEL | SEND_MESSAGES) != VIEW_CHANNEL | SEND_MESSAGES
        {
            // Members write by the allows of single channels, which beat a lock. A server where
            // nobody may write has nothing to lock, so that is no fault.
            out.push(Problem {
                id: format!("main_missing_{}", r.id),
                title: format!("<@&{}> has nothing for a lock to take", r.id),
                text:
                    "A main role needs View Channel and Send Messages, so a lock has them to take."
                        .into(),
                fixes: vec![Fix::SetRolePerms {
                    role: r.id,
                    perms: r.perms | VIEW_CHANNEL | SEND_MESSAGES,
                }],
                own: false,
                does: format!("Fix gives <@&{}> View Channel and Send Messages.", r.id),
                done: format!("A lock can take writing from <@&{}> now.", r.id),
            });
        }
    }
    out
}

/// Other roles that get around a lock. `staff` holds no main role.
fn bypass_roles(
    guild_id: u64,
    main_roles: &[u64],
    staff: &[u64],
    roles: &[RoleInfo],
    takes: u64,
    bot_position: i32,
) -> Vec<Problem> {
    let mut out = vec![];
    for r in roles
        .iter()
        .filter(|r| !main_roles.contains(&r.id) && !r.managed && !staff.contains(&r.id))
        // @everyone only with Administrator: a lock takes the rest from it.
        .filter(|r| r.id != guild_id || r.perms & (1 << 3) != 0)
    {
        let fixable = r.position < bot_position;
        // Brim changes only a role below its own: Discord's rule.
        let above = match fixable {
            true => "",
            false => " It is above Brim's role, so Brim cannot change it. Move Brim's role above it in Discord.",
        };
        if r.perms & (1 << 3) != 0 {
            out.push(Problem {
                id: format!("admin_{}", r.id),
                title: format!("<@&{}> gets around a lockdown", r.id),
                text: format!("It has Administrator, so a lock does not stop it.{above}"),
                fixes: fixable
                    .then_some(Fix::SetRolePerms {
                        role: r.id,
                        perms: r.perms & !(1 << 3),
                    })
                    .into_iter()
                    .collect(),
                own: true,
                does: format!("Fix takes Administrator away from <@&{}>.", r.id),
                done: format!("<@&{}> does not have Administrator now.", r.id),
            });
        } else if r.perms & takes != 0 {
            out.push(Problem {
                id: format!("bypass_{}", r.id),
                title: format!("<@&{}> gets around a lockdown", r.id),
                text: format!(
                    "It can {} in every channel during a lock. [{}]{above}",
                    verb(r.perms & takes),
                    perm_names(r.perms & takes),
                ),
                fixes: fixable
                    .then_some(Fix::SetRolePerms {
                        role: r.id,
                        perms: r.perms & !takes,
                    })
                    .into_iter()
                    .collect(),
                own: false,
                does: format!(
                    "Fix takes {} away from <@&{}>.",
                    names_and(r.perms & takes),
                    r.id
                ),
                done: format!(
                    "<@&{}> cannot {} during a lock now.",
                    r.id,
                    verb(r.perms & takes)
                ),
            });
        }
    }
    out
}

/// Staff who write through the members' roles: a lock gives their role writing of its own, but
/// not to a role above Brim's.
fn staff_above_bot(
    main: &[u64],
    staff: &[u64],
    roles: &[RoleInfo],
    bot_position: i32,
) -> Vec<Problem> {
    let mut out = vec![];
    let members = roles.iter().filter(|r| main.contains(&r.id));
    let members = members.fold(0, |a, r| a | r.perms) & SEND_MESSAGES;
    let above: Vec<&RoleInfo> = roles
        .iter()
        .filter(|r| staff.contains(&r.id) && r.position >= bot_position && r.perms & (1 << 3) == 0)
        .filter(|r| members & !r.perms != 0)
        .collect();
    if !above.is_empty() {
        let ids: Vec<String> = above.iter().map(|r| r.id.to_string()).collect();
        let names: Vec<String> = ids.iter().map(|id| format!("<@&{id}>")).collect();
        let one = above.len() == 1;
        out.push(Problem {
            id: format!("staff_above_bot_{}", ids.join("-")),
            title: format!("{} cannot write during a lock", and_list(&names)),
            text: format!(
                "Staff with {} write through the members' role, and a lock takes that. {} above Brim's role, so Brim cannot let them write. Move Brim's role above {} in Discord.",
                if one { "this role" } else { "these roles" },
                if one { "It is" } else { "They are" },
                if one { "it" } else { "them" },
            ),
            fixes: vec![],
            own: false,
            does: String::new(),
            done: String::new(),
        });
    }
    out
}

/// Channels of Brim's layout where a main role cannot do what it is meant to. `intended` is
/// (channel, allow): what the layout lets the main roles do there on purpose, such as writing in
/// the golden channel. The check holds it to exactly that: a missing bit is an issue that Fix puts
/// back, and only the bits beyond it count as getting around a lock.
fn intended_missing(
    guild_id: u64,
    main: &[u64],
    overwrites: &[Overwrite],
    place: &impl Fn(u64) -> String,
    intended: &[(u64, u64)],
) -> Vec<Problem> {
    let mut out = vec![];
    for &(ch, bits) in intended {
        for &m in main.iter().filter(|&&m| m != guild_id) {
            let o = overwrites
                .iter()
                .find(|o| o.channel == ch && o.role == m && !o.member)
                .copied()
                .unwrap_or(Overwrite {
                    channel: ch,
                    role: m,
                    allow: 0,
                    deny: 0,
                    member: false,
                });
            let missing = bits & !(o.allow & !o.deny);
            if missing != 0 {
                out.push(Problem {
                    id: format!("intended_{ch}_{m}"),
                    title: format!("The golden channel must let <@&{m}> write"),
                    text: format!(
                        "Without it, the golden channel catches nobody. [{}]",
                        perm_names(missing),
                    ),
                    fixes: vec![Fix::SetOverwrite(Overwrite {
                        allow: o.allow | bits,
                        deny: o.deny & !bits,
                        ..o
                    })],
                    own: false,
                    does: format!(
                        "Fix gives <@&{m}> {} in {} again.",
                        names_and(missing),
                        place(ch)
                    ),
                    done: format!("<@&{m}> can write in {} again.", place(ch)),
                });
            }
        }
    }
    out
}

/// An explicit allow beats the stripped role perm, so the lock would not hold there. Bots keep
/// their managed roles' allows. One line per channel and kind: the main roles (fixed by Fix
/// issues), @everyone beside main roles (fixed when ticked), and other roles and members (only
/// reported: they can be on purpose).
#[allow(clippy::too_many_arguments)]
fn allows_past_lock(
    guild_id: u64,
    main: &[u64],
    staff: &[u64],
    roles: &[RoleInfo],
    overwrites: &[Overwrite],
    takes: u64,
    intended: &[(u64, u64)],
    place: &impl Fn(u64) -> String,
) -> Vec<Problem> {
    let meant = |ch: u64, role: u64| {
        intended
            .iter()
            .filter(|(c, _)| *c == ch && main.contains(&role) && role != guild_id)
            .fold(0, |a, (_, b)| a | b)
    };
    let managed = |id: u64| roles.iter().any(|r| r.id == id && r.managed);
    let extra = |o: &Overwrite| {
        o.allow
            & takes
            & !if o.member {
                0
            } else {
                meant(o.channel, o.role)
            }
    };
    // (channel, kind, who, write bits, fixes, role and member ids)
    // The last: Brim cannot fix it without taking writing from members for good.
    // and whether every one on it is a member.
    type Line = (u64, u8, Vec<String>, u64, Vec<Fix>, Vec<u64>, bool, bool);
    let mut lines: Vec<Line> = vec![];
    for o in overwrites
        .iter()
        .filter(|o| extra(o) != 0 && (o.member || !(managed(o.role) || staff.contains(&o.role))))
    {
        // The members' roles (the main roles and @everyone) are fixed by Fix issues; other roles
        // and members each by their own press, since one may be set on purpose.
        let kind = match o.role {
            _ if o.member => 1,
            r if main.contains(&r) || r == guild_id => 0,
            _ => 1,
        };
        let who = match o.role {
            _ if o.member => format!("<@{}>", o.role),
            g if g == guild_id => "@everyone".into(),
            r => format!("<@&{r}>"),
        };
        let fix = Some(Fix::SetOverwrite(Overwrite {
            allow: o.allow & !extra(o),
            ..*o
        }));
        match lines.iter_mut().find(|l| l.0 == o.channel && l.1 == kind) {
            Some(l) => {
                l.2.push(who);
                l.3 |= extra(o);
                l.4.extend(fix);
                l.5.push(o.role);
                l.7 &= o.member;
            }
            None => lines.push((
                o.channel,
                kind,
                vec![who],
                extra(o),
                fix.into_iter().collect(),
                vec![o.role],
                false,
                o.member,
            )),
        }
    }
    // Where @everyone denies a bit the main roles allow, members write only by that allow: taking
    // it would stop them writing for good. When @everyone cannot see the channel, Fix also clears
    // that deny, so members write by their role's own perms, which the lock takes. Else Brim
    // cannot make the lock hold there without taking writing, and the line only reports.
    let everyone = |ch: u64| {
        overwrites
            .iter()
            .find(|o| o.channel == ch && o.role == guild_id && !o.member)
            .copied()
    };
    for l in lines.iter_mut().filter(|l| l.1 == 0) {
        let Some(e) = everyone(l.0) else { continue };
        let gone = overwrites
            .iter()
            .filter(|o| {
                o.channel == l.0 && !o.member && o.role != guild_id && main.contains(&o.role)
            })
            .fold(0, |a, o| a | extra(o))
            & e.deny;
        if gone == 0 {
            continue;
        }
        if e.deny & VIEW_CHANNEL == 0 {
            l.4.clear();
            l.6 = true;
            continue;
        }
        // @everyone's own fix, when it is on the line too, is the one to change: one write each.
        let at =
            l.4.iter()
                .position(|f| matches!(f, Fix::SetOverwrite(o) if o.role == guild_id && !o.member));
        let base = match at.map(|i| l.4.remove(i)) {
            Some(Fix::SetOverwrite(o)) => o,
            _ => e,
        };
        // First, so members never lose writing between the two writes.
        l.4.insert(
            0,
            Fix::SetOverwrite(Overwrite {
                deny: base.deny & !gone,
                ..base
            }),
        );
    }
    // The id holds every role and member of the line, so Apply Fix refuses when one joined a line
    // after the page showed it (`chosen` in the dashboard).
    lines
            .into_iter()
            .map(|(channel, kind, who, bits, fixes, mut ids, kept, member)| Problem {
                id: {
                    ids.sort_unstable();
                    let ids: Vec<String> = ids.iter().map(u64::to_string).collect();
                    format!("overwrite_{channel}_{kind}_{}", ids.join("-"))
                },
                title: format!(
                    "{} can {} in {} during a lock",
                    and_list(&who),
                    verb(bits),
                    place(channel)
                ),
                text: match kept {
                    true => format!(
                        "Their own allow there beats the lock. [{}] Brim leaves it: @everyone may not write there, so members write only by this allow. Change it in Discord.",
                        perm_names(bits)
                    ),
                    false => format!("Their own allow there beats the lock. [{}]", perm_names(bits)),
                },
                does: match (kind, member) {
                    (0, _) => format!(
                        "Fix takes {} away from {} in {}. Members still write by their role, which a lock takes.",
                        names_and(bits),
                        and_list(&who),
                        place(channel)
                    ),
                    (_, true) if who.len() == 1 => format!(
                        "Fix takes {} away from {} in {}. It is that one member's own allow.",
                        names_and(bits),
                        who[0],
                        place(channel)
                    ),
                    _ => format!(
                        "Fix takes {} away from {} in {}.",
                        names_and(bits),
                        and_list(&who),
                        place(channel)
                    ),
                },
                done: format!(
                    "{} cannot {} in {} during a lock now.",
                    and_list(&who),
                    verb(bits),
                    place(channel)
                ),
                fixes,
                own: kind == 1,
            })
        .collect()
}

/// What `bits` let a member do: write, talk (voice) or both.
fn verb(bits: u64) -> &'static str {
    match (bits & !VOICE != 0, bits & VOICE != 0) {
        (true, true) => "write and talk",
        (false, true) => "talk",
        _ => "write",
    }
}

/// The names of `bits`, as "A", "A and B" or "A, B and C".
pub fn names_and(bits: u64) -> String {
    let names: Vec<String> = perm_names(bits).split(", ").map(String::from).collect();
    and_list(&names)
}

/// "a", "a and b", "a, b and c".
fn and_list(items: &[String]) -> String {
    match items {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn perm_names(bits: u64) -> String {
    const NAMES: [(u64, &str); 16] = [
        (VIEW_CHANNEL, "View Channel"),
        (1 << 16, "Read Message History"),
        (1 << 15, "Attach Files"),
        (SEND_MESSAGES, "Send Messages"),
        (MENTION_EVERYONE, "Mention @everyone"),
        (VOICE_STATUS, "Set Voice Channel Status"),
        (SEND_IN_THREADS, "Send Messages in Threads"),
        (PUBLIC_THREADS, "Create Public Threads"),
        (PRIVATE_THREADS, "Create Private Threads"),
        (REACTIONS, "Add Reactions"),
        (POLLS, "Create Polls"),
        (EXTERNAL_APPS, "Use External Apps"),
        (CONNECT, "Connect"),
        (1 << 21, "Speak"),
        (1 << 42, "Use Soundboard"),
        (1 << 9, "Video"),
    ];
    // The names of the dangerous permissions, for a role lock.
    let more = brim_antinuke::PERM_NAMES.iter();
    let more = more.filter(|(b, _)| NAMES.iter().all(|(n, _)| n != b));
    NAMES
        .iter()
        .chain(more)
        .filter(|(b, _)| bits & b != 0)
        .map(|(_, n)| *n)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Ops that put every saved perm back exactly ([`Snapshot::unlocked_role`]); join lock / invites are
/// lifted by the caller via the flags. `current` is (role, perms) now.
pub fn unlock_ops(s: &Snapshot, current: &[(u64, u64)]) -> Vec<Op> {
    let only_given = s.given.iter();
    let only_given = only_given.filter(|g| !s.role_perms.iter().any(|r| r.0 == g.0));
    s.role_perms
        .iter()
        .chain(only_given)
        .filter_map(|&(role, _)| {
            let now = current.iter().find(|(r, _)| *r == role)?.1;
            let perms = s.unlocked_role(role, now);
            (perms != now).then_some(Op::SetRolePerms { role, perms })
        })
        .collect()
}

/// Mentions one member sent within a time span (the hourly mention cap).
#[derive(Debug, Default)]
pub struct MentionWatch(Window);

impl MentionWatch {
    pub fn on_mentions(&mut self, mentions: usize, now: i64, limit: usize, span_ms: i64) -> bool {
        let mut n = 0;
        for _ in 0..mentions {
            n = self.0.push(now, span_ms);
        }
        n >= limit
    }

    /// When the latest mention was counted, if any.
    pub fn last_at(&self) -> Option<i64> {
        self.0.last()
    }
}

/// Auto lockdown: N mentions from non-whitelisted members within T locks the server.
/// Each member counts for at most `share(N)`, so a lockdown takes at least three members:
/// one mass-mention is for the mentions filter to punish, not a reason to lock everyone out.
/// A member that filter does not punish (`capped` false) counts in full.
#[derive(Debug, Default)]
pub struct MentionLock(std::collections::VecDeque<(i64, u64, usize, bool)>);

impl MentionLock {
    /// Most one member counts for: under half of `limit` (so two are never enough) and
    /// about a third of it. A limit of 1 or 2 is the admin asking for one or two members.
    pub fn share(limit: usize) -> usize {
        limit.div_ceil(3).min(limit.saturating_sub(1) / 2).max(1)
    }

    pub fn on_mentions(
        &mut self,
        user: u64,
        capped: bool,
        mentions: usize,
        now: i64,
        limit: usize,
        span_ms: i64,
    ) -> bool {
        self.0.push_back((now, user, mentions, capped));
        // shortcut: a long window on a busy server keeps the newest 10k pinging messages only.
        if self.0.len() > 10_000 {
            self.0.pop_front();
        }
        while self.0.front().is_some_and(|&(t, ..)| now - t > span_ms) {
            self.0.pop_front();
        }
        // Per member, and apart for the messages the mentions filter does not punish.
        let mut per: std::collections::HashMap<(u64, bool), usize> = Default::default();
        for &(_, u, n, capped) in &self.0 {
            *per.entry((u, capped)).or_default() += n;
        }
        let cap = Self::share(limit);
        per.iter()
            .map(|(&(_, capped), &n)| if capped { n.min(cap) } else { n })
            .sum::<usize>()
            >= limit
    }
}

/// Heat panic: N raiders trigger within T, then for `duration_ms` any raider message is a timeout.
#[derive(Debug, Default)]
pub struct Panic {
    window: Window,
    pub active_until: i64,
}

impl Panic {
    /// Call when a raider triggers the automod; returns true if panic just started.
    pub fn on_raider_trigger(
        &mut self,
        now: i64,
        limit: usize,
        span_ms: i64,
        duration_ms: i64,
    ) -> bool {
        if self.window.push(now, span_ms) >= limit && !self.active(now) {
            self.active_until = now + duration_ms;
            return true;
        }
        false
    }

    pub fn active(&self, now: i64) -> bool {
        now < self.active_until
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const G: u64 = 1;
    /// Brim's own role: Administrator, at `pos`.
    fn brim(pos: i32) -> RoleInfo {
        RoleInfo {
            managed: true,
            ..role(999, ADMIN, pos)
        }
    }
    fn plan(k: &LockKind, g: u64, main: &[u64], r: &[RoleInfo], pos: i32, voice: bool) -> Plan {
        let roles = [r, &[brim(pos)]].concat();
        let (staff, brim) = (&[][..], &[999][..]);
        let mut p = super::plan(k, g, Who { main, staff, brim }, &roles, voice);
        if let LockKind::Channel(c) = *k {
            lock_channel(&mut p, c, there(main, &roles, &[], &[]));
        }
        p
    }
    /// The channels as a lock sees them, with these staff roles and overwrites.
    fn there<'a>(
        main: &'a [u64],
        roles: &[RoleInfo],
        staff: &'a [(u64, u64)],
        overwrites: &'a [(u64, u64, u64, u64)],
    ) -> There<'a> {
        let of = |f: &dyn Fn(u64) -> bool| {
            let all = roles.iter().filter(|r| f(r.id));
            all.fold(0, |a, r| a | r.perms)
        };
        There {
            guild: G,
            main,
            everyone: of(&|r| r == G),
            members: of(&|r| main.contains(&r)),
            staff,
            brim: &[],
            channels: &[],
            overwrites,
            held: &[],
            synced: &[],
        }
    }
    /// What the lock changes on a server with these roles.
    fn ops(p: &Plan, roles: &[RoleInfo]) -> Vec<Op> {
        let live: Vec<_> = roles.iter().map(|r| (r.id, r.perms)).collect();
        lock_ops(&p.snapshot, &live)
    }
    fn role(id: u64, perms: u64, position: i32) -> RoleInfo {
        RoleInfo {
            id,
            perms,
            position,
            managed: false,
        }
    }
    fn roles() -> Vec<RoleInfo> {
        vec![
            role(G, VIEW_CHANNEL | SEND_MESSAGES, 0),
            role(10, VIEW_CHANNEL | SEND_MESSAGES, 1),
            role(11, (1 << 2) | VIEW_CHANNEL, 2), // can ban
            role(12, 1 << 3, 9),                  // admin, above bot
        ]
    }

    /// The rest of a stopped unlock keeps the lock's bits only, and drops what is no lock any more.
    #[test]
    fn a_stopped_unlock_takes_back_only_its_own_bits() {
        let shut = SILENCE | VIEW_CHANNEL;
        let ows = [1, 2, 3, 4, 5].map(|c| (c, 9));
        let snap = Snapshot {
            kind: Some(LockKind::Blind),
            channel_denies: ows.to_vec(),
            // Members saw 1 and 2, staff 4; 3 was shut before; 5 is staff's own later.
            prior: vec![
                (1, 9, VIEW_CHANNEL, 0),
                (2, 9, VIEW_CHANNEL, 0),
                (3, 9, 0, shut),
            ],
            shown: vec![(4, 9, VIEW_CHANNEL)],
            denied: [1, 2, 3, 5].map(|c| (c, 9, shut)).to_vec(),
            ..Default::default()
        };
        let mut rest = snap.clone();
        let attach = 1 << 15;
        rest.keep_locked(&[
            (1, 9, 0, shut | attach),
            // Put back already.
            (2, 9, VIEW_CHANNEL, 0),
            (3, 9, 0, shut | attach),
            (4, 9, VIEW_CHANNEL | attach, 0),
            (5, 9, 0, VIEW_CHANNEL | SEND_MESSAGES),
        ]);
        assert_eq!(rest.channel_denies, [(1, 9), (4, 9)]);
        assert_eq!(
            rest.prior,
            [(1, 9, VIEW_CHANNEL, attach), (4, 9, attach, 0)]
        );
    }

    #[test]
    fn a_server_lock_never_gives_back_view_channel() {
        let p = plan(&LockKind::Server, G, &[10], &roles(), 5, false);
        // Staff took View Channel away from the role during the lock: it stays away.
        assert!(unlock_ops(&p.snapshot, &[(10, SEND_MESSAGES)])
            .iter()
            .all(|o| !matches!(o, Op::SetRolePerms { perms, .. } if perms & VIEW_CHANNEL != 0)));
    }

    #[test]
    fn server_lock_is_one_patch_per_main_role_and_restores_exactly() {
        let mut r = roles();
        r[0].perms = 0;
        let p = plan(&LockKind::Server, G, &[10], &r, 5, false);
        assert_eq!(
            ops(&p, &r),
            vec![Op::SetRolePerms {
                role: 10,
                perms: VIEW_CHANNEL
            }]
        );
        assert_eq!(
            unlock_ops(&p.snapshot, &[(10, VIEW_CHANNEL | 1)]),
            vec![Op::SetRolePerms {
                role: 10,
                perms: VIEW_CHANNEL | SEND_MESSAGES | 1
            }]
        );
        // A role deleted meanwhile is skipped.
        assert!(unlock_ops(&p.snapshot, &[]).is_empty());
    }

    #[test]
    fn channel_lock_keeps_its_full_deny_list_on_main_roles() {
        // Send Messages, Send in Threads, Public + Private Threads, Add Reactions, Create Polls,
        // Use External Apps, Mention @everyone, Set Voice Channel Status. Deliberately stricter
        // than denying only Send Messages: do not trim this list.
        let bits = [11, 38, 35, 36, 6, 49, 50, 17, 48];
        assert_eq!(SILENCE, bits.iter().map(|b| 1u64 << b).sum::<u64>());
        let p = plan(&LockKind::Channel(7), G, &[10], &roles(), 5, false);
        assert_eq!(p.snapshot.denied, [(7, 10, SILENCE), (7, G, SILENCE)]);
    }

    #[test]
    fn channel_lock_silences_threads_reactions_and_optionally_voice() {
        let all = SILENCE | VOICE | VIEW_CHANNEL | 1;
        let r = [role(10, all, 1)];
        let p = plan(&LockKind::Server, G, &[10], &r, 5, false);
        assert_eq!(
            ops(&p, &r),
            vec![Op::SetRolePerms {
                role: 10,
                perms: VOICE | VIEW_CHANNEL | 1
            }]
        );
        let p = plan(&LockKind::Server, G, &[10], &r, 5, true);
        assert_eq!(
            ops(&p, &r),
            vec![Op::SetRolePerms {
                role: 10,
                perms: VIEW_CHANNEL | 1
            }]
        );
        // Unlock gives back every taken bit, voice included.
        assert_eq!(
            unlock_ops(&p.snapshot, &[(10, VIEW_CHANNEL | 1)]),
            vec![Op::SetRolePerms {
                role: 10,
                perms: all
            }]
        );
    }

    #[test]
    fn a_combined_lock_takes_only_the_parts_left() {
        let raid = LockKind::Mixed {
            channels: true,
            roles: false,
            joins: true,
        };
        let joins_only = LockKind::Mixed {
            channels: false,
            roles: false,
            joins: true,
        };
        // Panic holds Role and Server: a raid still locks joins.
        let panic = [LockKind::Role, LockKind::Server];
        assert_eq!(raid.rest(&panic), Some(joins_only.clone()));
        assert_eq!(LockKind::All.rest(&panic), Some(joins_only.clone()));
        assert_eq!(raid.rest(&[]), Some(raid.clone()));
        assert_eq!(joins_only.rest(&[LockKind::Join(JoinLock::Kick)]), None);
        // A lock of one part is never split.
        assert_eq!(LockKind::Server.rest(&[LockKind::All]), None);
        assert_eq!(
            LockKind::Channel(5).rest(&[LockKind::Channel(6)]),
            Some(LockKind::Channel(5))
        );
    }

    #[test]
    fn overlapping_locks() {
        assert!(LockKind::Server.overlaps(&LockKind::All));
        assert!(!LockKind::Server.overlaps(&LockKind::Role));
        assert!(!LockKind::Channel(1).overlaps(&LockKind::Channel(2)));
        assert!(LockKind::Channel(1).overlaps(&LockKind::Channel(1)));
        assert!(LockKind::Join(JoinLock::Kick).overlaps(&LockKind::Join(JoinLock::Ban)));
    }

    #[test]
    fn no_main_roles_falls_back_to_everyone_and_blind_hides_channels() {
        let p = plan(&LockKind::Blind, G, &[], &roles(), 5, false);
        assert_eq!(
            ops(&p, &roles()),
            vec![
                Op::SetRolePerms { role: G, perms: 0 },
                Op::CreateLockedChannel
            ]
        );
    }

    #[test]
    fn role_lock_skips_roles_at_or_above_bot() {
        let p = plan(&LockKind::Role, G, &[], &roles(), 5, false);
        assert_eq!(
            ops(&p, &roles()),
            vec![Op::SetRolePerms {
                role: 11,
                perms: VIEW_CHANNEL
            }]
        );
        assert_eq!(p.snapshot.role_perms, vec![(11, (1 << 2) | VIEW_CHANNEL)]);
    }

    #[test]
    fn unlock_gives_a_member_role_every_bit_back() {
        // Mention @everyone, Set Voice Channel Status, Create Polls and Use External Apps on top
        // of the usual member permissions: all of them must survive a lock and unlock.
        let member = SEND_MESSAGES
            | VOICE
            | VIEW_CHANNEL
            | 1
            | (1 << 17)
            | (1 << 48)
            | (1 << 49)
            | (1 << 50);
        for kind in [LockKind::Server, LockKind::Blind, LockKind::All] {
            let was = [role(10, member, 1)];
            let p = plan(&kind, G, &[10], &was, 5, true);
            // The lock must really take all four, so their return is tested.
            let taken = |r: &[(u64, u64)]| r.iter().find(|x| x.0 == 10).map_or(member, |x| x.1);
            let locked: Vec<(u64, u64)> = ops(&p, &was)
                .iter()
                .filter_map(|o| match o {
                    Op::SetRolePerms { role, perms } => Some((*role, *perms)),
                    _ => None,
                })
                .collect();
            assert_eq!(
                taken(&locked) & ((1 << 17) | (1 << 48) | (1 << 49) | (1 << 50)),
                0,
                "{kind:?}"
            );
            assert_eq!(
                unlock_ops(&p.snapshot, &locked),
                vec![Op::SetRolePerms {
                    role: 10,
                    perms: member
                }],
                "{kind:?}"
            );
        }
    }

    #[test]
    fn all_combines_without_double_snapshotting() {
        let p = plan(&LockKind::All, G, &[11], &roles(), 5, false);
        // role 11 is both a main role and dangerous: snapshotted once, with the original perms
        assert_eq!(
            p.snapshot
                .role_perms
                .iter()
                .filter(|(id, _)| *id == 11)
                .count(),
            1
        );
        assert!(p.snapshot.join_lock && !p.snapshot.invites_paused);
        // A main role with something of both parts loses both.
        let r = [role(10, SEND_MESSAGES | (1 << 2) | 1, 1)];
        let p = plan(&LockKind::All, G, &[10], &r, 5, false);
        assert_eq!(ops(&p, &r), [Op::SetRolePerms { role: 10, perms: 1 }]);
    }

    #[test]
    fn kick_join_lock_pauses_invites_and_channel_lock_denies_main() {
        let p = plan(&LockKind::Join(JoinLock::Kick), G, &[], &[], 5, false);
        assert!(p.snapshot.join_lock);
        assert_eq!(ops(&p, &[]), [Op::PauseInvites]);
        let p = plan(&LockKind::Channel(77), G, &[10, 11], &[], 5, false);
        assert_eq!(ops(&p, &[]).len(), 2);
    }

    #[test]
    fn staff_above_brim_without_writing_are_one_row() {
        let rs = [
            role(G, VIEW_CHANNEL, 0),
            role(10, VIEW_CHANNEL | SEND_MESSAGES, 1),
            role(20, 0, 2),
            // Above Brim: two without writing, one with it, one Administrator.
            role(21, 0, 6),
            role(22, 0, 7),
            role(23, SEND_MESSAGES, 8),
            role(24, ADMIN, 9),
        ];
        let name = |c: u64| format!("#c{c}");
        let found = |staff: &[u64]| tshoot(G, &[10], staff, &rs, &[], name, 5, 0, &[]);
        let p = found(&[20, 21, 22, 23, 24]);
        let ours: Vec<_> = p.iter().filter(|p| p.id.starts_with("staff_")).collect();
        assert_eq!(ours.len(), 1);
        assert_eq!(ours[0].id, "staff_above_bot_21-22");
        assert!(ours[0].title.starts_with("<@&21> and <@&22> cannot write"));
        assert!(ours[0].fixes.is_empty());
        assert!(!found(&[20, 23]).iter().any(|p| p.id.starts_with("staff_")));
    }

    #[test]
    fn a_new_lock_takes_over_the_pause_and_the_notice() {
        let left = || Snapshot {
            kind: Some(LockKind::Blind),
            invites_paused: true,
            prior_pauses: (Some(5), None),
            locked_channel: Some(9),
            tries: 1,
            ..Default::default()
        };
        assert!(!left().is_empty());
        let take = |kind: LockKind, invites_paused| {
            let (mut old, mut new) = (left(), Snapshot::default());
            (new.kind, new.invites_paused) = (Some(kind), invites_paused);
            new.prior_pauses = (Some(7), None);
            new.take_over(&mut old);
            (new, old)
        };
        let (new, old) = take(LockKind::Blind, false);
        assert!(new.invites_paused && old.is_empty());
        assert_eq!((new.prior_pauses.0, new.locked_channel), (Some(5), Some(9)));
        let (new, old) = take(LockKind::Join(JoinLock::Kick), true);
        assert_eq!(new.prior_pauses.0, Some(5));
        assert!(!old.invites_paused && old.locked_channel == Some(9));
        let (new, old) = take(LockKind::Server, false);
        assert!(!new.invites_paused && old.invites_paused);
    }

    #[test]
    fn tshoot_flags_bypass_roles_and_unlockable_main_roles() {
        let o = |role, member| Overwrite {
            channel: 7,
            role,
            allow: SEND_MESSAGES | VIEW_CHANNEL,
            deny: 0,
            member,
        };
        // Main role, another role, a member, @everyone, and a bot's managed role (skipped).
        let ow = [
            o(10, false),
            o(11, false),
            o(99, true),
            o(G, false),
            o(13, false),
        ];
        let mut rs = roles();
        rs.push(RoleInfo {
            managed: true,
            ..role(13, 0, 1)
        });
        let name = |c: u64| format!("#c{c}");
        let p = tshoot(G, &[10], &[], &rs, &ow, name, 5, 0, &[]);
        let ids: Vec<&str> = p.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(
            ids,
            vec!["admin_12", "overwrite_7_0_1-10", "overwrite_7_1_11-99"]
        );
        // The members' roles are fixed with no choice (@everyone beside the main roles too);
        // other roles and members each by their own press (`own`), the member as a member.
        let fixes: Vec<(usize, bool)> = p[1..].iter().map(|p| (p.fixes.len(), p.own)).collect();
        assert_eq!(fixes, [(2, false), (2, true)]);
        assert!(p[2]
            .fixes
            .iter()
            .any(|f| matches!(f, Fix::SetOverwrite(o) if o.member && o.role == 99 && o.allow == VIEW_CHANNEL)));
        // Administrator on a role above Brim: no fix, and the line says why.
        assert!(p[0].fixes.is_empty() && p[0].text.contains("above Brim's role"));
        let solo = tshoot(G, &[], &[], &roles(), &[o(G, false)], name, 5, 0, &[]);
        assert!(solo
            .iter()
            .any(|p| p.id == "overwrite_7_0_1" && p.fixes.len() == 1));
        // One line per channel and kind, the channel by name, the roles and members listed.
        // The title says who and where, the text only why and which permission.
        assert_eq!(
            p[2].title,
            "<@&11> and <@99> can write in #c7 during a lock"
        );
        assert_eq!(
            p[2].text,
            "Their own allow there beats the lock. [Send Messages]"
        );
        assert_eq!(
            p[2].done,
            "<@&11> and <@99> cannot write in #c7 during a lock now."
        );
        assert_eq!(
            p[2].does,
            "Fix takes Send Messages away from <@&11> and <@99> in #c7."
        );
        assert!(p[1].title.starts_with("<@&10> and @everyone can write"));
        assert_eq!(
            p[1].fixes[..1],
            [Fix::SetOverwrite(Overwrite {
                channel: 7,
                role: 10,
                allow: VIEW_CHANNEL,
                deny: 0,
                member: false,
            })]
        );
        // Staff roles keep writing during a lock: their role perms and allows are no issue, and
        // Fix issues never takes them. A main role that is staff too is still locked.
        let staff = tshoot(G, &[10], &[10, 11, 12], &rs, &ow, name, 5, 0, &[]);
        let ids: Vec<&str> = staff.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["overwrite_7_0_1-10", "overwrite_7_1_99"]);
        assert_eq!(staff[1].title, "<@99> can write in #c7 during a lock");
        // One member's allow: the question says so.
        assert_eq!(
            staff[1].does,
            "Fix takes Send Messages away from <@99> in #c7. It is that one member's own allow."
        );
        // With "Lock voice too" on, a voice allow beats the lock too; off, it is no issue.
        let talk = Overwrite {
            channel: 8,
            role: 10,
            allow: CONNECT,
            deny: 0,
            member: false,
        };
        let lines = |t| {
            tshoot(G, &[10], &[], &roles(), &[talk], name, 5, t, &[])
                .into_iter()
                .filter(|p| p.id.starts_with("overwrite"))
                .collect::<Vec<_>>()
        };
        assert!(lines(0).is_empty());
        let v = lines(VOICE);
        assert_eq!(v[0].title, "<@&10> can talk in #c8 during a lock");
        assert_eq!(v[0].text, "Their own allow there beats the lock. [Connect]");
        assert_eq!(
            v[0].fixes,
            vec![Fix::SetOverwrite(Overwrite { allow: 0, ..talk })]
        );
        // The golden channel: the main roles write there on purpose. Exactly that is kept, more
        // is an issue, and a missing allow is put back.
        const GOLD: u64 = VIEW_CHANNEL | SEND_MESSAGES;
        let gold = |allow| Overwrite {
            channel: 9,
            role: 10,
            allow,
            deny: 0,
            member: false,
        };
        let only = |p: Vec<Problem>| {
            p.into_iter()
                .filter(|p| !p.id.starts_with("bypass") && !p.id.starts_with("admin"))
                .collect::<Vec<_>>()
        };
        assert!(only(tshoot(
            G,
            &[10],
            &[],
            &rs,
            &[gold(GOLD)],
            name,
            5,
            0,
            &[(9, GOLD)]
        ))
        .is_empty());
        let more = only(tshoot(
            G,
            &[10],
            &[],
            &rs,
            &[gold(GOLD | REACTIONS)],
            name,
            5,
            0,
            &[(9, GOLD)],
        ));
        assert_eq!(more[0].fixes, vec![Fix::SetOverwrite(gold(GOLD))]);
        let gone = only(tshoot(G, &[10], &[], &rs, &[], name, 5, 0, &[(9, GOLD)]));
        assert_eq!(gone[0].id, "intended_9_10");
        assert_eq!(gone[0].fixes, vec![Fix::SetOverwrite(gold(GOLD))]);
        assert!(tshoot(G, &[12], &[], &roles(), &[], name, 5, 0, &[])[0]
            .id
            .starts_with("main_above_bot"));
        // Members write only where the main role has an allow: a lock needs the role to have writing.
        let mut quiet = roles();
        quiet[0].perms = VIEW_CHANNEL;
        let missing = |rs: &[RoleInfo], ow: &[Overwrite]| {
            let p = tshoot(G, &[11], &[], rs, ow, name, 5, 0, &[]);
            p.iter().any(|p| p.id == "main_missing_11")
        };
        assert!(missing(&quiet, &[o(11, false)]));
        // @everyone has it, which a lock takes too; or nobody writes anywhere: nothing to lock.
        assert!(!missing(&roles(), &[o(11, false)]) && !missing(&quiet, &[]));
        assert_eq!(kind_from("channel", None), None);
        assert_eq!(kind_from("c", Some(7)), Some(LockKind::Channel(7)));
        assert_eq!(kind_from("sc", None), Some(LockKind::Server));
        assert_eq!(kind_from("r", None), Some(LockKind::Role));
        assert_eq!(kind_from("s", None), Some(LockKind::All));
        assert_eq!(kind_from("b", None), Some(LockKind::Join(JoinLock::Ban)));
        assert_eq!(
            kind_from("kick", None),
            Some(LockKind::Join(JoinLock::Kick))
        );
    }

    /// Nobody may hold the main role yet (a setup that waits or failed), or @everyone may write
    /// beside it: a lock stops them all the same, and the unlock puts both back.
    #[test]
    fn a_lock_takes_writing_from_everyone_beside_the_main_roles() {
        let both = VIEW_CHANNEL | SEND_MESSAGES;
        let p = plan(&LockKind::Server, G, &[10], &roles(), 5, false);
        assert_eq!(p.snapshot.role_perms, [(G, both), (10, both)]);
        let now = [(G, VIEW_CHANNEL), (10, VIEW_CHANNEL)];
        let back = |role| Op::SetRolePerms { role, perms: both };
        assert_eq!(unlock_ops(&p.snapshot, &now), [back(G), back(10)]);
        // One channel: @everyone's part only where it writes there, since its deny reaches staff.
        let denied = |everyone| {
            let r = [role(G, everyone, 0), role(10, 0, 1)];
            let p = plan(&LockKind::Channel(7), G, &[10], &r, 5, false);
            p.snapshot.channel_denies
        };
        assert_eq!(denied(SEND_MESSAGES), [(7, 10), (7, G)]);
        assert_eq!(denied(VIEW_CHANNEL), [(7, 10)]);
        // A blind lock hides what @everyone sees by a channel's own allow.
        let mut p = plan(&LockKind::Blind, G, &[10], &roles(), 5, false);
        let open = [(7, G, VIEW_CHANNEL, 0), (8, G, VIEW_CHANNEL, 0)];
        let all = roles();
        let there = |overwrites| there(&[10], &all, &[], overwrites);
        hide_allowed(&mut p, Some(8), there(&open));
        assert_eq!(p.snapshot.channel_denies, [(7, G)]);
        // The verification channel has no allow of its own: it gets one for the lock.
        let shown = |overwrites: &[_], held: &[_]| {
            let mut p = plan(&LockKind::Blind, G, &[10], &roles(), 5, false);
            hide_allowed(
                &mut p,
                Some(8),
                There {
                    held,
                    overwrites,
                    ..there(&[])
                },
            );
            (
                p.snapshot.shown,
                p.snapshot.channel_denies,
                p.snapshot.prior,
            )
        };
        let door = vec![(8, G, VIEW_CHANNEL)];
        assert_eq!(shown(&[], &[]), (door.clone(), vec![(8, G)], vec![]));
        let own = (8, G, 0, SEND_MESSAGES);
        assert_eq!(shown(&[own], &[]), (door, vec![(8, G)], vec![own]));
        // Hidden on purpose, or held by another lock: left.
        assert!(shown(&[(8, G, 0, VIEW_CHANNEL)], &[]).1.is_empty());
        assert!(shown(&[], &[(8, G)]).1.is_empty());
    }

    /// Discord refuses to give a permission Brim does not have, so a lock leaves @everyone what
    /// Brim has only through it.
    #[test]
    fn a_lock_leaves_what_brim_could_not_give_back() {
        let all = VIEW_CHANNEL | SEND_MESSAGES | REACTIONS;
        let of = |own: u64, more: u64| {
            let r = [
                role(G, all | (1 << 13), 0),
                role(10, all, 1),
                role(20, own, 5),
                role(21, more, 1),
            ];
            let who = Who {
                main: &[10],
                staff: &[],
                brim: &[20, 21, 10],
            };
            let kind = LockKind::All;
            let p = super::plan(&kind, G, who, &r, false);
            let ops = ops(&p, &r);
            (p, ops)
        };
        let (p, ops) = of(SEND_MESSAGES, 0);
        assert_eq!(p.kept, REACTIONS | (1 << 13));
        assert_eq!(p.snapshot.role_perms.len(), 2, "{:?}", p.snapshot);
        for (role, _) in &p.snapshot.role_perms {
            let perms = ops.iter().find_map(|o| match o {
                Op::SetRolePerms { role: r, perms } if r == role => Some(*perms),
                _ => None,
            });
            assert_eq!(perms.unwrap() & all, VIEW_CHANNEL | REACTIONS, "{role}");
        }
        // The rest from a role of Brim's that the same lock strips does not count.
        assert_eq!(of(SEND_MESSAGES | REACTIONS, 1 << 13).0.kept, 1 << 13);
        assert_eq!(of(ADMIN, 0).0.kept, 0);
    }

    /// Staff who write only through @everyone keep writing, in one call with what a role lock takes
    /// from their role, and the unlock leaves the role as it was.
    #[test]
    fn staff_keep_writing_while_everyone_is_locked() {
        let both = VIEW_CHANNEL | SEND_MESSAGES;
        let r = [
            role(G, both | MENTION_EVERYONE, 0),
            role(10, both, 1),
            role(30, 1 << 2, 2),
            role(31, SEND_MESSAGES, 2),
            role(32, ADMIN, 2),
            brim(5),
        ];
        let who = Who {
            main: &[10],
            staff: &[30, 31, 32, 10],
            brim: &[999],
        };
        for (kind, want, given) in [
            (LockKind::Server, (1 << 2) | SEND_MESSAGES, SEND_MESSAGES),
            (LockKind::All, SEND_MESSAGES, SEND_MESSAGES),
            (LockKind::Blind, (1 << 2) | both, both),
        ] {
            let p = super::plan(&kind, G, who, &r, false);
            let mut now: Vec<(u64, u64)> = r.iter().map(|r| (r.id, r.perms)).collect();
            let run = |now: &mut Vec<(u64, u64)>, ops: &[Op]| {
                let mut touched = vec![];
                for o in ops {
                    if let Op::SetRolePerms { role, perms } = o {
                        assert!(!touched.contains(role), "two calls for {role}");
                        touched.push(*role);
                        now.iter_mut().find(|r| r.0 == *role).unwrap().1 = *perms;
                    }
                }
                touched
            };
            let order = run(&mut now, &ops(&p, &r));
            let at = |x| order.iter().position(|r| *r == x);
            assert!(at(30) < at(G), "{kind:?}: staff first");
            assert_eq!(now[2].1, want, "{kind:?}");
            assert!(p.snapshot.given.contains(&(30, given)), "{kind:?}");
            let back = unlock_ops(&p.snapshot, &now);
            run(&mut now, &back);
            let was: Vec<(u64, u64)> = r.iter().map(|r| (r.id, r.perms)).collect();
            assert_eq!(now, was, "{kind:?}");
        }
        // One channel: the staff role is allowed there what it had, first; its own deny stays, and
        // one another lock holds is left.
        let lock = |overwrites: &[_], held: &[_]| {
            let mut p = super::plan(&LockKind::Channel(7), G, who, &r, false);
            let there = There {
                held,
                ..there(&[10], &r, &[(30, 1 << 2)], overwrites)
            };
            lock_channel(&mut p, 7, there);
            let first = ops(&p, &r).remove(0);
            let shown = p.snapshot.shown_in(7, 30);
            let staff = Op::Overwrite {
                channel: 7,
                role: 30,
            };
            assert_eq!(first == staff, shown.is_some(), "staff first");
            (shown, p.snapshot.prior)
        };
        // Only what the lock takes there: they see the channel as before.
        assert_eq!(lock(&[], &[]), (Some(SEND_MESSAGES), vec![]));
        let own = (7, 30, REACTIONS, 0);
        assert_eq!(lock(&[own], &[]).1, [own]);
        assert_eq!(lock(&[(7, 30, 0, SEND_MESSAGES)], &[]).0, None);
        assert_eq!(lock(&[], &[(7, 30)]).0, None);
        // A read-only channel stays so for staff, by @everyone or by the main role they wear.
        assert_eq!(lock(&[(7, G, 0, SEND_MESSAGES)], &[]).0, None);
        assert_eq!(lock(&[(7, 10, 0, SEND_MESSAGES)], &[]).0, None);
    }

    #[test]
    fn mixed_lock_covers_what_the_settings_switch_on() {
        let prefs = LockdownPrefs {
            channels: true,
            roles: true,
            joins: false,
            pause_invites: true,
            voice: false,
        };
        let p = plan(&prefs.kind(), G, &[10], &roles(), 5, false);
        let ops = ops(&p, &roles());
        assert!(ops.contains(&Op::SetRolePerms {
            role: 10,
            perms: VIEW_CHANNEL
        }));
        assert!(ops
            .iter()
            .any(|o| matches!(o, Op::SetRolePerms { role: 11, .. })));
        assert!(!p.snapshot.join_lock);
        assert_eq!(
            LockKind::Mixed {
                channels: false,
                roles: false,
                joins: true
            }
            .covers()
            .2,
            Some(JoinLock::Ban)
        );
        let none = LockdownPrefs {
            channels: false,
            ..prefs
        };
        assert_eq!(
            LockdownPrefs {
                roles: false,
                ..none
            }
            .kind(),
            LockKind::Server
        );
    }

    #[test]
    fn mention_watch_and_panic() {
        let mut w = MentionWatch::default();
        assert!(!w.on_mentions(49, 0, 50, 30_000));
        assert!(w.on_mentions(1, 10_000, 50, 30_000));
        let mut w = MentionWatch::default();
        w.on_mentions(30, 0, 50, 30_000);
        assert!(!w.on_mentions(30, 40_000, 50, 30_000)); // old ones aged out

        // Server lockdown: one member, however many mentions, never locks alone.
        let mut l = MentionLock::default();
        assert!(!l.on_mentions(1, true, 500, 0, 50, 3_000));
        assert!(
            !l.on_mentions(2, true, 500, 1, 50, 3_000),
            "two members: 34 of 50"
        );
        assert!(
            l.on_mentions(3, true, 500, 2, 50, 3_000),
            "a third member: 51 of 50"
        );
        let mut l = MentionLock::default();
        assert!(!l.on_mentions(1, true, 17, 0, 50, 3_000));
        assert!(!l.on_mentions(1, true, 17, 4_000, 50, 3_000), "aged out");
        // A member who is free of the filter does not lift the cap of the others.
        let mut l = MentionLock::default();
        assert!(!l.on_mentions(1, true, 10, 0, 10, 60_000));
        assert!(!l.on_mentions(2, false, 1, 1, 10, 60_000), "4 and 1 of 10");
        // Not punished by the mentions filter: counted in full, as before.
        assert!(MentionLock::default().on_mentions(1, false, 50, 0, 50, 3_000));
        assert_eq!(
            [1, 2, 3, 4, 5, 50, 1000].map(MentionLock::share),
            [1, 1, 1, 1, 2, 17, 334]
        );

        let mut p = Panic::default();
        assert!(!p.on_raider_trigger(0, 3, 10_000, 600_000));
        assert!(!p.on_raider_trigger(1000, 3, 10_000, 600_000));
        assert!(p.on_raider_trigger(2000, 3, 10_000, 600_000));
        assert!(p.active(5000) && !p.active(700_000));
    }

    /// The standard set and the lock check use one rule (2026-12-08): every channel the standard
    /// set opens passes the check with no line, members write there by their role (also in a
    /// category and in a voice channel's chat), and a lock that takes Send from the role stops them.
    #[test]
    fn the_standard_set_passes_the_lock_check_and_members_still_write() {
        use brim_antinuke::{
            reach::perms_in,
            security::{standard_access, Standard},
            ChannelImg, OverwriteImg, RoleImg, CATEGORY,
        };
        let chan = |id, kind| ChannelImg {
            more: Default::default(),
            id,
            name: format!("c{id}"),
            kind,
            parent: None,
            position: 0,
            topic: None,
            nsfw: false,
            overwrites: vec![],
        };
        let mut chans = vec![chan(20, CATEGORY), chan(21, 0), chan(22, 2)];
        let s = Standard {
            guild: G,
            main_roles: &[10],
            bot_roles: &[],
            known: &[],
            skip: &[],
            seen: true,
            brims: &[],
            members: &[],
            onboarding: &[],
        };
        for (c, o) in standard_access(&chans, &s) {
            let ch = chans.iter_mut().find(|x| x.id == c).unwrap();
            ch.overwrites.retain(|x| x.target != o.target);
            ch.overwrites.push(o);
        }
        let ow: Vec<Overwrite> = chans
            .iter()
            .flat_map(|c| {
                c.overwrites.iter().map(|o| Overwrite {
                    channel: c.id,
                    role: o.target,
                    allow: o.allow,
                    deny: o.deny,
                    member: !o.is_role,
                })
            })
            .collect();
        let name = |c: u64| format!("#c{c}");
        let rs = vec![role(G, 0, 0), role(10, VIEW_CHANNEL | SEND_MESSAGES, 1)];
        assert_eq!(tshoot(G, &[10], &[], &rs, &ow, name, 5, 0, &[]), vec![]);
        let img = |perms| {
            vec![
                RoleImg {
                    more: Default::default(),
                    id: G,
                    name: "@everyone".into(),
                    color: 0,
                    permissions: 0,
                    position: 0,
                    hoist: false,
                    mentionable: false,
                    managed: false,
                    bot: false,
                },
                RoleImg {
                    more: Default::default(),
                    id: 10,
                    name: "Member".into(),
                    color: 0,
                    permissions: perms,
                    position: 1,
                    hoist: false,
                    mentionable: false,
                    managed: false,
                    bot: false,
                },
            ]
        };
        let open = img(VIEW_CHANNEL | SEND_MESSAGES);
        let locked = img(VIEW_CHANNEL);
        for c in &chans {
            assert_ne!(
                perms_in(c, &open, G, &[10], None) & SEND_MESSAGES,
                0,
                "{}",
                c.id
            );
            assert_eq!(
                perms_in(c, &open, G, &[], None) & VIEW_CHANNEL,
                0,
                "{}",
                c.id
            );
            assert_eq!(
                perms_in(c, &locked, G, &[10], None) & SEND_MESSAGES,
                0,
                "{}",
                c.id
            );
        }
        // A read-only channel (@everyone denies Send) stays read-only: the set adds no Send.
        let mut ro = chan(23, 0);
        ro.overwrites.push(OverwriteImg {
            target: G,
            is_role: true,
            allow: 0,
            deny: SEND_MESSAGES,
        });
        for (_, o) in standard_access(std::slice::from_ref(&ro), &s) {
            ro.overwrites.retain(|x| x.target != o.target);
            ro.overwrites.push(o);
        }
        assert_eq!(perms_in(&ro, &open, G, &[10], None) & SEND_MESSAGES, 0);
    }

    /// A main role's Send allow where @everyone denies Send is how members write there: Fix clears
    /// the deny too when @everyone cannot see the channel, and only reports when it can.
    #[test]
    fn a_member_allow_over_an_everyone_deny_keeps_members_writing() {
        let o = |channel, role, allow, deny| Overwrite {
            channel,
            role,
            allow,
            deny,
            member: false,
        };
        let ow = [
            o(7, G, 0, VIEW_CHANNEL | SEND_MESSAGES),
            o(7, 10, VIEW_CHANNEL | SEND_MESSAGES, 0),
            o(8, G, 0, SEND_MESSAGES),
            o(8, 10, SEND_MESSAGES, 0),
        ];
        let name = |c: u64| format!("#c{c}");
        let p = tshoot(G, &[10], &[], &roles(), &ow, name, 5, 0, &[]);
        let hidden = p.iter().find(|p| p.id == "overwrite_7_0_10").unwrap();
        assert_eq!(
            hidden.fixes,
            vec![
                Fix::SetOverwrite(o(7, G, 0, VIEW_CHANNEL)),
                Fix::SetOverwrite(o(7, 10, VIEW_CHANNEL, 0)),
            ]
        );
        let seen = p.iter().find(|p| p.id == "overwrite_8_0_10").unwrap();
        assert!(seen.fixes.is_empty());
    }

    /// Staff who see and write through the main role: one change of their role is enough, unless
    /// its server-wide View would open a channel that they did not see.
    #[test]
    fn staff_keep_what_they_had_through_the_main_role() {
        let r = [
            role(G, 0, 0),
            role(10, VIEW_CHANNEL | SEND_MESSAGES, 1),
            role(30, 0, 2),
        ];
        let who = Who {
            main: &[10],
            staff: &[30],
            brim: &[999],
        };
        let r = [&r[..], &[brim(5)]].concat();
        let blind = |channels: &[u64], ows: &[(u64, u64, u64, u64)]| {
            let mut p = super::plan(&LockKind::Blind, G, who, &r, false);
            let there = There {
                channels,
                overwrites: ows,
                ..there(&[10], &r, &[(30, 0)], &[])
            };
            hide_allowed(&mut p, None, there);
            (p.snapshot.given, p.snapshot.shown)
        };
        let both = VIEW_CHANNEL | SEND_MESSAGES;
        assert_eq!(blind(&[7, 8], &[]), (vec![(30, both)], vec![]));
        // 8 is hidden from members: a server-wide View would show it to staff without the main role.
        let hidden = [(8, 10, 0, VIEW_CHANNEL)];
        assert_eq!(
            blind(&[7, 8], &hidden),
            (vec![(30, SEND_MESSAGES)], vec![(7, 30, both)])
        );
    }

    /// A new lock takes from the rest of a refused unlock only what it changes itself.
    #[test]
    fn a_new_lock_takes_over_the_rest_of_a_refused_unlock() {
        let left = |kind| Snapshot {
            kind: Some(kind),
            role_perms: vec![(10, SEND_MESSAGES | 6), (11, 4)],
            masks: vec![(10, SILENCE | DANGEROUS), (11, DANGEROUS)],
            channel_denies: vec![(7, 10), (8, 10)],
            prior: vec![(8, 10, VIEW_CHANNEL, 0)],
            tries: 1,
            ..Default::default()
        };
        let new = || Snapshot {
            kind: Some(LockKind::Server),
            role_perms: vec![(10, SEND_MESSAGES)],
            masks: vec![(10, SILENCE)],
            channel_denies: vec![(7, 10)],
            ..Default::default()
        };
        let (mut n, mut l) = (new(), left(LockKind::All));
        n.take_over(&mut l);
        assert_eq!(n, new());
        assert_eq!(l.masks, [(10, DANGEROUS & !SILENCE), (11, DANGEROUS)]);
        assert_eq!(l.channel_denies, [(8, 10)]);
        assert_eq!(l.unlocked_role(10, 0), 6);
        // The same kind has the same place in the database: all of it moves.
        let (mut n, mut l) = (new(), left(LockKind::Server));
        n.take_over(&mut l);
        assert!(l.is_empty() && !n.is_left());
        assert_eq!(n.unlocked_role(10, 0), SEND_MESSAGES | 6);
        assert_eq!(n.unlocked_role(11, 0), 4);
        assert_eq!(n.channel_denies, [(7, 10), (8, 10)]);
        assert_eq!(n.prior, [(8, 10, VIEW_CHANNEL, 0)]);
    }

    /// A lock saved by the version before (no `masks`, no `denied`) is held and undone as it was
    /// made.
    #[test]
    fn a_lock_saved_before_masks_is_undone_whole() {
        let old: Snapshot = serde_json::from_value(serde_json::json!({
            "kind": "Blind", "role_perms": [[10, 3072]], "channel_denies": [[7, 10]],
            "prior": [[7, 10, 1024, 0]], "join_lock": false, "invites_paused": false
        }))
        .unwrap();
        assert_eq!(old.unlocked_role(10, 1), 3073);
        assert_eq!(held_role(std::slice::from_ref(&old), 10), Some(0));
        let hid = Some((0, SILENCE | VIEW_CHANNEL));
        assert_eq!(held_overwrite(&[old], 7, 10), hid);
    }

    /// A blind lock hides a channel that lets a main role in by its own allow, and the unlock
    /// data holds the overwrite exactly as it was. Other roles and channels without the allow
    /// are left alone.
    #[test]
    fn blind_lock_hides_channels_a_main_role_is_allowed_in() {
        let mut p = plan(&LockKind::Blind, G, &[10], &roles(), 5, false);
        let ow = [
            (7, 10, VIEW_CHANNEL | (1 << 16), 0),
            (8, 10, 1 << 16, 0),
            (9, 11, VIEW_CHANNEL, 0),
            (7, 10, VIEW_CHANNEL, 0),
        ];
        let hidden = VIEW_CHANNEL | SILENCE;
        let all = roles();
        hide_allowed(&mut p, None, there(&[10], &all, &[], &ow));
        assert_eq!(p.snapshot.denied, [(7, 10, hidden)]);
        assert_eq!(p.snapshot.channel_denies, [(7, 10)]);
        assert_eq!(p.snapshot.prior, [(7, 10, VIEW_CHANNEL | (1 << 16), 0)]);
        // Without a main role, @everyone's own allow counts.
        let mut q = plan(&LockKind::Blind, G, &[], &roles(), 5, false);
        hide_allowed(
            &mut q,
            None,
            there(&[], &all, &[], &[(7, G, VIEW_CHANNEL, 0)]),
        );
        assert_eq!(q.snapshot.channel_denies, [(7, G)]);
        // Staff keep the channel: their role is allowed in with what they may do of the lock's
        // part. A staff role kept out by its own overwrite, or a main role, gets nothing.
        let mut s = plan(&LockKind::Blind, G, &[10], &roles(), 5, false);
        let ow = [(7, 10, VIEW_CHANNEL, 0), (7, 13, 0, VIEW_CHANNEL)];
        let staff = [(12, 1 << 11), (13, 0), (10, 0)];
        hide_allowed(&mut s, None, there(&[10], &all, &staff, &ow));
        assert_eq!(s.snapshot.shown, [(7, 12, VIEW_CHANNEL | (1 << 11))]);
        assert_eq!(s.snapshot.channel_denies, [(7, 10), (7, 12)]);
        // No prior for the staff role: the unlock deletes the overwrite it made.
        assert_eq!(s.snapshot.prior, [(7, 10, VIEW_CHANNEL, 0)]);
    }
}
