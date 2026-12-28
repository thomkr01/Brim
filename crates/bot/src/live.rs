//! Brim's own copy of each server's roles and channels, kept up to date by the gateway events, so a
//! check or a lock does not wait for a read. Discord allows only 10 reads of the channel list in a
//! minute, and a raid uses those up.
//!
//! The gateway loop calls [`observe`] in the order of the events, before each event's own task
//! starts. A permission write of Brim itself counts from Discord's answer on, until its event is
//! there ([`put_overwrite`], [`drop_overwrite`]). While Discord's events do not come in
//! ([`gap::behind`]), the copy is only the second choice.
use crate::{app::App, gap, hierarchy::GuildInfo};
use anyhow::Result;
use std::{
    collections::HashMap,
    future::Future,
    sync::{
        atomic::{AtomicU64, Ordering::Relaxed},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};
use twilight_gateway::{Event, ShardId};
use twilight_http::request::AuditLogReason;
use twilight_model::{
    channel::{
        permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
        Channel, ChannelType,
    },
    gateway::payload::incoming::GuildCreate,
    guild::{Permissions, Role},
    http::permission_overwrite as http_model,
    id::{
        marker::{ChannelMarker, GenericMarker, GuildMarker, RoleMarker, UserMarker},
        Id,
    },
};

/// The longest a check waits for Discord when there is a copy to go on with.
const PATIENCE: Duration = Duration::from_secs(3);
/// How long the event of a channel that was made a moment ago may take.
const ON_ITS_WAY: Duration = Duration::from_secs(2);
/// How long Brim's own write counts without its event. The event says it all once it is there.
const OWN_FOR: Duration = Duration::from_secs(5);
/// The wait before a server that has no copy is read again.
const AGAIN: Duration = Duration::from_secs(60);
/// The name Discord gives a channel that Brim may not see.
const HIDDEN: &str = "___hidden___";

/// The servers Brim is in.
#[derive(Default)]
pub(crate) struct Servers(Mutex<HashMap<Id<GuildMarker>, Slot>>);

#[derive(Default)]
struct Slot {
    /// Goes up with every change, so that a read that crossed one is not kept.
    changes: u64,
    copy: Option<Copy>,
}

struct Copy {
    owner: Id<UserMarker>,
    roles: HashMap<Id<RoleMarker>, Role>,
    channels: HashMap<Id<ChannelMarker>, Room>,
    /// The overwrites that each deleted role had, oldest first: Discord takes them away with the role.
    gone: Vec<(Id<RoleMarker>, Vec<Had>)>,
    /// Brim's own roles; none when they did not come with the server.
    mine: Option<Vec<Id<RoleMarker>>>,
    /// Made from the rest at the first question after a change.
    info: Option<Arc<GuildInfo>>,
}

/// (channel, allow, deny) of one role.
pub(crate) type Had = (u64, u64, u64);

/// So many deleted roles are kept: twice what a server can hold.
const GONE: usize = 500;

/// What Brim keeps of a channel: a full one takes many times the memory.
struct Room {
    name: Box<str>,
    kind: ChannelType,
    parent: Option<Id<ChannelMarker>>,
    position: Option<i32>,
    nsfw: Option<bool>,
    /// As the last event said.
    overwrites: Vec<PermissionOverwrite>,
    /// Brim's own writes that no event has shown yet, oldest first.
    own: Vec<Own>,
    /// Discord sent a stand-in, because Brim may not see the channel. A read leaves it out.
    hidden: bool,
}

/// One permission write of Brim. Its event can come before Discord's answer and after it, and
/// older events of the channel can come after both.
struct Own {
    call: u64,
    id: Id<GenericMarker>,
    /// None: taken off.
    new: Option<PermissionOverwrite>,
    begun: Instant,
    answered: Option<Instant>,
}

impl Own {
    fn counts(&self) -> bool {
        self.answered.is_some_and(|at| at.elapsed() < OWN_FOR)
    }

    /// It can still count: a call that was dropped halfway never gets its answer.
    fn waits(&self) -> bool {
        self.counts() || self.answered.is_none() && self.begun.elapsed() < AGAIN
    }
}

impl Room {
    /// The overwrites with Brim's own writes on top.
    fn now(&self) -> Vec<PermissionOverwrite> {
        let mut all = self.overwrites.clone();
        for own in self.own.iter().filter(|o| o.counts()) {
            all.retain(|o| o.id != own.id);
            all.extend(own.new);
        }
        all
    }

    /// Its overwrites in one order, to compare channels.
    fn sorted(&self) -> Vec<(u64, u64, u64)> {
        let all = self.now();
        let mut all: Vec<_> = all
            .iter()
            .map(|o| (o.id.get(), o.allow.bits(), o.deny.bits()))
            .collect();
        all.sort_unstable();
        all
    }

    /// An event brought the channel as `new`: Brim's writes that it shows are done, with the ones
    /// before them.
    fn next(self, mut new: Room) -> Room {
        new.own = self.own;
        for i in (0..new.own.len()).rev() {
            let Some(own) = new.own.get(i) else { continue };
            let id = own.id;
            if new.overwrites.iter().find(|o| o.id == id) == own.new.as_ref() {
                let mut at = 0;
                new.own.retain(|o| {
                    at += 1;
                    at > i + 1 || o.id != id
                });
            }
        }
        new
    }

    fn of(c: &Channel) -> Self {
        let overwrites = c.permission_overwrites.clone().unwrap_or_default();
        Self {
            // The stand-in has one overwrite, so a channel with this name is not taken for one.
            hidden: c.name.as_deref() == Some(HIDDEN)
                && matches!(&overwrites[..], [o] if o.deny == Permissions::VIEW_CHANNEL
                    && o.allow.is_empty() && c.guild_id.is_none_or(|g| g.cast() == o.id)),
            name: c.name.as_deref().unwrap_or_default().into(),
            kind: c.kind,
            parent: c.parent_id,
            position: c.position,
            nsfw: c.nsfw,
            overwrites,
            own: vec![],
        }
    }

    fn channel(&self, gid: Id<GuildMarker>, id: Id<ChannelMarker>) -> Channel {
        Channel {
            id,
            kind: self.kind,
            guild_id: Some(gid),
            name: Some(self.name.to_string()),
            parent_id: self.parent,
            position: self.position,
            nsfw: self.nsfw,
            permission_overwrites: Some(self.now()),
            application_id: None,
            applied_tags: None,
            available_tags: None,
            bitrate: None,
            default_auto_archive_duration: None,
            default_forum_layout: None,
            default_reaction_emoji: None,
            default_sort_order: None,
            default_thread_rate_limit_per_user: None,
            flags: None,
            icon: None,
            invitable: None,
            last_message_id: None,
            last_pin_timestamp: None,
            managed: None,
            member: None,
            member_count: None,
            message_count: None,
            newly_created: None,
            owner_id: None,
            rate_limit_per_user: None,
            recipients: None,
            rtc_region: None,
            thread_metadata: None,
            topic: None,
            total_message_sent: None,
            user_limit: None,
            video_quality_mode: None,
        }
    }
}

impl Copy {
    fn new(
        owner: Id<UserMarker>,
        roles: &[Role],
        channels: &[Channel],
        mine: Option<Vec<Id<RoleMarker>>>,
    ) -> Self {
        Self {
            owner,
            roles: roles.iter().map(|r| (r.id, r.clone())).collect(),
            channels: channels.iter().map(|c| (c.id, Room::of(c))).collect(),
            gone: vec![],
            mine,
            info: None,
        }
    }

    /// Takes over what deleted roles had: nothing new says it.
    fn keep_gone(&mut self, old: &mut Copy) {
        self.gone = std::mem::take(&mut old.gone);
    }

    /// The overwrites of `role` now.
    fn of_role(&self, role: Id<RoleMarker>) -> Vec<Had> {
        let of = |(id, room): (&Id<ChannelMarker>, &Room)| {
            let o = room.now().into_iter().find(|o| o.id == role.cast())?;
            Some((id.get(), o.allow.bits(), o.deny.bits()))
        };
        self.channels.iter().filter_map(of).collect()
    }

    fn channels(&self, gid: Id<GuildMarker>) -> Vec<Channel> {
        let all = self.channels.iter().filter(|(_, r)| !r.hidden);
        all.map(|(id, r)| r.channel(gid, *id)).collect()
    }

    fn info(&mut self, gid: Id<GuildMarker>) -> Option<Arc<GuildInfo>> {
        if self.info.is_none() {
            let mine = self.mine.as_ref()?;
            let roles = self.roles.values().cloned().collect();
            let info = GuildInfo::of(gid, self.owner, roles, &self.channels(gid), mine);
            self.info = Some(Arc::new(info));
        }
        self.info.clone()
    }
}

impl Servers {
    /// Changes the copy of a server, if there is one.
    fn change(&self, gid: Id<GuildMarker>, f: impl FnOnce(&mut Copy)) {
        let mut all = self.0.lock().unwrap();
        let slot = all.entry(gid).or_default();
        slot.changes += 1;
        if let Some(c) = &mut slot.copy {
            f(c);
            c.info = None;
        }
    }

    fn put(&self, gid: Id<GuildMarker>, mut copy: Option<Copy>) {
        let mut all = self.0.lock().unwrap();
        let slot = all.entry(gid).or_default();
        slot.changes += 1;
        if let (Some(new), Some(old)) = (&mut copy, &mut slot.copy) {
            new.keep_gone(old);
        }
        slot.copy = copy;
    }

    fn info(&self, gid: Id<GuildMarker>) -> Option<Arc<GuildInfo>> {
        self.0
            .lock()
            .unwrap()
            .get_mut(&gid)?
            .copy
            .as_mut()?
            .info(gid)
    }

    /// The channels of the copy, when it has all of `need`.
    fn channels(&self, gid: Id<GuildMarker>, need: &[u64]) -> Option<Vec<Channel>> {
        let all = self.0.lock().unwrap();
        let copy = all.get(&gid)?.copy.as_ref()?;
        let has = |c: &u64| Id::new_checked(*c).is_some_and(|c| copy.channels.contains_key(&c));
        need.iter().all(has).then(|| copy.channels(gid))
    }

    /// The overwrites that a deleted role had at its end. None when Brim did not see it.
    pub(crate) fn had(&self, gid: Id<GuildMarker>, role: u64) -> Option<Vec<Had>> {
        let all = self.0.lock().unwrap();
        let copy = all.get(&gid)?.copy.as_ref()?;
        let role = Id::new_checked(role)?;
        let gone = copy.gone.iter().rfind(|g| g.0 == role);
        // Its event can still be on its way.
        let there = || copy.roles.contains_key(&role).then(|| copy.of_role(role));
        gone.map(|g| g.1.clone()).or_else(there)
    }

    fn has(&self, gid: Id<GuildMarker>) -> bool {
        (self.0.lock().unwrap().get(&gid)).is_some_and(|s| s.copy.is_some())
    }
}

/// One event in gateway order. For a changed role it answers with the server as it was before.
pub(crate) fn observe(app: &Arc<App>, ev: &Event) -> Option<Arc<GuildInfo>> {
    let all = &app.live;
    match ev {
        Event::GuildCreate(g) => {
            if let GuildCreate::Available(g) = &**g {
                let me = g.members.iter().find(|m| m.user.id == app.me);
                let mine = me.map(|m| m.roles.clone());
                let whole = mine.is_some();
                // What was read in an earlier gap is older than this.
                app.forget_info(g.id);
                all.put(
                    g.id,
                    Some(Copy::new(g.owner_id, &g.roles, &g.channels, mine)),
                );
                if !whole {
                    crate::stop::spawn(renew(app.clone(), g.id));
                }
            }
        }
        // One that is only not available keeps its copy: it is the second choice until it is back.
        Event::GuildDelete(g) if g.unavailable != Some(true) => {
            all.0.lock().unwrap().remove(&g.id);
        }
        Event::Ready(r) => {
            // A server that removed Brim while it was not connected.
            let gone = |g: &Id<GuildMarker>| {
                crate::welcome::on_shard(g.get(), Some(r.shard.unwrap_or(ShardId::ONE)))
                    && !r.guilds.iter().any(|s| s.id == *g)
            };
            all.0.lock().unwrap().retain(|g, _| !gone(g));
        }
        Event::GuildUpdate(g) => all.change(g.id, |c| {
            c.owner = g.owner_id;
            c.roles = g.roles.iter().map(|r| (r.id, r.clone())).collect();
        }),
        Event::RoleCreate(r) => all.change(r.guild_id, |c| {
            c.roles.insert(r.role.id, r.role.clone());
        }),
        Event::RoleUpdate(r) => {
            let was = all.info(r.guild_id);
            all.change(r.guild_id, |c| {
                c.roles.insert(r.role.id, r.role.clone());
            });
            return was;
        }
        Event::RoleDelete(r) => all.change(r.guild_id, |c| {
            if c.roles.remove(&r.role_id).is_some() {
                c.gone.push((r.role_id, c.of_role(r.role_id)));
                let old = c.gone.len().saturating_sub(GONE);
                c.gone.drain(..old);
            }
            if let Some(mine) = &mut c.mine {
                mine.retain(|m| *m != r.role_id);
            }
            for room in c.channels.values_mut() {
                room.overwrites.retain(|o| o.id != r.role_id.cast());
                room.own.retain(|o| o.id != r.role_id.cast());
            }
        }),
        Event::ChannelCreate(c) => saw(all, &c.0),
        Event::ChannelUpdate(c) => saw(all, &c.0),
        Event::ChannelDelete(c) => {
            if let Some(gid) = c.guild_id {
                all.change(gid, |copy| {
                    copy.channels.remove(&c.id);
                    for room in copy.channels.values_mut() {
                        room.parent = room.parent.filter(|p| *p != c.id);
                    }
                });
            }
        }
        Event::MemberUpdate(m) if m.user.id == app.me => {
            all.change(m.guild_id, |c| c.mine = Some(m.roles.clone()));
        }
        _ => {}
    }
    None
}

fn saw(all: &Servers, c: &Channel) {
    if let Some(gid) = c.guild_id {
        all.change(gid, |copy| {
            let new = match copy.channels.remove(&c.id) {
                Some(old) => old.next(Room::of(c)),
                None => Room::of(c),
            };
            copy.channels.insert(c.id, new);
        });
    }
}

/// An event that could not be read: when it is about a role, a channel or a whole server, the copy
/// of that server misses a change. It goes, and Discord is asked for a new one.
pub(crate) fn unread(app: &Arc<App>, event: &str) {
    #[derive(serde::Deserialize)]
    struct Frame {
        t: Option<String>,
        d: Data,
    }
    #[derive(serde::Deserialize)]
    struct Data {
        id: Option<Id<GenericMarker>>,
        guild_id: Option<Id<GuildMarker>>,
    }
    let Ok(f) = serde_json::from_str::<Frame>(event) else {
        return;
    };
    let gid = match f.t.as_deref() {
        Some("GUILD_CREATE" | "GUILD_UPDATE") => f.d.id.map(Id::cast),
        Some(
            "GUILD_ROLE_CREATE" | "GUILD_ROLE_UPDATE" | "GUILD_ROLE_DELETE" | "CHANNEL_CREATE"
            | "CHANNEL_UPDATE" | "CHANNEL_DELETE",
        ) => f.d.guild_id,
        _ => None,
    };
    if let Some(gid) = gid {
        app.live.put(gid, None);
        crate::stop::spawn(renew(app.clone(), gid));
    }
}

/// Reads the server and puts it in place of the copy. Tries again while there is none.
async fn renew(app: Arc<App>, gid: Id<GuildMarker>) {
    while let Err(e) = put_new(&app, gid).await {
        tracing::warn!(?e, %gid, "reading a server for Brim's copy failed");
        if app.live.info(gid).is_some() {
            return;
        }
        tokio::time::sleep(AGAIN).await;
    }
}

/// [`renew`] for somebody who waits for it, so only while Discord answers soon. False when it did
/// not.
pub(crate) async fn renew_now(app: &App, gid: Id<GuildMarker>) -> bool {
    or_old(async { put_new(app, gid).await.map(|()| true) }, false).await
}

async fn put_new(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    let changes = || {
        let all = app.live.0.lock().unwrap();
        all.get(&gid).map(|s| s.changes)
    };
    // An event during the read may be newer than the answer: then it reads again.
    for _ in 0..3 {
        // No slot: Brim is not in the server, or left it meanwhile.
        let Some(before) = changes() else {
            return Ok(());
        };
        let copy = read(app, gid).await?;
        let mut all = app.live.0.lock().unwrap();
        let Some(slot) = all.get_mut(&gid) else {
            return Ok(());
        };
        if slot.changes == before {
            let mut copy = copy;
            if let Some(old) = &mut slot.copy {
                copy.keep_gone(old);
            }
            slot.copy = Some(copy);
            return Ok(());
        }
    }
    anyhow::bail!("the server changed during each read")
}

async fn read(app: &App, gid: Id<GuildMarker>) -> Result<Copy> {
    let owner = app.http.guild(gid).await?.model().await?.owner_id;
    let roles = app.http.roles(gid).await?.models().await?;
    let channels = app.http.guild_channels(gid).await?.models().await?;
    let me = app.http.guild_member(gid, app.me).await?.model().await?;
    Ok(Copy::new(owner, &roles, &channels, Some(me.roles)))
}

/// The server from the copy; from `read` when there is none or when Discord's events do not come in.
pub(crate) async fn info(
    app: &App,
    gid: Id<GuildMarker>,
    read: impl Future<Output = Result<Arc<GuildInfo>>>,
) -> Result<Arc<GuildInfo>> {
    match app.live.info(gid) {
        None => read.await,
        Some(i) if !gap::behind(gid) => Ok(i),
        Some(old) => Ok(or_old(read, old).await),
    }
}

/// Whether Brim's own roles hold all of `perms` in the server. False when that is not known.
pub(crate) fn may(app: &App, gid: Id<GuildMarker>, perms: Permissions) -> bool {
    let all = app.live.0.lock().unwrap();
    let Some(c) = all.get(&gid).and_then(|s| s.copy.as_ref()) else {
        return false;
    };
    let mine = c.mine.iter().flatten().copied().chain([gid.cast()]);
    let has = mine
        .filter_map(|r| c.roles.get(&r))
        .fold(Permissions::empty(), |a, r| a | r.permissions);
    has.contains(Permissions::ADMINISTRATOR) || has.contains(perms)
}

/// Every channel but threads, as `GET /guilds/{id}/channels` lists them, with what a [`Room`]
/// keeps. At once from the copy. `need`: channels that were made a moment ago, so their events may
/// still be on their way.
pub(crate) async fn channels(
    app: &App,
    gid: Id<GuildMarker>,
    need: &[u64],
) -> Result<Vec<Channel>> {
    let read = async { anyhow::Ok(app.http.guild_channels(gid).await?.models().await?) };
    let until = tokio::time::Instant::now() + ON_ITS_WAY;
    loop {
        let lost = gap::behind(gid);
        match app.live.channels(gid, need) {
            Some(all) if !lost => return Ok(all),
            Some(old) => return Ok(or_old(read, old).await),
            None if lost || !app.live.has(gid) || tokio::time::Instant::now() >= until => {
                return read.await
            }
            None => tokio::time::sleep(Duration::from_millis(50)).await,
        }
    }
}

/// Discord's answer when it comes soon, else `old`: an old list is better than an open server.
async fn or_old<T>(read: impl Future<Output = Result<T>>, old: T) -> T {
    let soon = twilight_http_ratelimiting::pace::hand_back(PATIENCE, read);
    match tokio::time::timeout(PATIENCE, soon).await {
        Ok(Ok(new)) => new,
        Ok(Err(e)) => {
            tracing::warn!(?e, "reading a server failed, going on with Brim's copy");
            old
        }
        Err(_) => {
            tracing::warn!("reading a server took too long, going on with Brim's copy");
            old
        }
    }
}

impl Servers {
    /// Brim is about to write the overwrite of `id` in a channel. In a category, the channels that
    /// have its overwrites get the change with it.
    fn begin(
        &self,
        gid: Id<GuildMarker>,
        channel: Id<ChannelMarker>,
        id: Id<GenericMarker>,
        new: Option<PermissionOverwrite>,
    ) -> u64 {
        static CALL: AtomicU64 = AtomicU64::new(0);
        let call = CALL.fetch_add(1, Relaxed);
        self.change(gid, |c| {
            let Some(room) = c.channels.get(&channel) else {
                return;
            };
            let same = room.sorted();
            for (at, room) in &mut c.channels {
                if *at == channel || room.parent == Some(channel) && room.sorted() == same {
                    room.own.retain(Own::waits);
                    room.own.push(Own {
                        call,
                        id,
                        new,
                        begun: Instant::now(),
                        answered: None,
                    });
                }
            }
        });
        call
    }

    /// Discord's answer to that write.
    fn answered(&self, gid: Id<GuildMarker>, call: u64, done: bool) {
        self.change(gid, |c| {
            for room in c.channels.values_mut() {
                match room.own.iter().position(|o| o.call == call) {
                    Some(i) if done => room.own[i].answered = Some(Instant::now()),
                    Some(i) => drop(room.own.remove(i)),
                    None => {}
                }
            }
        });
    }
}

/// Puts a permission overwrite on a channel. The one place of the bot that does.
pub(crate) async fn put_overwrite(
    app: &App,
    gid: Id<GuildMarker>,
    channel: Id<ChannelMarker>,
    o: &http_model::PermissionOverwrite,
    reason: Option<&str>,
) -> Result<(), twilight_http::Error> {
    let new = PermissionOverwrite {
        id: o.id,
        kind: match o.kind {
            http_model::PermissionOverwriteType::Member => PermissionOverwriteType::Member,
            _ => PermissionOverwriteType::Role,
        },
        allow: o.allow.unwrap_or(Permissions::empty()),
        deny: o.deny.unwrap_or(Permissions::empty()),
    };
    let own = app.live.begin(gid, channel, o.id, Some(new));
    let call = app.http.update_channel_permission(channel, o);
    let answer = match reason {
        Some(r) => call.reason(r).await,
        None => call.await,
    };
    app.live.answered(gid, own, answer.is_ok());
    answer.map(drop)
}

/// Whose overwrite [`drop_overwrite`] takes off.
pub(crate) enum Of {
    Role(Id<RoleMarker>),
    Member(Id<UserMarker>),
}

/// Takes a permission overwrite off a channel. The one place of the bot that does.
pub(crate) async fn drop_overwrite(
    app: &App,
    gid: Id<GuildMarker>,
    channel: Id<ChannelMarker>,
    of: Of,
    reason: Option<&str>,
) -> Result<(), twilight_http::Error> {
    let call = app.http.delete_channel_permission(channel);
    let (call, id): (_, Id<GenericMarker>) = match of {
        Of::Role(r) => (call.role(r), r.cast()),
        Of::Member(m) => (call.member(m), m.cast()),
    };
    let own = app.live.begin(gid, channel, id, None);
    let answer = match reason {
        Some(r) => call.reason(r).await,
        None => call.await,
    };
    app.live.answered(gid, own, answer.is_ok());
    answer.map(drop)
}

/// Tests: a copy of a server where Brim's role holds `perms`.
#[cfg(test)]
pub(crate) fn seed(app: &App, gid: Id<GuildMarker>, perms: Permissions) {
    let role = |id: u64, p: Permissions| -> Role {
        serde_json::from_value(serde_json::json!({
            "id": id.to_string(), "name": "r", "color": 0, "hoist": false, "managed": false,
            "colors": {"primary_color": 0, "secondary_color": null, "tertiary_color": null},
            "mentionable": false, "flags": 0, "position": 1,
            "permissions": p.bits().to_string(),
        }))
        .unwrap()
    };
    let roles = [role(gid.get(), Permissions::empty()), role(520, perms)];
    let copy = Copy::new(Id::new(1), &roles, &[], Some(vec![Id::new(520)]));
    app.live.put(gid, Some(copy));
}

#[cfg(test)]
mod tests;
