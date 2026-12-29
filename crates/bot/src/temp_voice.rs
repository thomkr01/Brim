//! Temporary voice channels: a member who joins a "Join to create" channel gets a private voice
//! channel of their own and is moved into it. The member owns it, Brim does every change, and the
//! channel goes one minute after the last person left. The owner's panel is in `temp_voice_panel`.
//! One lock per server makes the channels one after the other, so a burst of joins is safe; the
//! records are in `brim_core::temp_voice`.
use anyhow::Result;
use brim_core::{
    jobs, permits, stats,
    temp_voice::{self as store, CLAIM_JOB, COOLDOWN_SECS, EMPTY_SECS, END_JOB},
};
use brim_logging::{embed::Log, LogKind};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use twilight_http::request::AuditLogReason;
use twilight_model::{
    channel::{
        permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
        ChannelType,
    },
    guild::Permissions,
    id::{
        marker::{ChannelMarker, GuildMarker, UserMarker},
        Id,
    },
    voice::VoiceState,
};

use crate::{app::App, automod::now_ms, events::send_log, http_err};

const VIEW: Permissions = Permissions::VIEW_CHANNEL;
const CONNECT: Permissions = Permissions::CONNECT;
/// What a member in the channel is given (an owner or an invited member).
const IN: Permissions = Permissions::from_bits_truncate(brim_core::push::access::TEMP_VOICE_IN);
/// What Brim keeps on every channel it makes: to see it, join, and post the panel in its chat.
const ME: Permissions = IN
    .union(Permissions::SEND_MESSAGES)
    .union(Permissions::EMBED_LINKS);

/// Joins waiting for one server's turn, at most; later joins stay in the create channel and the
/// member joins again. Keeps a flood of joins from queueing without end.
const MAX_WAITING: usize = 200;

static LOCKS: LazyLock<brim_core::keyed::Keyed<u64>> = LazyLock::new(Default::default);
static WAITING: LazyLock<Mutex<HashMap<u64, usize>>> = LazyLock::new(Default::default);
/// When a member last got a channel (ms), by (server, member).
static MADE: LazyLock<Mutex<HashMap<(u64, u64), i64>>> = LazyLock::new(Default::default);
/// When a member joined an open temporary channel (ms), for the member who was inside longest.
static JOINED: LazyLock<Mutex<HashMap<(u64, u64), i64>>> = LazyLock::new(Default::default);
/// Channels Brim made or removed itself: their create and delete logs are left out.
static OWN: LazyLock<Mutex<HashSet<u64>>> = LazyLock::new(Default::default);

/// A channel Brim made as a temporary channel (and has not seen deleted yet).
pub(crate) fn is_own(channel: u64) -> bool {
    OWN.lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains(&channel)
}

pub(crate) fn own(channel: u64, on: bool) {
    let mut o = OWN.lock().unwrap_or_else(|e| e.into_inner());
    if on {
        if o.len() > 5_000 {
            o.clear();
        }
        o.insert(channel);
    } else {
        o.remove(&channel);
    }
}

/// The channel overwrites of a temporary channel: the create channel's, with `@everyone` (and
/// the roles that let members in there) shut as the channel's state says, then Brim, the owner
/// and the members the owner invited or removed. The Staff role keeps its view. One list, so the
/// same state always gives the same channel, however often it is applied.
pub(crate) fn overwrites(
    guild: u64,
    source: &[PermissionOverwrite],
    state: (bool, bool),
    people: (u64, u64, &[(u64, bool)]),
    staff: Option<u64>,
) -> Vec<PermissionOverwrite> {
    let (locked, hidden) = state;
    let (me, owner, access) = people;
    let shut = (if locked {
        CONNECT
    } else {
        Permissions::empty()
    }) | (if hidden { VIEW } else { Permissions::empty() });
    let mut out: Vec<PermissionOverwrite> = vec![];
    let mut seen_everyone = false;
    for o in source {
        // Members of the create channel (its rules for one person) do not carry over.
        if o.kind != PermissionOverwriteType::Role {
            continue;
        }
        // A dangerous permission on the create channel never reaches the members' channels.
        let danger = Permissions::from_bits_truncate(brim_antinuke::DANGEROUS_PERMS);
        let (mut allow, mut deny) = (o.allow & !danger, o.deny);
        let everyone = o.id.get() == guild;
        seen_everyone |= everyone;
        if Some(o.id.get()) != staff {
            allow &= !shut;
            if everyone {
                deny |= shut;
            }
        }
        out.push(PermissionOverwrite {
            allow,
            deny,
            id: o.id,
            kind: PermissionOverwriteType::Role,
        });
    }
    if !seen_everyone && !shut.is_empty() {
        out.push(PermissionOverwrite {
            allow: Permissions::empty(),
            deny: shut,
            id: Id::new(guild),
            kind: PermissionOverwriteType::Role,
        });
    }
    let member = |id: u64, allow, deny| PermissionOverwrite {
        allow,
        deny,
        id: Id::new(id),
        kind: PermissionOverwriteType::Member,
    };
    out.push(member(me, ME, Permissions::empty()));
    out.push(member(owner, IN, Permissions::empty()));
    for (user, invited) in access.iter().filter(|a| a.0 != owner && a.0 != me) {
        out.push(if *invited {
            member(*user, IN, Permissions::empty())
        } else {
            // Removed: no entry, whatever the roles say.
            member(*user, Permissions::empty(), CONNECT)
        });
    }
    out
}

/// What stops Brim from making channels or moving members now: the one rule
/// (`crate::protecting`); a failed read counts as protecting.
pub(crate) async fn paused(app: &App, gid: Id<GuildMarker>) -> bool {
    crate::protecting::now_or_doubt(app, gid).await.is_some()
}

/// The members in a channel now, from the voice states the bot keeps.
pub(crate) fn inside(
    app: &App,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
) -> Vec<Id<UserMarker>> {
    app.logger
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .voice_members(gid, ch)
}

/// A voice update; `old` is the member's channel before it (from the logger).
pub async fn on_voice(
    app: &Arc<App>,
    v: &VoiceState,
    old: Option<Id<ChannelMarker>>,
) -> Result<()> {
    let (Some(gid), new) = (v.guild_id, v.channel_id) else {
        return Ok(());
    };
    if old == new {
        return Ok(());
    }
    if let Some(o) = old {
        left(app, gid, o, v.user_id).await?;
    }
    let Some(n) = new else { return Ok(()) };
    if let Some(row) = store::get(&app.pool, n.get() as i64).await? {
        return joined(app, gid, n, v.user_id, &row).await;
    }
    if v.member.as_ref().is_some_and(|m| m.user.bot) {
        return Ok(());
    }
    let cfg = app.cfg(gid.get()).await?;
    if cfg.voice.enabled && cfg.voice.creator(n).is_some() {
        spawn_make(app, gid, v.user_id, n, v.member.as_ref().map(names));
    }
    Ok(())
}

fn names(m: &twilight_model::guild::Member) -> (String, String) {
    let display = m
        .nick
        .clone()
        .or_else(|| m.user.global_name.clone())
        .unwrap_or_else(|| m.user.name.clone());
    (display, m.user.name.clone())
}

/// Makes the channel in its own task, so the event loop is never held by Discord's answers.
fn spawn_make(
    app: &Arc<App>,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    creator: Id<ChannelMarker>,
    who: Option<(String, String)>,
) {
    {
        let mut w = WAITING.lock().unwrap_or_else(|e| e.into_inner());
        let n = w.entry(gid.get()).or_default();
        if *n >= MAX_WAITING {
            return;
        }
        *n += 1;
    }
    let app = app.clone();
    crate::events::spawn_waited(async move {
        let r = make(&app, gid, user, creator, who).await;
        let mut w = WAITING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = w.get_mut(&gid.get()) {
            *n = n.saturating_sub(1);
        }
        drop(w);
        if let Err(e) = r {
            tracing::warn!(?e, %gid, "making a temporary voice channel failed");
        }
    });
}

/// Moves `user` to `channel`. False when they are not in voice any more (or not in the server).
async fn move_to(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    channel: Id<ChannelMarker>,
) -> Result<bool> {
    match app
        .http
        .update_guild_member(gid, user)
        .channel_id(Some(channel))
        .reason("Temporary voice channel")
        .await
    {
        Ok(_) => Ok(true),
        // 40032: the member is not connected to voice. 10007 / 10013: gone from the server.
        Err(e) if matches!(http_err::api_code(&e), Some(40032 | 10007 | 10013)) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// Discord answered 10003: the channel does not exist.
fn is_unknown_channel(e: &anyhow::Error) -> bool {
    e.downcast_ref::<twilight_http::Error>()
        .is_some_and(|e| http_err::api_code(e) == Some(10003))
}

/// One line in the Temporary voice log; a failed log never stops the work.
pub(crate) async fn log(app: &App, gid: Id<GuildMarker>, l: Log) {
    if let Err(e) = send_log(app, gid.get(), LogKind::TempVoice, l).await {
        tracing::warn!(?e, %gid, "temporary voice channel log failed");
    }
}

async fn make(
    app: &Arc<App>,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    creator: Id<ChannelMarker>,
    who: Option<(String, String)>,
) -> Result<()> {
    let lock = LOCKS.of(gid.get());
    let _turn = lock.lock().await;
    let g = gid.get() as i64;
    // Still waiting in the create channel (a member who left, or moved, needs nothing).
    let here = app
        .logger
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .voice_channel(gid, user);
    if here != Some(creator) {
        return Ok(());
    }
    let cfg = app.cfg(gid.get()).await?;
    let Some(cr) = cfg
        .voice
        .enabled
        .then(|| cfg.voice.creator(creator))
        .flatten()
    else {
        return Ok(());
    };
    // Protection first: no move back into an own channel and no new channel.
    if paused(app, gid).await {
        return Ok(());
    }
    // One channel for each member: the one they own takes them back in.
    if let Some(row) = store::owned(&app.pool, g, user.get() as i64).await? {
        let ch = Id::new(row.channel_id as u64);
        match move_to(app, gid, user, ch).await {
            Ok(_) => return Ok(()),
            // The channel is gone and its delete event was missed: the record goes, a new one is made.
            Err(e) if is_unknown_channel(&e) => {
                store::remove(&app.pool, row.channel_id).await?;
            }
            Err(e) => return Err(e),
        }
    }
    let now = now_ms();
    {
        let mut m = MADE.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() > 20_000 {
            m.retain(|_, t| now - *t < COOLDOWN_SECS * 1000);
        }
        if m.get(&(gid.get(), user.get()))
            .is_some_and(|t| now - t < COOLDOWN_SECS * 1000)
        {
            return Ok(());
        }
    }
    if store::open_count(&app.pool, g).await? >= cfg.voice.cap() {
        stopped(app, gid, "the open temporary channels are at the cap").await;
        return Ok(());
    }
    let (display, username) = match who {
        Some(w) => w,
        None => match http_err::member(&app.http, gid, user).await? {
            Some(m) if !m.user.bot => names(&m),
            _ => return Ok(()),
        },
    };
    let source = app.http.channel(creator).await?.model().await?;
    let staff = permits::staff_role(&app.pool, g).await?.map(|s| s.0 as u64);
    let ows = overwrites(
        gid.get(),
        source.permission_overwrites.as_deref().unwrap_or_default(),
        (true, true),
        (app.me.get(), user.get(), &[]),
        staff,
    );
    let name = store::channel_name(&cr.name, &display, &username);
    let name = crate::temp_voice_panel::fit_name(&cfg, &name);
    let parent = cr.category.or(source.parent_id);
    let more = json!({"user_limit": cr.limit.min(99), "parent_id": parent});
    let own_set = crate::make::own(&ows);
    let made =
        match crate::make::channel(app, gid, &name, ChannelType::GuildVoice, own_set, more).await {
            Ok(c) => c,
            Err(e) => {
                // A full category or server, or a missing right: a refusal is not retried.
                if http_err::refused(&e) {
                    stopped(app, gid, "Discord refused the new channel").await;
                    return Ok(());
                }
                return Err(e);
            }
        };
    own(made.get(), true);
    if !store::insert(
        &app.pool,
        g,
        made.get() as i64,
        creator.get() as i64,
        user.get() as i64,
    )
    .await?
    {
        remove_channel(app, gid, made).await?;
        return Ok(());
    }
    MADE.lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert((gid.get(), user.get()), now);
    JOINED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert((gid.get(), user.get()), now);
    stats::spawn(&app.pool, g, "temp_voice_made", "voice", 1, None);
    if !move_to(app, gid, user, made).await? {
        // The member left before the channel was ready: it goes at once.
        end(app, gid, made).await?;
        return Ok(());
    }
    crate::temp_voice_panel::made(app, gid, made, user, &name).await;
    Ok(())
}

/// One log line (at most one a minute for a server) when no channel could be made.
async fn stopped(app: &App, gid: Id<GuildMarker>, why: &str) {
    static LAST: LazyLock<Mutex<HashMap<u64, i64>>> = LazyLock::new(Default::default);
    let now = now_ms();
    {
        let mut l = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if l.get(&gid.get()).is_some_and(|t| now - t < 60_000) {
            return;
        }
        l.insert(gid.get(), now);
    }
    log(app, gid, crate::temp_voice_panel::stopped_log(why)).await;
}

/// Deletes the channel at Discord. A channel that is gone already is fine.
async fn remove_channel(app: &App, gid: Id<GuildMarker>, ch: Id<ChannelMarker>) -> Result<()> {
    // Brim's own removal: the gateway event it causes is not a nuke.
    crate::verify::given::mark_own(gid, ch.get());
    match app.http.delete_channel(ch).await {
        Err(e) if !http_err::gone(&e) => Err(e.into()),
        _ => Ok(()),
    }
}

/// Removes the channel and its record, and logs it. The channel's own delete event is Brim's.
pub(crate) async fn end(app: &App, gid: Id<GuildMarker>, ch: Id<ChannelMarker>) -> Result<()> {
    let row = store::get(&app.pool, ch.get() as i64).await?;
    // A refusal keeps the record, so the job tries again.
    remove_channel(app, gid, ch).await?;
    if store::remove(&app.pool, ch.get() as i64).await? {
        if let Some(r) = row {
            log(
                app,
                gid,
                crate::temp_voice_panel::removed_log(r.owner_id as u64),
            )
            .await;
        }
    }
    Ok(())
}

/// A channel was deleted (by Brim or by someone else): the record goes with it.
pub(crate) async fn on_delete(app: &App, ch: Id<ChannelMarker>) -> Result<()> {
    let was = is_own(ch.get());
    store::remove(&app.pool, ch.get() as i64).await?;
    if was {
        own(ch.get(), false);
    }
    Ok(())
}

async fn joined(
    app: &App,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    user: Id<UserMarker>,
    row: &store::Row,
) -> Result<()> {
    {
        let mut j = JOINED.lock().unwrap_or_else(|e| e.into_inner());
        if j.len() > 50_000 {
            j.clear();
        }
        j.entry((gid.get(), user.get())).or_insert_with(now_ms);
    }
    // A lockdown on the channels: a member who comes in (an overwrite still allows Connect) goes
    // out again at once, as `disconnect_all` did for those inside when it started.
    if voice_locked(app, gid).await && !app.is_immune(gid, user).await? {
        app.http
            .update_guild_member(gid, user)
            .channel_id(None)
            .reason("Lockdown")
            .await?;
        return Ok(());
    }
    store::clear_empty(&app.pool, row.channel_id).await?;
    if row.owner_id == user.get() as i64 {
        if row.claimable_since.is_some() {
            owner_back(app, ch).await?;
        }
    } else if row.empty_since.is_some() {
        // It stood empty and someone else came in: the owner is away.
        owner_away(app, gid, ch, row).await?;
    }
    Ok(())
}

/// Others are inside and the owner is not: the channel can be claimed, and passes on when the
/// owner stays away.
async fn owner_away(
    app: &App,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    row: &store::Row,
) -> Result<()> {
    let marked = store::mark_claimable(&app.pool, row.channel_id).await?;
    // A channel that stood empty needs a new job: the last one may have found nobody.
    if marked || row.empty_since.is_some() {
        jobs::enqueue(
            &app.pool,
            gid.get() as i64,
            CLAIM_JOB,
            json!({"channel": row.channel_id}),
            now_ms() / 1000 + EMPTY_SECS,
        )
        .await?;
    }
    if marked {
        // Claim shows on the panel.
        crate::temp_voice_panel::refresh(app, ch).await;
        if let Some(owner) = Id::new_checked(row.owner_id as u64) {
            crate::temp_voice_panel::claim_open(app, gid, ch, owner).await;
        }
    }
    Ok(())
}

async fn left(
    app: &App,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    user: Id<UserMarker>,
) -> Result<()> {
    JOINED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(&(gid.get(), user.get()));
    let Some(row) = store::get(&app.pool, ch.get() as i64).await? else {
        return Ok(());
    };
    if inside(app, gid, ch).is_empty() {
        if store::mark_empty(&app.pool, row.channel_id).await? {
            jobs::enqueue(
                &app.pool,
                gid.get() as i64,
                END_JOB,
                json!({"channel": row.channel_id}),
                now_ms() / 1000 + EMPTY_SECS,
            )
            .await?;
        }
    } else if row.owner_id == user.get() as i64 {
        owner_away(app, gid, ch, &row).await?;
    }
    Ok(())
}

fn channel_of(p: &Value) -> Option<Id<ChannelMarker>> {
    p["channel"].as_u64().and_then(Id::new_checked)
}

/// The job that removes a channel which stayed empty.
pub(crate) async fn end_job(app: &App, gid: Id<GuildMarker>, p: &Value) -> Result<()> {
    let Some(ch) = channel_of(p) else {
        return Ok(());
    };
    let Some(row) = store::get(&app.pool, ch.get() as i64).await? else {
        return Ok(());
    };
    let Some(since) = row.empty_since else {
        return Ok(());
    };
    if !inside(app, gid, ch).is_empty() {
        store::clear_empty(&app.pool, row.channel_id).await?;
        return Ok(());
    }
    let due = since.timestamp() + EMPTY_SECS;
    if due > now_ms() / 1000 + 1 {
        // An older job of an earlier empty time: the newer one has its own.
        return Ok(());
    }
    end(app, gid, ch).await
}

/// The owner is inside again: no claim is open, and Claim goes from the panel.
async fn owner_back(app: &App, ch: Id<ChannelMarker>) -> Result<()> {
    store::clear_claimable(&app.pool, ch.get() as i64).await?;
    crate::temp_voice_panel::refresh(app, ch).await;
    Ok(())
}

/// The job that gives a channel to the member who was inside longest, when the owner stayed away.
pub(crate) async fn claim_job(app: &App, gid: Id<GuildMarker>, p: &Value) -> Result<()> {
    let Some(ch) = channel_of(p) else {
        return Ok(());
    };
    let Some(row) = store::get(&app.pool, ch.get() as i64).await? else {
        return Ok(());
    };
    let Some(since) = row.claimable_since else {
        return Ok(());
    };
    if since.timestamp() + EMPTY_SECS > now_ms() / 1000 + 1 {
        return Ok(());
    }
    let mut people = inside(app, gid, ch);
    if people.iter().any(|u| u.get() as i64 == row.owner_id) {
        // The owner is back inside: nothing to give. Asked before the sort: after a restart the
        // join times are gone.
        return owner_back(app, ch).await;
    }
    {
        let j = JOINED.lock().unwrap_or_else(|e| e.into_inner());
        people.sort_by_key(|u| (j.get(&(gid.get(), u.get())).copied().unwrap_or(0), u.get()));
    }
    for u in people.into_iter().take(5) {
        // Never a bot, and never someone Brim cannot find.
        if !http_err::member(&app.http, gid, u)
            .await?
            .is_some_and(|m| !m.user.bot)
        {
            continue;
        }
        return crate::temp_voice_panel::give(app, gid, ch, row.owner_id, u)
            .await
            .map(drop);
    }
    Ok(())
}

/// Members moved per step, and the wait between steps (Discord's member bucket is shared).
const DISCONNECT_STEP: usize = 5;

/// True while a lockdown that took voice is on ("Lock voice too": with it off, voice stays open).
async fn voice_locked(app: &App, gid: Id<GuildMarker>) -> bool {
    crate::lockdown::active_locks(app, gid.get())
        .await
        .is_ok_and(|l| l.iter().any(|s| s.voice))
}

/// A lockdown on the channels: everyone inside a temporary channel is disconnected. Only members
/// in Brim's own open channels are touched, and each is checked again right before its call (a
/// member who moved on is left alone). Small steps; a call is repeated only for Discord's rate
/// limit and server errors.
pub(crate) async fn disconnect_all(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    disconnect(app, gid, true).await
}

async fn disconnect(app: &App, gid: Id<GuildMarker>, need_lock: bool) -> Result<()> {
    let mut users = Vec::new();
    for r in store::of_guild(&app.pool, gid.get() as i64).await? {
        let ch = Id::new(r.channel_id as u64);
        users.extend(inside(app, gid, ch).into_iter().map(|u| (u, ch)));
    }
    for step in users.chunks(DISCONNECT_STEP) {
        // The lock may have ended while this ran.
        if need_lock && !voice_locked(app, gid).await {
            return Ok(());
        }
        for (u, ch) in step {
            for try_ in 0..3 {
                if !inside(app, gid, *ch).contains(u) {
                    break;
                }
                let r = app
                    .http
                    .update_guild_member(gid, *u)
                    .channel_id(None)
                    .reason("Lockdown")
                    .await;
                match r {
                    Ok(_) => break,
                    Err(e)
                        if matches!(http_err::status(&e), Some(429) | Some(500..=599))
                            && try_ < 2 =>
                    {
                        tokio::time::sleep(Duration::from_millis(500)).await
                    }
                    Err(e) => {
                        tracing::warn!(?e, user = u.get(), "lockdown: disconnecting failed");
                        break;
                    }
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    Ok(())
}

/// After a restart: a channel that is gone drops its row, an empty one is removed, and a channel
/// whose owner is not inside becomes claimable. Run when the server's voice states are known.
pub(crate) async fn restart(app: &Arc<App>, gid: Id<GuildMarker>) -> Result<()> {
    let rows = store::of_guild(&app.pool, gid.get() as i64).await?;
    if rows.is_empty() {
        return Ok(());
    }
    // One that Brim makes now can have its row before its event.
    let saved: Vec<u64> = rows.iter().map(|r| r.channel_id as u64).collect();
    let live: HashSet<u64> = crate::live::channels(app, gid, &saved)
        .await?
        .into_iter()
        .map(|c| c.id.get())
        .collect();
    for r in rows {
        let ch = Id::new(r.channel_id as u64);
        if !live.contains(&ch.get()) {
            store::remove(&app.pool, r.channel_id).await?;
            continue;
        }
        own(ch.get(), true);
        let here = inside(app, gid, ch);
        let at = now_ms() / 1000 + EMPTY_SECS;
        let g = gid.get() as i64;
        if here.is_empty() {
            // Also when `empty_since` is set already: the job may be lost, and it is idempotent.
            store::mark_empty(&app.pool, r.channel_id).await?;
            jobs::enqueue(&app.pool, g, END_JOB, json!({"channel": r.channel_id}), at).await?;
        } else if here.iter().any(|u| u.get() as i64 == r.owner_id) {
            // They came back while Brim was down.
            if r.claimable_since.is_some() {
                owner_back(app, ch).await?;
            }
        } else if store::mark_claimable(&app.pool, r.channel_id).await? {
            jobs::enqueue(
                &app.pool,
                g,
                CLAIM_JOB,
                json!({"channel": r.channel_id}),
                at,
            )
            .await?;
            crate::temp_voice_panel::refresh(app, ch).await;
        }
    }
    // A lockdown that was on before the restart: the job may have run before the voice states
    // were known.
    if voice_locked(app, gid).await {
        disconnect_all(app, gid).await?;
    }
    // Members waiting in a create channel get their channel.
    let cfg = app.cfg(gid.get()).await?;
    if cfg.voice.enabled {
        for c in cfg.voice.creators.iter().filter_map(|c| c.channel) {
            for u in inside(app, gid, c) {
                spawn_make(app, gid, u, c, None);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::T;

    fn ow(
        id: u64,
        kind: PermissionOverwriteType,
        allow: Permissions,
        deny: Permissions,
    ) -> PermissionOverwrite {
        PermissionOverwrite {
            allow,
            deny,
            id: Id::new(id),
            kind,
        }
    }

    fn find(v: &[PermissionOverwrite], id: u64) -> &PermissionOverwrite {
        v.iter().find(|o| o.id.get() == id).unwrap()
    }

    /// What the gateway tells after a member joins, moves to or leaves a channel.
    async fn voice(t: &T, user: u64, to: Option<u64>) {
        let gid = t.g(0);
        let old = t
            .app
            .logger
            .lock()
            .unwrap()
            .voice_update(gid, Id::new(user), to.map(Id::new));
        let v: VoiceState = serde_json::from_value(json!({
            "channel_id": to.map(|c| c.to_string()), "deaf": false, "guild_id": gid.to_string(),
            "mute": false, "self_deaf": false, "self_mute": false, "self_video": false,
            "session_id": "s", "suppress": false, "user_id": user.to_string(),
            "request_to_speak_timestamp": null, "self_stream": false}))
        .unwrap();
        on_voice(&t.app, &v, old).await.unwrap();
    }

    const CREATE: u64 = 5000;

    /// The first channel Brim makes in the test server.
    fn first(t: &T) -> u64 {
        t.base + 1000
    }

    async fn server(t: &T, extra: Value) {
        let mut v = json!({"enabled": true, "creators": [{"channel": CREATE.to_string(), "name": "{member.username}"}]});
        for (k, x) in extra.as_object().into_iter().flatten() {
            v[k] = x.clone();
        }
        t.server_config(0, t.owner(), json!({"voice": v})).await;
        t.set(|m| {
            m.overwrites.insert(CREATE, vec![]);
            m.channel_guild.insert(CREATE, t.g(0).get());
            m.next_channel = t.base + 1000;
        });
    }

    fn member(t: &T, i: u64) -> u64 {
        let u = t.base + 100 + i;
        t.set(|m| {
            m.members.insert((t.g(0).get(), u), vec![]);
        });
        u
    }

    async fn wait_for(t: &T, rows: i64) {
        // A limit far above what the slowest machine needs.
        for _ in 0..4800 {
            if store::open_count(&t.app.pool, t.g(0).get() as i64)
                .await
                .unwrap()
                == rows
            {
                // The member's move comes after the row: let it land.
                tokio::time::sleep(Duration::from_millis(30)).await;
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!(
            "the channels did not come: {:?}",
            t.mock.lock().unwrap().log
        );
    }

    /// The panel is posted after the member's move, so a test waits for it before it counts posts.
    async fn wait_for_panel(t: &T) {
        let url = format!("POST /channels/{}/messages", first(t));
        for _ in 0..200 {
            if t.calls(&url) >= 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    }

    #[tokio::test]
    async fn a_member_who_joins_the_create_channel_gets_a_private_channel_and_a_panel() {
        let Some(t) = T::new(886).await else { return };
        server(&t, json!({})).await;
        let (g, u) = (t.g(0).get(), member(&t, 1));
        voice(&t, u, Some(CREATE)).await;
        wait_for(&t, 1).await;
        let row = store::owned(&t.app.pool, g as i64, u as i64)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (row.channel_id, row.creator_id, row.locked, row.hidden),
            (first(&t) as i64, CREATE as i64, true, true)
        );
        assert_eq!(t.calls(&format!("POST /guilds/{g}/channels")), 1);
        assert_eq!(
            t.calls(&format!("PATCH /guilds/{g}/members/{u} ")),
            1,
            "the member is moved"
        );
        wait_for_panel(&t).await;
        assert!(
            t.calls(&format!("POST /channels/{}/messages", first(&t))) >= 1,
            "the panel"
        );
        // The move shows up as a join of the new channel; joining the create channel again moves
        // the member back, never into a second channel.
        voice(&t, u, Some(first(&t))).await;
        voice(&t, u, Some(CREATE)).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(t.calls(&format!("POST /guilds/{g}/channels")), 1);
        assert_eq!(t.calls(&format!("PATCH /guilds/{g}/members/{u} ")), 2);
        t.cleanup().await;
    }

    #[tokio::test]
    async fn an_empty_channel_goes_after_a_minute_and_a_return_keeps_it() {
        let Some(t) = T::new(887).await else { return };
        server(&t, json!({})).await;
        let (g, u) = (t.g(0).get(), member(&t, 1));
        voice(&t, u, Some(CREATE)).await;
        wait_for(&t, 1).await;
        voice(&t, u, Some(first(&t))).await;
        voice(&t, u, None).await;
        let jobs = t.take(END_JOB).await;
        assert_eq!(jobs.len(), 1);
        assert!((55..=60).contains(&jobs[0].2), "{}", jobs[0].2);
        // Back inside before the minute ends: the job finds someone and removes nothing.
        voice(&t, u, Some(first(&t))).await;
        end_job(&t.app, t.g(0), &jobs[0].1).await.unwrap();
        assert_eq!(t.calls(&format!("DELETE /channels/{} ", first(&t))), 0);
        // Empty again, the minute passes: the channel and its row go.
        voice(&t, u, None).await;
        sqlx::query("UPDATE temp_voice_channels SET empty_since = now() - interval '61 seconds'")
            .execute(&t.app.pool)
            .await
            .unwrap();
        end_job(&t.app, t.g(0), &jobs[0].1).await.unwrap();
        assert_eq!(t.calls(&format!("DELETE /channels/{} ", first(&t))), 1);
        assert_eq!(store::open_count(&t.app.pool, g as i64).await.unwrap(), 0);
        t.cleanup().await;
    }

    #[tokio::test]
    async fn the_member_inside_longest_gets_a_channel_whose_owner_stayed_away() {
        let Some(t) = T::new(888).await else { return };
        server(&t, json!({})).await;
        let (g, owner, a, b) = (
            t.g(0).get() as i64,
            member(&t, 1),
            member(&t, 2),
            member(&t, 3),
        );
        voice(&t, owner, Some(CREATE)).await;
        wait_for(&t, 1).await;
        for u in [owner, b, a] {
            voice(&t, u, Some(first(&t))).await;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        wait_for_panel(&t).await;
        let posts = t.calls(&format!("POST /channels/{}/messages", first(&t)));
        voice(&t, owner, None).await;
        assert_eq!(
            t.calls(&format!("POST /channels/{}/messages", first(&t))),
            posts + 1,
            "the claim notice with @here"
        );
        let jobs = t.take(CLAIM_JOB).await;
        assert_eq!(jobs.len(), 1, "the wait for a claim starts");
        // Too early: nothing changes.
        claim_job(&t.app, t.g(0), &jobs[0].1).await.unwrap();
        assert_eq!(
            store::get(&t.app.pool, first(&t) as i64)
                .await
                .unwrap()
                .unwrap()
                .owner_id,
            owner as i64
        );
        sqlx::query(
            "UPDATE temp_voice_channels SET claimable_since = now() - interval '61 seconds'",
        )
        .execute(&t.app.pool)
        .await
        .unwrap();
        claim_job(&t.app, t.g(0), &jobs[0].1).await.unwrap();
        let row = store::get(&t.app.pool, first(&t) as i64)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.owner_id, b as i64, "b came in before a");
        assert!(row.claimable_since.is_none());
        assert!(store::owned(&t.app.pool, g, owner as i64)
            .await
            .unwrap()
            .is_none());
        t.cleanup().await;
    }

    /// The owner came back while Brim was down: no join event told of it, so the join times are
    /// gone and the sort cannot know who was inside longest. The channel stays theirs.
    #[tokio::test]
    async fn an_owner_back_inside_after_a_restart_keeps_the_channel() {
        let Some(t) = T::new(703).await else { return };
        server(&t, json!({})).await;
        // The other member's id is lower than the owner's: first in a sort with no join times.
        let (a, owner) = (member(&t, 1), member(&t, 2));
        voice(&t, owner, Some(CREATE)).await;
        wait_for(&t, 1).await;
        voice(&t, owner, Some(first(&t))).await;
        voice(&t, a, Some(first(&t))).await;
        voice(&t, owner, None).await;
        let jobs = t.take(CLAIM_JOB).await;
        // The restart: the voice states say the owner is inside, the join times are empty.
        t.app
            .logger
            .lock()
            .unwrap()
            .voice_update(t.g(0), Id::new(owner), Some(Id::new(first(&t))));
        for u in [a, owner] {
            JOINED.lock().unwrap().remove(&(t.g(0).get(), u));
        }
        let channel: Value = json!({"id": first(&t).to_string(), "type": 2, "name": "x",
            "guild_id": t.g(0).to_string()});
        t.set(|m| {
            m.channels.insert(t.g(0).get(), json!([channel]));
        });
        let row = |t: &T| {
            let (pool, ch) = (t.app.pool.clone(), first(t) as i64);
            async move { store::get(&pool, ch).await.unwrap().unwrap() }
        };
        restart(&t.app, t.g(0)).await.unwrap();
        assert!(row(&t).await.claimable_since.is_none(), "no claim is open");
        // The claim job that was due before the restart finds nothing to give, also when the
        // restart pass did not come first.
        sqlx::query(
            "UPDATE temp_voice_channels SET claimable_since = now() - interval '61 seconds'",
        )
        .execute(&t.app.pool)
        .await
        .unwrap();
        claim_job(&t.app, t.g(0), &jobs[0].1).await.unwrap();
        let after = row(&t).await;
        assert_eq!(after.owner_id, owner as i64);
        assert!(after.claimable_since.is_none());
        t.cleanup().await;
    }

    /// After a restart the voice states come with the server's GuildCreate. A due job waits for
    /// them without a counted try: the channel only looks empty.
    #[tokio::test]
    async fn a_job_waits_for_the_voice_states_after_a_restart() {
        let Some(t) = T::new(709).await else { return };
        server(&t, json!({})).await;
        let owner = member(&t, 1);
        voice(&t, owner, Some(CREATE)).await;
        wait_for(&t, 1).await;
        voice(&t, owner, Some(first(&t))).await;
        voice(&t, owner, None).await;
        t.take(END_JOB).await;
        sqlx::query("UPDATE temp_voice_channels SET empty_since = now() - interval '61 seconds' WHERE guild_id = $1")
            .bind(t.g(0).get() as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
        // The restart: nothing is known of the voice channels.
        *t.app.logger.lock().unwrap() = brim_logging::Logger::new(t.app.me);
        let g = t.g(0).get() as i64;
        let payload = json!({"channel": first(&t)});
        let later = crate::app::now_secs() + 86_400;
        let id = jobs::enqueue(&t.app.pool, g, END_JOB, payload.clone(), later)
            .await
            .unwrap();
        let job = || jobs::Job {
            id,
            guild_id: g,
            kind: END_JOB.into(),
            payload: payload.clone(),
            attempts: 1,
        };
        let delete = format!("DELETE /channels/{}", first(&t));
        crate::scheduler::run_claimed(&t.app, vec![job()]).await;
        assert_eq!(t.calls(&delete), 0, "the owner may be inside");
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM scheduled_jobs WHERE id = $1")
            .bind(id)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
        assert_eq!(left, 1, "the job waits");
        // The GuildCreate: nobody is inside.
        t.app.logger.lock().unwrap().seed_voice(t.g(0), []);
        crate::scheduler::run_claimed(&t.app, vec![job()]).await;
        assert_eq!(t.calls(&delete), 1);
        t.cleanup().await;
    }

    #[tokio::test]
    async fn who_joins_an_emptied_channel_of_another_member_can_claim_it() {
        let Some(t) = T::new(662).await else { return };
        server(&t, json!({})).await;
        let (owner, a) = (member(&t, 1), member(&t, 2));
        voice(&t, owner, Some(CREATE)).await;
        wait_for(&t, 1).await;
        voice(&t, owner, Some(first(&t))).await;
        voice(&t, owner, None).await;
        voice(&t, a, Some(first(&t))).await;
        assert_eq!(t.take(CLAIM_JOB).await.len(), 1);
        let row = store::get(&t.app.pool, first(&t) as i64)
            .await
            .unwrap()
            .unwrap();
        assert!(row.claimable_since.is_some() && row.empty_since.is_none());
        t.cleanup().await;
    }

    #[tokio::test]
    async fn a_lockdown_disconnects_only_members_inside_temporary_channels() {
        let Some(t) = T::new(881).await else { return };
        server(&t, json!({})).await;
        let (g, a, b, out) = (t.g(0).get(), member(&t, 1), member(&t, 2), member(&t, 3));
        voice(&t, a, Some(CREATE)).await;
        wait_for(&t, 1).await;
        voice(&t, a, Some(first(&t))).await;
        voice(&t, b, Some(first(&t))).await;
        voice(&t, out, Some(777)).await;
        let before = t.calls(&format!("PATCH /guilds/{g}/members/"));
        disconnect(&t.app, t.g(0), false).await.unwrap();
        assert_eq!(
            t.calls(&format!("PATCH /guilds/{g}/members/{a} ")),
            2,
            "moved in, then out"
        );
        assert_eq!(t.calls(&format!("PATCH /guilds/{g}/members/{b} ")), 1);
        assert_eq!(t.calls(&format!("PATCH /guilds/{g}/members/{out} ")), 0);
        assert_eq!(t.calls(&format!("PATCH /guilds/{g}/members/")), before + 2);
        t.cleanup().await;
    }

    /// With "Lock voice too" off a lockdown leaves voice open: who joins a temporary channel stays.
    #[tokio::test]
    async fn a_lock_that_leaves_voice_open_disconnects_nobody() {
        let Some(t) = T::new(816).await else { return };
        server(&t, json!({})).await;
        let (g, a, b) = (t.g(0).get(), member(&t, 1), member(&t, 2));
        voice(&t, a, Some(CREATE)).await;
        wait_for(&t, 1).await;
        voice(&t, a, Some(first(&t))).await;
        let lock = |voice| brim_automod::lockdown::Snapshot {
            kind: Some(brim_automod::lockdown::LockKind::Server),
            voice,
            ..Default::default()
        };
        let out = |u: u64| t.calls(&format!("PATCH /guilds/{g}/members/{u} "));
        for (open, calls) in [(true, 0), (false, 1)] {
            brim_automod::store::save_lock(&t.app.pool, g, &lock(!open))
                .await
                .unwrap();
            crate::lockdown::forget_locks(g);
            voice(&t, b, Some(first(&t))).await;
            assert_eq!(out(b), calls, "voice open: {open}");
            voice(&t, b, None).await;
            t.exec("DELETE FROM lock_snapshots WHERE guild_id = $1")
                .await;
        }
        crate::lockdown::forget_locks(g);
        t.cleanup().await;
    }

    #[tokio::test]
    async fn the_restart_pass_drops_rows_of_channels_that_are_gone() {
        let Some(t) = T::new(882).await else { return };
        server(&t, json!({})).await;
        let (a, b) = (member(&t, 1), member(&t, 2));
        voice(&t, a, Some(CREATE)).await;
        wait_for(&t, 1).await;
        // The owner is away and b sits inside: after a restart the channel can be claimed.
        voice(&t, a, Some(first(&t))).await;
        voice(&t, b, Some(first(&t))).await;
        t.app
            .logger
            .lock()
            .unwrap()
            .voice_update(t.g(0), Id::new(a), None);
        // The mock server lists no channels, so every row counts as gone and is dropped.
        restart(&t.app, t.g(0)).await.unwrap();
        assert!(store::get(&t.app.pool, first(&t) as i64)
            .await
            .unwrap()
            .is_none());
        t.cleanup().await;
    }

    #[tokio::test]
    async fn the_cap_and_the_cooldown_stop_new_channels() {
        let Some(t) = T::new(889).await else { return };
        server(&t, json!({"max_open": 1})).await;
        let (g, a, b) = (t.g(0).get(), member(&t, 1), member(&t, 2));
        voice(&t, a, Some(CREATE)).await;
        wait_for(&t, 1).await;
        // At the cap: the second member stays in the create channel.
        voice(&t, b, Some(CREATE)).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(t.calls(&format!("POST /guilds/{g}/channels")), 1);
        assert_eq!(store::open_count(&t.app.pool, g as i64).await.unwrap(), 1);
        // The channel of a is gone; a joins again at once: the cooldown holds it.
        store::remove(&t.app.pool, first(&t) as i64).await.unwrap();
        voice(&t, a, None).await;
        voice(&t, a, Some(CREATE)).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            t.calls(&format!("POST /guilds/{g}/channels")),
            1,
            "one a minute for a member"
        );
        t.cleanup().await;
    }

    #[tokio::test]
    async fn a_member_who_left_before_the_channel_was_ready_gets_none() {
        let Some(t) = T::new(890).await else { return };
        server(&t, json!({})).await;
        let u = member(&t, 1);
        // Left the create channel before Brim's turn: nothing is made.
        voice(&t, u, Some(CREATE)).await;
        voice(&t, u, None).await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(
            store::open_count(&t.app.pool, t.g(0).get() as i64)
                .await
                .unwrap(),
            0
        );
        t.cleanup().await;
    }

    #[tokio::test]
    async fn two_hundred_joins_in_a_burst_give_each_member_one_channel() {
        let Some(t) = T::new(891).await else { return };
        server(&t, json!({"max_open": 200})).await;
        // Far from the ids other tests use: the rows are keyed by channel id.
        t.set(|m| m.next_channel = t.base + 10_000_000);
        let g = t.g(0).get();
        let users: Vec<u64> = (0..200).map(|i| member(&t, i)).collect();
        let before = t.calls("");
        for u in &users {
            voice(&t, *u, Some(CREATE)).await;
        }
        wait_for(&t, 200).await;
        // The last member's panel comes after their row.
        for _ in 0..4800 {
            if t.calls("POST /channels/") >= 200 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        // What a burst costs is counted in calls, not in time: the member, the create channel, the new
        // channel, the move and the panel.
        assert_eq!(t.calls("") - before, 5 * 200, "a member costs more calls");
        let rows = store::of_guild(&t.app.pool, g as i64).await.unwrap();
        let owners: HashSet<i64> = rows.iter().map(|r| r.owner_id).collect();
        let channels: HashSet<i64> = rows.iter().map(|r| r.channel_id).collect();
        assert_eq!(
            (owners.len(), channels.len()),
            (200, 200),
            "no duplicate channel"
        );
        assert_eq!(t.calls(&format!("POST /guilds/{g}/channels")), 200);
        t.cleanup().await;
    }

    #[test]
    fn a_new_channel_is_shut_to_everyone_and_open_to_the_owner_and_brim() {
        let src = [
            ow(10, PermissionOverwriteType::Role, IN, Permissions::empty()),
            ow(5, PermissionOverwriteType::Member, IN, Permissions::empty()),
        ];
        let v = overwrites(10, &src, (true, true), (1, 7, &[]), None);
        let e = find(&v, 10);
        assert!(e.deny.contains(IN) && !e.allow.intersects(IN));
        assert!(find(&v, 7).allow.contains(IN));
        assert!(find(&v, 1).allow.contains(ME));
        assert!(
            v.iter().all(|o| o.id.get() != 5),
            "a member of the create channel is not copied"
        );
    }

    #[test]
    fn a_role_that_let_members_in_loses_it_and_the_staff_role_keeps_it() {
        let src = [
            ow(20, PermissionOverwriteType::Role, IN, Permissions::empty()),
            ow(21, PermissionOverwriteType::Role, IN, Permissions::empty()),
        ];
        let v = overwrites(10, &src, (true, true), (1, 7, &[]), Some(21));
        assert!(!find(&v, 20).allow.intersects(IN));
        assert!(find(&v, 21).allow.contains(IN));
        // @everyone is shut even when the create channel had no entry for it.
        assert!(find(&v, 10).deny.contains(IN));
    }

    #[test]
    fn unlock_and_show_give_back_what_the_create_channel_allowed() {
        let src = [ow(
            10,
            PermissionOverwriteType::Role,
            IN,
            Permissions::empty(),
        )];
        let open = overwrites(10, &src, (false, false), (1, 7, &[]), None);
        assert_eq!(find(&open, 10).allow, IN);
        let locked = overwrites(10, &src, (true, false), (1, 7, &[]), None);
        assert!(find(&locked, 10).deny.contains(CONNECT) && !find(&locked, 10).deny.contains(VIEW));
        assert!(find(&locked, 10).allow.contains(VIEW));
    }

    #[test]
    fn an_invited_member_comes_in_and_a_removed_member_cannot() {
        let v = overwrites(
            10,
            &[],
            (true, true),
            (1, 7, &[(30, true), (31, false)]),
            None,
        );
        assert!(find(&v, 30).allow.contains(IN));
        assert_eq!(find(&v, 31).deny, CONNECT);
        assert!(find(&v, 31).allow.is_empty());
    }
}
