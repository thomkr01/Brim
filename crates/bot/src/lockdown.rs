//! Runs automod lockdown plans against Discord and restores them from the stored snapshot.
use anyhow::Result;
use brim_automod::{
    discord_api::MAX_INVITE_PAUSE_MS,
    lockdown::{
        hide_allowed, lock_channel, lock_ops, missing, names_and, own as own_perms, plan,
        unlock_ops, JoinLock, LockKind, Op, Plan, RoleInfo, Snapshot, There, Who, SILENCE,
    },
    store,
};
use serde_json::json;
use twilight_model::{
    channel::ChannelType,
    guild::{audit_log::AuditLogEventType, Permissions},
    http::permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
    id::{
        marker::{ChannelMarker, GuildMarker, RoleMarker, UserMarker},
        Id,
    },
};

use crate::{
    app::{now_secs, App, GuildCfg},
    events::send_log,
};
use brim_logging::{
    embed::{self, ALERT, ARROW, BLUE, DONE, GREEN, NO, RED, YES},
    emoji::{ANNOUNCE, LOCK, MODERATOR, RUNNING, UNLOCK},
    Log, LogKind,
};
use std::time::{Duration, Instant};
use twilight_model::channel::message::Embed;
use twilight_model::channel::permission_overwrite::PermissionOverwriteType as ModelOverwriteType;

/// Runs one op. A channel it makes is saved in `snap` at once.
async fn exec(app: &App, gid: Id<GuildMarker>, op: &Op, snap: &mut Snapshot) -> Result<()> {
    match op {
        Op::SetRolePerms { role, perms } => {
            crate::verify::given::mark_own(gid, *role);
            let perms = Permissions::from_bits_retain(*perms);
            app.http
                .update_role(gid, Id::new(*role))
                .permissions(perms)
                .await?;
        }
        Op::Overwrite { channel, role } => {
            let (allow, deny) = snap.locked_overwrite(*channel, *role);
            put_overwrite(app, gid, (*channel, *role), allow, deny).await?;
        }
        Op::CreateLockedChannel => {
            // @everyone may read it but not write, so members see why the server went quiet.
            let everyone = twilight_model::channel::permission_overwrite::PermissionOverwrite {
                id: gid.cast(),
                kind: ModelOverwriteType::Role,
                allow: Permissions::VIEW_CHANNEL | Permissions::READ_MESSAGE_HISTORY,
                deny: Permissions::SEND_MESSAGES,
            };
            // An earlier try that got no answer may have made it.
            let (first, made) = match snap.notice_since {
                Some(since) => match notices(app, gid, since).await {
                    Ok(all) => (false, all.first().copied()),
                    // Brim may not read who made it: a second one does less harm than none.
                    Err(e) if crate::http_err::refused(&e) => (false, None),
                    Err(e) => return Err(e),
                },
                None => {
                    let all = crate::live::channels(app, gid, &[]).await?;
                    let newest = all.iter().map(|c| c.id.get()).max();
                    snap.notice_since = Some(newest.unwrap_or_default());
                    if let Err(e) = save_snapshot(app, gid, snap).await {
                        snap.notice_since = None;
                        return Err(e);
                    }
                    (true, None)
                }
            };
            let ch = match made {
                Some(id) => Id::new(id),
                None => {
                    let access = crate::make::own(&[everyone]);
                    let kind = ChannelType::GuildText;
                    crate::make::channel(app, gid, NOTICE_NAME, kind, access, json!({})).await?
                }
            };
            snap.locked_channel = Some(ch.get());
            if first {
                snap.notice_since = None;
            }
            save_snapshot(app, gid, snap).await?;
            crate::http_err::best_effort(
                post_notice(app, ch, &locked_notice(app, gid, &[]).await).await,
                "post the lock notice",
            );
        }
        Op::PauseInvites => {
            let now = now_secs() * 1000;
            app.api
                .pause_invites(gid.get(), Some((now, now + MAX_INVITE_PAUSE_MS)))
                .await?;
        }
    }
    Ok(())
}

/// The name of the blind lock's channel, where @everyone reads why the server went quiet.
const NOTICE_NAME: &str = "server-locked";

/// The blind lock's channels that Discord has and that are newer than the channel `since`. The audit
/// log must name Brim as the maker: staff may have a channel with that name too.
async fn notices(app: &App, gid: Id<GuildMarker>, since: u64) -> Result<Vec<u64>> {
    let all = app.http.guild_channels(gid).await?.models().await?;
    let named = |c: &&Channel| {
        c.kind == ChannelType::GuildText
            && c.id.get() > since
            && c.name.as_deref() == Some(NOTICE_NAME)
    };
    let mut found: Vec<u64> = all.iter().filter(named).map(|c| c.id.get()).collect();
    if found.is_empty() {
        return Ok(found);
    }
    let made = AuditLogEventType::ChannelCreate;
    let log = app.http.audit_log(gid).action_type(made).user_id(app.me);
    let log = log.limit(100).await?.model().await?.entries;
    found.retain(|c| {
        let mut all = log.iter();
        all.any(|e| {
            e.action_type == made
                && e.user_id == Some(app.me)
                && e.target_id.is_some_and(|t| t.get() == *c)
        })
    });
    Ok(found)
}

/// Saves what changed in the snapshot of a lock.
async fn save_snapshot(app: &App, gid: Id<GuildMarker>, snap: &Snapshot) -> Result<()> {
    let r = store::update_lock(&app.pool, gid.get(), snap).await;
    forget_locks(gid.get());
    Ok(r?)
}

async fn put_overwrite(
    app: &App,
    gid: Id<GuildMarker>,
    (channel, role): (u64, u64),
    allow: u64,
    deny: u64,
) -> Result<()> {
    crate::verify::given::mark_own(gid, channel);
    let o = PermissionOverwrite {
        id: Id::new(role),
        kind: PermissionOverwriteType::Role,
        allow: Some(Permissions::from_bits_retain(allow)),
        deny: Some(Permissions::from_bits_retain(deny)),
    };
    crate::live::put_overwrite(app, gid, Id::new(channel), &o, None).await?;
    Ok(())
}

/// The longest timed lock: 30 days.
const MAX_LOCK_SECS: i64 = 30 * 86_400;

/// Locks the guild unless an active lock already covers the same part (its snapshot would save
/// locked perms). The lock lifts itself after `secs`. The timer is queued before any lock step runs, so a
/// lock that a restart cut off and [`resume`] finished still ends on time.
pub async fn lock_for(
    app: &App,
    gid: Id<GuildMarker>,
    kind: LockKind,
    secs: Option<i64>,
) -> Result<bool> {
    lock_marked(app, gid, kind, secs, &mut false, For::Asked("staff")).await
}

/// Who a lock is for ([`lock_marked`]).
#[derive(Clone, Copy)]
pub(crate) enum For<'a> {
    /// Whoever asked for it now, by the cause that the stats count.
    Asked(&'static str),
    /// Panic mode: the key that marks the lock as its own (`panic::own_lock`).
    Panic(&'a str),
    /// The scheduled job with this id, and the cause. An unlock that took the job away ended what
    /// it was for.
    Job(i64, &'static str),
}

impl For<'_> {
    /// The cause of this lock in the stats.
    fn cause(self) -> &'static str {
        match self {
            For::Asked(cause) | For::Job(_, cause) => cause,
            For::Panic(_) => "panic",
        }
    }
}

/// [`lock_for`] for a job. Once the lock is saved, or meets one that Discord cut off, its `finish`
/// job owns the rest: the job that asked is done, so its next try never locks a server that staff
/// unlocked meanwhile.
pub(crate) async fn lock_job(
    app: &App,
    gid: Id<GuildMarker>,
    kind: LockKind,
    secs: Option<i64>,
    who: For<'_>,
) -> Result<bool> {
    let mut saved = false;
    let e = match lock_marked(app, gid, kind.clone(), secs, &mut saved, who).await {
        Ok(locked) => return Ok(locked),
        Err(e) => e,
    };
    if !saved && !is_cut(app, gid, &kind).await? {
        return Err(e);
    }
    tracing::warn!(?e, "a lock was cut off, its own job finishes it");
    Ok(saved)
}

/// Whether Discord cut off a lock of this part that is still not finished.
pub(crate) async fn is_cut(app: &App, gid: Id<GuildMarker>, kind: &LockKind) -> Result<bool> {
    let cut = store::locking(&app.pool, gid.get()).await?;
    let mut cut = cut.iter().filter_map(|s| s.kind.as_ref());
    Ok(cut.any(|k| k.overlaps(kind)))
}

/// [`lock_for`] that sets `saved` once this call saved its snapshot: an error after that leaves a
/// (half applied) lock of this call's, an error before it leaves none. A saved lock is counted here,
/// once, also when it is cut off and finished later. For panic mode it marks the lock as panic's
/// own right after its snapshot is saved, while no other lock or unlock of the guild can run: an
/// unlock or a second lock then always sees the mark.
pub(crate) async fn lock_marked(
    app: &App,
    gid: Id<GuildMarker>,
    kind: LockKind,
    secs: Option<i64>,
    saved: &mut bool,
    who: For<'_>,
) -> Result<bool> {
    // A typed or dashboard duration has no upper bound; a huge one would overflow the end time.
    let secs = secs.map(|s| s.min(MAX_LOCK_SECS));
    if lock_thread(app, gid, &kind, true).await? {
        // A thread lock keeps no snapshot, but its timer still lifts it. An older timer would lift
        // this newer lock, so it goes first.
        forget_timers(app, gid, &kind).await;
        if let Some(d) = secs {
            let job = serde_json::json!({ "lock": kind });
            brim_core::jobs::enqueue(&app.pool, gid.get() as i64, "unlock", job, now_secs() + d)
                .await?;
        }
        count(app, gid, "lockdown", who.cause(), 1);
        return Ok(true);
    }
    // A lock of the server is protection (`protect::why`): Edit in Discord ends. A lock of one
    // channel is none.
    if !matches!(kind, LockKind::Channel(_)) {
        crate::discord_edit::protection(app, gid).await;
    }
    // Held until the lock is applied: a second lock waits, then sees this one as active.
    let _one = exclusive(app, gid).await;
    if let For::Job(id, _) = who {
        let there = "SELECT EXISTS(SELECT 1 FROM scheduled_jobs WHERE id = $1)";
        let there: bool = sqlx::query_scalar(there)
            .bind(id)
            .fetch_one(&app.pool)
            .await?;
        if !there {
            return Ok(false);
        }
    }
    keep_stopped(app, gid).await?;
    // A lock of this part that Discord or a restart cut off is no reason to do nothing: it is
    // finished first (the retry of a failed lock job, or a second press).
    let finished = finish_cut(app, gid, Some(&kind)).await?;
    // What is left of a refused unlock is no lock: this one takes its saved values over.
    let snaps = store::locks(&app.pool, gid.get()).await?;
    let (mut left, snaps): (Vec<_>, Vec<_>) = snaps.into_iter().partition(|s| s.is_left());
    let active: Vec<LockKind> = snaps.iter().filter_map(|s| s.kind.clone()).collect();
    // The channel overwrites active locks hold: a second lock on one would save its locked state
    // as the one to give back, and the unlocks would undo each other.
    let held: Vec<(u64, u64)> = snaps
        .iter()
        .flat_map(|s| s.channel_denies.iter().copied())
        .collect();
    // A combined lock takes the parts no active lock has; its timer names what it took. A lock
    // that this call did not make gets no end from it.
    let Some(kind) = kind.rest(&active) else {
        return Ok(finished && secs.is_none());
    };
    // A channel a blind lock hid is locked already.
    if matches!(kind, LockKind::Channel(c) if held.iter().any(|h| h.0 == c)) {
        return Ok(false);
    }
    let (mut plan, live) = plan_now(app, gid, &kind, (&snaps, &left), &held).await?;
    left.iter_mut().for_each(|l| plan.snapshot.take_over(l));
    let ops = lock_ops(&plan.snapshot, &live);
    // Saved first so a failure halfway can still be unlocked exactly, or finished after a restart.
    let timer = secs.and_then(|d| {
        let at = chrono::DateTime::from_timestamp(now_secs() + d, 0)?;
        Some((json!({ "lock": kind }), at))
    });
    let r = store::save_lock_over(&app.pool, gid.get(), &plan.snapshot, &left, timer).await;
    forget_locks(gid.get());
    r?;
    *saved = true;
    count(app, gid, "lockdown", who.cause(), 1);
    if let For::Panic(key) = who {
        crate::panic::own_lock(app, gid, key, true).await;
    }
    let done = apply(app, gid, plan.snapshot, ops).await;
    tell_above(app, gid, &plan.above).await;
    tell_visible(app, gid, &plan.visible).await;
    if done.is_err() {
        tell_kept(app, gid, plan.kept, &[]).await;
        finish_later(app, gid, &kind).await?;
    }
    locked(app, gid, &kind, plan.kept, &done?).await?;
    Ok(true)
}

/// When Brim goes on with a lock that Discord cut off.
const FINISH_AGAIN: i64 = 60;

/// Queues [`finish`] for a lock of `kind`: no caller of a lock tries it again.
async fn finish_later(app: &App, gid: Id<GuildMarker>, kind: &LockKind) -> Result<()> {
    let job = json!({ "finish": kind });
    let at = now_secs() + FINISH_AGAIN;
    brim_core::jobs::enqueue(&app.pool, gid.get() as i64, "lock", job, at).await?;
    Ok(())
}

/// The job for a lock that Discord cut off: finishes what is still cut off.
pub(crate) async fn finish(app: &App, gid: Id<GuildMarker>) -> Result<bool> {
    let _one = exclusive(app, gid).await;
    finish_cut(app, gid, None).await
}

/// Finishes the guild's locks that were cut off, those of `part` or all; whether there was one.
/// Run under [`exclusive`].
async fn finish_cut(app: &App, gid: Id<GuildMarker>, part: Option<&LockKind>) -> Result<bool> {
    let mut found = false;
    for cut in store::locking(&app.pool, gid.get()).await? {
        let Some(k) = &cut.kind else { continue };
        if part.is_some_and(|p| !k.overlaps(p)) {
            continue;
        }
        let refused = resume_one(app, gid, &cut).await?;
        locked(app, gid, k, 0, &refused).await?;
        found = true;
    }
    Ok(found)
}

/// What follows a lock that is on: its logs, and members out of the temporary voice channels.
/// `kept` and `refused`: what it had to leave.
async fn locked(
    app: &App,
    gid: Id<GuildMarker>,
    kind: &LockKind,
    kept: u64,
    refused: &[String],
) -> Result<()> {
    announce(app, gid, state_log(false)).await;
    tell_kept(app, gid, kept, refused).await;
    // The same "Lock voice too" switch as the plan: with it off, voice stays open, temporary voice too.
    if kind.covers().0
        && app
            .cfg(gid.get())
            .await
            .map(|c| c.lockdown_prefs.voice)
            .unwrap_or(true)
    {
        // Temporary voice channels: everyone inside is disconnected, by a job that survives a restart.
        brim_core::jobs::enqueue_once(
            &app.pool,
            gid.get() as i64,
            brim_core::temp_voice::DISCONNECT_JOB,
            now_secs(),
        )
        .await?;
    }
    Ok(())
}

/// Logs the permissions a lock left (`kept`) and the roles and channels it could not change.
async fn tell_kept(app: &App, gid: Id<GuildMarker>, kept: u64, refused: &[String]) {
    let logs = [
        (kept != 0).then(|| kept_log(kept)),
        (!refused.is_empty()).then(|| refused_log(refused)),
    ];
    for log in logs.into_iter().flatten() {
        if let Err(e) = send_log(app, gid.get(), LogKind::Server, log).await {
            tracing::warn!(?e, "could not log what a lock left");
        }
    }
}

/// Logs the staff roles that cannot write during the lock (`Plan::above`).
async fn tell_above(app: &App, gid: Id<GuildMarker>, above: &[u64]) {
    if above.is_empty() {
        return;
    }
    if let Err(e) = send_log(app, gid.get(), LogKind::Server, above_log(above)).await {
        tracing::warn!(?e, "could not log the staff roles above Brim");
    }
}

/// Logs the channels that members go on seeing (`Plan::visible`).
async fn tell_visible(app: &App, gid: Id<GuildMarker>, channels: &[u64]) {
    if channels.is_empty() {
        return;
    }
    if let Err(e) = send_log(app, gid.get(), LogKind::Server, visible_log(channels)).await {
        tracing::warn!(?e, "could not log the channels a lock left visible");
    }
}

/// Counts a lock or unlock (`what`) in the stats, by its cause: `staff`, `timer`, `panic`,
/// `join_raid`, `automod` or `discord_automod`.
fn count(app: &App, gid: Id<GuildMarker>, what: &'static str, cause: &str, n: usize) {
    brim_core::stats::spawn(&app.pool, gid.get() as i64, what, cause, n as i64, None);
}

/// Lock and unlock of one guild run one at a time. The dashboard only queues jobs and this bot
/// runs one process, so an in-process lock covers every writer of `lock_snapshots`.
pub(crate) async fn exclusive(app: &App, gid: Id<GuildMarker>) -> tokio::sync::OwnedMutexGuard<()> {
    lock_of(app, gid).lock_owned().await
}

fn lock_of(app: &App, gid: Id<GuildMarker>) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    let mut all = app.lock_ops.lock().unwrap();
    all.entry(gid.get()).or_default().clone()
}

/// The roles a lock reads: each with its live permissions.
struct Seen {
    cfg: std::sync::Arc<GuildCfg>,
    main: Vec<u64>,
    staff: Vec<u64>,
    /// The roles Brim wears, its own role first.
    worn: Vec<u64>,
    roles: Vec<RoleInfo>,
}

async fn seen(app: &App, gid: Id<GuildMarker>) -> Result<Seen> {
    let cfg = app.cfg(gid.get()).await?;
    let roles = crate::hierarchy::ranked(gid, app.http.roles(gid).await?.models().await?);
    let mine = app.http.guild_member(gid, app.me).await?.model().await?;
    let mut roles: Vec<RoleInfo> = roles
        .iter()
        .map(|r| RoleInfo {
            id: r.id.get(),
            perms: r.permissions.bits(),
            position: r.position as i32,
            managed: r.managed,
        })
        .collect();
    roles.sort_by_key(|r| r.position);
    let mut worn: Vec<&RoleInfo> = roles
        .iter()
        .filter(|r| mine.roles.iter().any(|m| m.get() == r.id))
        .collect();
    worn.sort_by_key(|r| std::cmp::Reverse((r.managed, r.position)));
    let worn = worn.into_iter().map(|r| r.id).collect();
    let staff = brim_core::permits::all_staff_roles(&app.pool, gid.get() as i64).await?;
    Ok(Seen {
        main: cfg.lockdown.main_roles.iter().map(|r| r.get()).collect(),
        staff: staff.into_iter().map(|s| s as u64).collect(),
        worn,
        roles,
        cfg,
    })
}

impl Seen {
    fn who(&self) -> Who<'_> {
        Who {
            main: &self.main,
            staff: &self.staff,
            brim: &self.worn,
        }
    }

    /// The roles as they are without `locks`.
    fn without<'a>(&self, locks: impl Iterator<Item = &'a Snapshot> + Clone) -> Vec<RoleInfo> {
        let mut roles = self.roles.clone();
        for r in &mut roles {
            let locks = locks.clone();
            r.perms = locks.fold(r.perms, |p, l| l.unlocked_role(r.id, p));
        }
        roles
    }

    /// Every role that is not Administrator among the staff roles.
    fn staff_in(&self, roles: &[RoleInfo]) -> Vec<(u64, u64)> {
        let admin = Permissions::ADMINISTRATOR.bits();
        let staff = roles.iter().filter(|r| self.staff.contains(&r.id));
        staff
            .filter(|r| r.perms & admin == 0)
            .map(|r| (r.id, r.perms))
            .collect()
    }

    /// The server a lock sees when its roles are `roles`, still with no channels.
    fn there<'a>(
        &'a self,
        gid: Id<GuildMarker>,
        roles: &[RoleInfo],
        staff: &'a [(u64, u64)],
    ) -> There<'a> {
        let perms = |of: &dyn Fn(&RoleInfo) -> bool| {
            let all = roles.iter().filter(|r| of(r));
            all.fold(0, |a, r| a | r.perms)
        };
        let brim = perms(&|r| r.id == gid.get() || self.worn.contains(&r.id));
        There {
            guild: gid.get(),
            main: &self.main,
            everyone: perms(&|r| r.id == gid.get()),
            members: perms(&|r| self.main.contains(&r.id)),
            staff,
            // An Administrator sees every channel, whatever it denies.
            brim: match brim & Permissions::ADMINISTRATOR.bits() {
                0 => &self.worn,
                _ => &[],
            },
            channels: &[],
            overwrites: &[],
            held: &[],
            synced: &[],
        }
    }
}

type Channel = twilight_model::channel::Channel;

fn ids_of(channels: &[Channel]) -> Vec<u64> {
    let all = channels.iter();
    all.filter(|c| c.kind != ChannelType::GuildCategory)
        .map(|c| c.id.get())
        .collect()
}

/// (channel, its category) of the channels that have the overwrites of their category.
fn synced(channels: &[Channel]) -> Vec<(u64, u64)> {
    let ows = |c: &Channel| {
        let all = c.permission_overwrites.iter().flatten();
        let mut all: Vec<_> = all
            .map(|o| (o.id.get(), o.allow.bits(), o.deny.bits()))
            .collect();
        all.sort_unstable();
        all
    };
    let of = |c: &Channel| {
        let parent = channels.iter().find(|p| Some(p.id) == c.parent_id)?;
        (ows(parent) == ows(c)).then_some((c.id.get(), parent.id.get()))
    };
    channels.iter().filter_map(of).collect()
}

/// (channel, role, allow, deny) of every role overwrite.
fn role_overwrites(channels: &[Channel]) -> Vec<(u64, u64, u64, u64)> {
    let of = |c: &Channel| {
        let id = c.id.get();
        let all = c.permission_overwrites.iter().flatten();
        all.filter(|o| o.kind == ModelOverwriteType::Role)
            .map(move |o| (id, o.id.get(), o.allow.bits(), o.deny.bits()))
            .collect::<Vec<_>>()
    };
    channels.iter().flat_map(of).collect()
}

/// The lock plan for the guild as it is now, and its live (role, permissions). `on` are the active
/// locks and `held` their channel overwrites: a blind lock leaves those as they are (a channel lock
/// keeps such a channel read-only). `left` is what refused unlocks still have to put back: the plan
/// saves the server without it.
async fn plan_now(
    app: &App,
    gid: Id<GuildMarker>,
    kind: &LockKind,
    (on, left): (&[Snapshot], &[Snapshot]),
    held: &[(u64, u64)],
) -> Result<(Plan, Vec<(u64, u64)>)> {
    let seen = seen(app, gid).await?;
    let cfg = &seen.cfg;
    let (whole, _, _) = kind.covers();
    // In one channel, what the other active locks took from a role counts: it comes back while
    // this lock lasts.
    let one = matches!(kind, LockKind::Channel(_));
    let roles = seen.without(left.iter().chain(on.iter().filter(|_| one)));
    let mut plan = plan(
        kind,
        gid.get(),
        seen.who(),
        &roles,
        cfg.lockdown_prefs.voice,
    );
    let live: Vec<(u64, u64)> = seen.roles.iter().map(|r| (r.id, r.perms)).collect();
    for r in &mut plan.snapshot.role_perms {
        let now = live.iter().find(|l| l.0 == r.0).map_or(0, |l| l.1);
        let masks = &plan.snapshot.masks;
        r.1 = now | (r.1 & masks.iter().find(|m| m.0 == r.0).map_or(0, |m| m.1));
    }
    // The quarantine channel lets the quarantine role send, which taking Send from the main roles
    // does not reach: a lock of the channels makes it read only there too, and the unlock puts the
    // overwrite back.
    let quarantine = cfg
        .antinuke
        .quarantine_channel
        .zip(cfg.antinuke.quarantine_role)
        .map(|(c, r)| (c.get(), r.get()))
        .filter(|&(c, _)| whole || *kind == LockKind::Channel(c));
    let mut channels = match (kind, quarantine) {
        (LockKind::Channel(c), _) => vec![app.http.channel(Id::new(*c)).await?.model().await?],
        // A failed read must not stop the lock: it then takes View from the roles only, and
        // leaves the quarantine channel.
        (LockKind::Blind, _) => match crate::live::channels(app, gid, &[]).await {
            Ok(all) => all,
            Err(e) => {
                tracing::warn!(?e, "reading the channels for a blind lock failed");
                vec![]
            }
        },
        (_, Some((c, _))) => match app.http.channel(Id::new(c)).await {
            Ok(r) => vec![r.model().await?],
            Err(e) => {
                tracing::warn!(?e, "reading the quarantine channel for a lock failed");
                vec![]
            }
        },
        _ => vec![],
    };
    let synced = synced(&channels);
    channels_without(&mut channels, left);
    let (ids, staff) = (ids_of(&channels), seen.staff_in(&roles));
    let there = There {
        channels: &ids,
        overwrites: &role_overwrites(&channels),
        held,
        synced: &synced,
        ..seen.there(gid, &roles, &staff)
    };
    match *kind {
        LockKind::Channel(c) => lock_channel(&mut plan, c, there),
        LockKind::Blind => {
            let door = cfg.verification.channel.map(|c| c.get());
            hide_allowed(&mut plan, door, there);
        }
        _ => {}
    }
    if let Some(q) = quarantine.filter(|q| {
        ids.contains(&q.0) && !held.contains(q) && !plan.snapshot.channel_denies.contains(q)
    }) {
        there.deny(&mut plan, q.0, q.1, SILENCE);
    }
    plan.snapshot.invites_paused &= cfg.lockdown_prefs.pause_invites;
    // So the unlock lifts only the pause the lock set. A failed read must not stop the lock.
    if plan.snapshot.invites_paused {
        let read = tokio::time::timeout(Duration::from_secs(2), app.api.pauses(gid.get())).await;
        match read {
            Ok(Ok(p)) => plan.snapshot.prior_pauses = p,
            Ok(Err(e)) => tracing::warn!(?e, "reading the invite pause before a lock failed"),
            Err(_) => tracing::warn!("reading the invite pause before a lock took over 2 s"),
        }
    }
    Ok((plan, live))
}

/// (role, permission bits, managed by Discord): what a lock of `kind` would take from the roles as
/// they are without the locks `on`.
pub(crate) async fn would_take(
    app: &App,
    gid: Id<GuildMarker>,
    kind: &LockKind,
    on: &[Snapshot],
) -> Result<Vec<(u64, u64, bool)>> {
    let seen = seen(app, gid).await?;
    let voice = seen.cfg.lockdown_prefs.voice;
    let roles = seen.without(on.iter());
    let s = plan(kind, gid.get(), seen.who(), &roles, voice).snapshot;
    let takes = |r: &RoleInfo| (r.id, r.perms & !s.locked_role(r.id, r.perms), r.managed);
    let taken = roles.iter().map(takes);
    Ok(taken.filter(|t| t.1 != 0).collect())
}

/// Puts these overwrites (channel, role, allow, deny) of roles that a restore made again on their
/// channels. One that a lock holds is left to the lock, and in a channel that is locked by itself no
/// role may write. Returns the channels it changed; what fails is only logged.
pub(crate) async fn give_back(
    app: &App,
    gid: Id<GuildMarker>,
    all: Vec<(u64, u64, u64, u64)>,
) -> Vec<u64> {
    let mut changed = vec![];
    for (channel, role, allow, deny) in all {
        let r = async {
            // For each write alone: a new lock waits for one write at most, and the next write sees it.
            let _one = exclusive(app, gid).await;
            let mut locks = store::locks(&app.pool, gid.get()).await?;
            locks.retain(|s| !s.is_left());
            let held = |s: &Snapshot| s.channel_denies.contains(&(channel, role));
            if locks.iter().any(held) {
                return Ok(false);
            }
            let shut = |s: &Snapshot| s.kind == Some(LockKind::Channel(channel));
            let allow = match locks.iter().any(shut) {
                true => allow & !SILENCE,
                false => allow,
            };
            put_overwrite(app, gid, (channel, role), allow, deny).await?;
            anyhow::Ok(true)
        };
        match r.await {
            Ok(true) => changed.push(channel),
            Ok(false) => {}
            Err(e) => {
                tracing::warn!(?e, %gid, channel, role, "giving a role made again its channel failed")
            }
        }
    }
    changed
}

/// Channels a restore or a nuke revert made again (`made`), or gave a role back, while a blind lock
/// is on: those a main
/// role sees by its own overwrite are hidden as the lock hid the others, and saved in its
/// snapshot, so the unlock puts them back (P14). A server lock takes its bits from the roles, so a
/// new channel is locked already.
pub(crate) async fn lock_new_channels(app: &App, gid: Id<GuildMarker>, made: &[u64]) -> Result<()> {
    if made.is_empty() {
        return Ok(());
    }
    let _one = exclusive(app, gid).await;
    let snaps = store::locks(&app.pool, gid.get()).await?;
    let blind = |s: &&Snapshot| s.kind == Some(LockKind::Blind) && !s.is_left();
    let Some(snap) = snaps.iter().find(blind).cloned() else {
        return Ok(());
    };
    // The overwrites other locks hold, as at the lock: one lock never saves another's state.
    let held: Vec<(u64, u64)> = snaps
        .iter()
        .filter(|s| s.kind != Some(LockKind::Blind) && !s.is_left())
        .flat_map(|s| s.channel_denies.iter().copied())
        .collect();
    let seen = seen(app, gid).await?;
    // A restore also names the roles it made.
    let role = |id: &u64| seen.roles.iter().any(|r| r.id == *id);
    let rooms: Vec<u64> = made.iter().copied().filter(|id| !role(id)).collect();
    let mut channels = crate::live::channels(app, gid, &rooms).await?;
    let synced = synced(&channels);
    channels.retain(|c| made.contains(&c.id.get()));
    // Staff keep their channels, as at the lock (the permissions before the lock).
    let roles = seen.without(snaps.iter());
    let staff = seen.staff_in(&roles);
    let known = snap.channel_denies.clone();
    let mut plan = Plan {
        own: own_perms(&LockKind::Blind, gid.get(), seen.who(), &seen.roles),
        snapshot: snap,
        ..Default::default()
    };
    let there = There {
        channels: &ids_of(&channels),
        overwrites: &role_overwrites(&channels),
        held: &held,
        synced: &synced,
        ..seen.there(gid, &roles, &staff)
    };
    let door = seen.cfg.verification.channel.map(|c| c.get());
    hide_allowed(&mut plan, door.filter(|d| made.contains(d)), there);
    let mut ops = lock_ops(&plan.snapshot, &[]);
    ops.retain(
        |o| matches!(o, Op::Overwrite { channel, role } if !known.contains(&(*channel, *role))),
    );
    if ops.is_empty() {
        return Ok(());
    }
    // Saved before the calls, as a lock is: an unlock after a failure still puts them back. An
    // update, not a new save: the lock keeps its age. It counts as cut off until all is hidden, and
    // one that was cut off before stays so.
    let cut = store::locking(&app.pool, gid.get()).await?;
    let cut = cut.iter().any(|s| s.kind == Some(LockKind::Blind));
    let r = store::update_lock(&app.pool, gid.get(), &plan.snapshot).await;
    forget_locks(gid.get());
    r?;
    store::lock_cut(&app.pool, gid.get(), &plan.snapshot).await?;
    let refused = match run_ops(app, gid, &mut plan.snapshot, ops).await {
        Ok(refused) => refused,
        Err(e) => {
            finish_later(app, gid, &LockKind::Blind).await?;
            return Err(e);
        }
    };
    if !cut {
        store::lock_done(&app.pool, gid.get(), &plan.snapshot).await?;
    }
    tell_kept(app, gid, 0, &refused).await;
    Ok(())
}

/// Runs the ops of a saved lock ([`run_ops`]), then marks it done.
async fn apply(
    app: &App,
    gid: Id<GuildMarker>,
    mut snap: Snapshot,
    ops: Vec<Op>,
) -> Result<Vec<String>> {
    let refused = run_ops(app, gid, &mut snap, ops).await?;
    store::lock_done(&app.pool, gid.get(), &snap).await?;
    Ok(refused)
}

/// A step in the verification channel, the one channel that a lock leaves open to @everyone. It can
/// have the overwrites of its category, so its steps come after those of the category.
fn on_door(gid: Id<GuildMarker>, snap: &Snapshot, op: &Op) -> bool {
    matches!(op, Op::Overwrite { channel, .. } if snap.shown_in(*channel, gid.get()).is_some())
}

/// Runs ops of a saved lock. Every op is safe to run twice. One role or
/// channel that fails never stops the others: what Discord refuses is returned by name. What failed
/// for another reason (Discord did not answer) runs a second time at the end; when that fails too,
/// the lock stays marked as cut off and the next try finishes it.
async fn run_ops(
    app: &App,
    gid: Id<GuildMarker>,
    snap: &mut Snapshot,
    mut ops: Vec<Op>,
) -> Result<Vec<String>> {
    let (mut refused, mut failed) = (vec![], None);
    let door: Vec<Op> = ops
        .iter()
        .filter(|o| on_door(gid, snap, o))
        .cloned()
        .collect();
    for _ in 0..2 {
        failed = None;
        let mut again = vec![];
        for op in ops {
            let Err(e) = exec(app, gid, &op, snap).await else {
                continue;
            };
            tracing::warn!(?e, ?op, "a lock step failed");
            if crate::http_err::gone_any(&e) {
                continue;
            }
            if crate::http_err::refused(&e) {
                refused.push(match op {
                    Op::SetRolePerms { role, .. } => format!("<@&{role}>"),
                    Op::Overwrite { channel, .. } => format!("<#{channel}>"),
                    Op::CreateLockedChannel => "#server-locked".into(),
                    Op::PauseInvites => "the invites".into(),
                });
                continue;
            }
            failed = Some(e);
            again.push(op);
        }
        ops = again;
        if ops.is_empty() {
            break;
        }
        // A category that is written late changes the verification channel in it once more.
        if ops.iter().any(|o| matches!(o, Op::Overwrite { .. })) {
            ops.retain(|o| !door.contains(o));
            ops.extend(door.iter().cloned());
        }
    }
    // The invite pause is a side step with answers of its own kind: it holds up no lock.
    if let Some(e) = failed.filter(|_| ops != [Op::PauseInvites]) {
        return Err(e);
    }
    refused.dedup();
    Ok(refused)
}

/// Finishes the unlocks that stopped halfway while Brim ran ([`store::stopped_unlocks`]): nothing
/// else ends them, and a setup waits for their end.
pub async fn resume_stopped(app: &App) -> Result<()> {
    for guild in store::stopped_unlocks(&app.pool).await? {
        if let Err(e) = resume_stopped_in(app, Id::new(guild)).await {
            tracing::warn!(?e, guild, "going on with a stopped unlock failed");
        }
    }
    Ok(())
}

/// [`resume_stopped`] in one guild. Nothing while a lock or unlock runs there: the next time does it.
pub(crate) async fn resume_stopped_in(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    match lock_of(app, gid).try_lock_owned() {
        Ok(_one) => keep_stopped(app, gid).await,
        Err(_) => Ok(()),
    }
}

/// What an unlock still had to put back when the database did not take its last write, so newer
/// than the row there. [`keep_stopped`] uses it.
static UNSAVED: std::sync::Mutex<Vec<(u64, Snapshot)>> = std::sync::Mutex::new(vec![]);

fn unsaved(guild: u64, kind: &Option<LockKind>) -> Option<Snapshot> {
    let all = UNSAVED.lock().unwrap();
    let one = all.iter().find(|u| u.0 == guild && u.1.kind == *kind);
    one.map(|u| u.1.clone())
}

fn set_unsaved(guild: u64, kind: &Option<LockKind>, rest: Option<Snapshot>) {
    let mut all = UNSAVED.lock().unwrap();
    all.retain(|u| u.0 != guild || u.1.kind != *kind);
    all.extend(rest.map(|r| (guild, r)));
}

/// Makes each unlock of the guild that stopped halfway one with a part left ([`Snapshot::is_left`]),
/// with the job that tries it again. A lock or unlock takes it over as any other. The unlock noted
/// each step it had done ([`lift`]); an overwrite keeps what somebody changed since
/// ([`Snapshot::keep_locked`]). Run under [`exclusive`], where no other unlock runs.
async fn keep_stopped(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    let stopped = store::unlocking(&app.pool, gid.get()).await?;
    for row in stopped {
        let mut snap = unsaved(gid.get(), &row.kind).unwrap_or(row);
        if !snap.channel_denies.is_empty() {
            let channels = app.http.guild_channels(gid).await?.models().await?;
            snap.keep_locked(&role_overwrites(&channels));
        }
        if let Some(k) = &snap.kind {
            // As in `lift`: the timers of a rest are a newer lock's.
            if !snap.is_left() {
                forget_timers(app, gid, k).await;
            }
            let job = json!({ "lock": k, "left": true });
            brim_core::jobs::enqueue(&app.pool, gid.get() as i64, "unlock", job, now_secs())
                .await?;
        }
        snap.tries = snap.tries.max(1);
        let r = store::keep_lock(&app.pool, gid.get(), &snap).await;
        forget_locks(gid.get());
        r?;
        set_unsaved(gid.get(), &snap.kind, None);
    }
    Ok(())
}

/// Finishes the locks and unlocks a restart cut off. A lock keeps its saved snapshot (the live
/// perms may already be half locked) and runs its ops again.
pub async fn resume(app: &App) -> Result<()> {
    for (guild, snap, unlocking) in store::interrupted(&app.pool).await? {
        // `interrupted` flipped cut-off unlocks back to locked.
        forget_locks(guild);
        let gid = Id::new(guild);
        let r = async {
            if unlocking {
                return match snap.is_left() {
                    true => unlock_left(app, gid, snap.kind.as_ref()).await.map(drop),
                    // Counted when it was claimed, before the restart.
                    false => unlock_for(app, gid, snap.kind.as_ref(), None)
                        .await
                        .map(drop),
                };
            }
            let _one = exclusive(app, gid).await;
            finish_cut(app, gid, snap.kind.as_ref()).await.map(drop)
        };
        if let Err(e) = r.await {
            tracing::warn!(?e, guild, unlocking, "resuming an interrupted lock failed");
            let Some(k) = &snap.kind else { continue };
            // Discord may be down at the start too: a job goes on with it.
            let later = match unlocking {
                true => {
                    let mut job = json!({ "lock": k });
                    match snap.is_left() {
                        true => job["left"] = json!(true),
                        false => job["counted"] = json!(true),
                    }
                    let (db, at) = (&app.pool, now_secs() + FINISH_AGAIN);
                    let job = brim_core::jobs::enqueue(db, guild as i64, "unlock", job, at);
                    job.await.map(drop)
                }
                false => finish_later(app, gid, k).await,
            };
            if let Err(e) = later {
                tracing::warn!(?e, guild, "queueing the interrupted lock failed");
            }
        }
    }
    Ok(())
}

/// Runs what a cut-off lock had not done yet, from its saved snapshot alone: a channel or role made
/// or changed since has nothing there, so the unlock could not restore it. Run under [`exclusive`].
async fn resume_one(app: &App, gid: Id<GuildMarker>, snap: &Snapshot) -> Result<Vec<String>> {
    let live = role_perms(app, gid).await?;
    let mut ops = lock_ops(snap, &live);
    if !snap.channel_denies.is_empty() {
        let channels = app.http.guild_channels(gid).await?.models().await?;
        let all = role_overwrites(&channels);
        ops.retain(|o| match *o {
            _ if on_door(gid, snap, o) => true,
            Op::Overwrite { channel, role } => {
                let (allow, deny) = snap.locked_overwrite(channel, role);
                !all.contains(&(channel, role, allow, deny))
            }
            _ => true,
        });
    }
    apply(app, gid, snap.clone(), ops).await
}

/// (role, permissions) of the guild now.
async fn role_perms(app: &App, gid: Id<GuildMarker>) -> Result<Vec<(u64, u64)>> {
    let roles = app.http.roles(gid).await?.models().await?;
    let all = roles.iter();
    Ok(all.map(|r| (r.id.get(), r.permissions.bits())).collect())
}

/// Threads cannot have permission overwrites, so a channel lock there locks the thread itself.
/// Returns false when `kind` is not a thread's channel lock.
async fn lock_thread(
    app: &App,
    gid: Id<GuildMarker>,
    kind: &LockKind,
    locked: bool,
) -> Result<bool> {
    let LockKind::Channel(c) = *kind else {
        return Ok(false);
    };
    let c = Id::new(c);
    let ch = match app.http.channel(c).await {
        Ok(r) => r.model().await?,
        // Deleted: nothing to open.
        Err(e) if !locked && crate::http_err::gone(&e) => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    // A typed `<#id>` can point anywhere; never touch a channel of another server.
    anyhow::ensure!(
        ch.guild_id == Some(gid),
        "<#{c}> is not a channel of this server"
    );
    if !ch.kind.is_thread() {
        return Ok(false);
    }
    app.http.update_thread(c).locked(locked).await?;
    Ok(true)
}

/// Kinds of the guild's locks, oldest first, also of those whose unlock Discord partly refused
/// (what is left of them can still be lifted). [`holding`] leaves those out.
pub async fn active(app: &App, gid: Id<GuildMarker>) -> Result<Vec<LockKind>> {
    Ok(active_locks(app, gid.get())
        .await?
        .iter()
        .filter_map(|s| s.kind.clone())
        .collect())
}

/// Kinds of the locks that hold now: a new lock of the same part would do nothing.
pub(crate) async fn holding(app: &App, gid: Id<GuildMarker>) -> Result<Vec<LockKind>> {
    let locks = active_locks(app, gid.get()).await?;
    let on = locks.iter().filter(|s| !s.is_left());
    Ok(on.filter_map(|s| s.kind.clone()).collect())
}

/// Guild info whose role permissions include what an active lock saved: a Role lock strips
/// them, and a role it stripped is dangerous again once the lock ends. For every check that judges
/// a role dangerous; a failed lock read fails the check.
pub async fn unlocked_info(
    app: &App,
    gid: Id<GuildMarker>,
) -> Result<std::sync::Arc<crate::hierarchy::GuildInfo>> {
    let info = app.guild_info(gid).await?;
    Ok(with_saved(info, &active_locks(app, gid.get()).await?))
}

/// The active locks of each guild, kept in memory: dangerous-role checks run per join and per
/// audit entry, and a raid is when locks are on. Every lock write in this module forgets the
/// guild (`forget_locks`); a read that raced a forget is not kept (generation).
type LockCache = (
    u64,
    std::collections::BTreeMap<u64, std::sync::Arc<Vec<Snapshot>>>,
);
static LOCKS: std::sync::Mutex<LockCache> =
    std::sync::Mutex::new((0, std::collections::BTreeMap::new()));

pub(crate) async fn active_locks(app: &App, guild: u64) -> Result<std::sync::Arc<Vec<Snapshot>>> {
    let generation = {
        let c = LOCKS.lock().unwrap();
        if let Some(l) = c.1.get(&guild) {
            return Ok(l.clone());
        }
        c.0
    };
    let locks = std::sync::Arc::new(store::locks(&app.pool, guild).await?);
    let mut c = LOCKS.lock().unwrap();
    if c.0 == generation {
        c.1.insert(guild, locks.clone());
    }
    Ok(locks)
}

/// After any write to a guild's `lock_snapshots`.
pub(crate) fn forget_locks(guild: u64) {
    let mut c = LOCKS.lock().unwrap();
    c.0 += 1;
    c.1.remove(&guild);
}

fn with_saved(
    info: std::sync::Arc<crate::hierarchy::GuildInfo>,
    locks: &[Snapshot],
) -> std::sync::Arc<crate::hierarchy::GuildInfo> {
    if locks
        .iter()
        .all(|l| l.role_perms.is_empty() && l.given.is_empty())
    {
        return info;
    }
    let mut i = (*info).clone();
    put_back(&mut i.role_perms, locks);
    std::sync::Arc::new(i)
}

/// Role permissions as they were before the locks: what they took comes back, and what they gave
/// staff roles for the time of the lock goes.
fn put_back(perms: &mut std::collections::HashMap<Id<RoleMarker>, u64>, locks: &[Snapshot]) {
    for &(r, p) in locks.iter().flat_map(|l| &l.role_perms) {
        if let Some(live) = Id::new_checked(r).and_then(|r| perms.get_mut(&r)) {
            *live |= p;
        }
    }
    for &(r, p) in locks.iter().flat_map(|l| &l.given) {
        if let Some(live) = Id::new_checked(r).and_then(|r| perms.get_mut(&r)) {
            *live &= !p;
        }
    }
}

/// Role permissions with what the active locks saved put back ([`unlocked_info`]).
pub async fn unlocked_role_perms(
    app: &App,
    gid: Id<GuildMarker>,
) -> Result<std::collections::HashMap<Id<RoleMarker>, u64>> {
    Ok(unlocked_info(app, gid).await?.role_perms.clone())
}

/// `perms` (live role permissions) with what the active locks saved added, as [`unlocked_info`]
/// does: a role a lock stripped counts with its saved bits.
pub async fn unlocked(
    app: &App,
    gid: Id<GuildMarker>,
    mut perms: std::collections::HashMap<Id<RoleMarker>, u64>,
) -> Result<std::collections::HashMap<Id<RoleMarker>, u64>> {
    put_back(&mut perms, &active_locks(app, gid.get()).await?);
    Ok(perms)
}

/// `channels` with the overwrites the active channel locks changed put back as they were (an
/// overwrite a lock created is dropped), oldest lock first, like [`unlocked`] for roles.
pub async fn unlocked_channels(
    app: &App,
    gid: Id<GuildMarker>,
    channels: &mut [twilight_model::channel::Channel],
) -> Result<()> {
    channels_without(channels, &active_locks(app, gid.get()).await?);
    Ok(())
}

/// [`unlocked_channels`] for these locks.
fn channels_without(channels: &mut [Channel], locks: &[Snapshot]) {
    let mut done = std::collections::HashSet::new();
    for snap in locks {
        for &(channel, role) in &snap.channel_denies {
            if !done.insert((channel, role)) {
                continue;
            }
            let Some(c) = channels.iter_mut().find(|c| c.id.get() == channel) else {
                continue;
            };
            let all = c.permission_overwrites.get_or_insert_with(Vec::new);
            all.retain(|o| o.id.get() != role);
            if let Some(&(_, _, allow, deny)) =
                snap.prior.iter().find(|p| p.0 == channel && p.1 == role)
            {
                all.push(
                    twilight_model::channel::permission_overwrite::PermissionOverwrite {
                        id: Id::new(role),
                        kind: ModelOverwriteType::Role,
                        allow: Permissions::from_bits_retain(allow),
                        deny: Permissions::from_bits_retain(deny),
                    },
                );
            }
        }
    }
}

/// A startup check that waits out a raid or lock (D58): `kind` is one job per guild.
pub struct Deferred {
    pub kind: &'static str,
    /// When the first wait began (unix secs), from the job or the pending one.
    pub first: i64,
    /// Failed runs so far; the check stops retrying after [`MAX_TRIES`].
    pub tries: i64,
}

/// Longest a [`Deferred`] check waits before it runs anyway.
const MAX_WAIT_SECS: i64 = 1800;
/// Failed runs before a [`Deferred`] check gives up until the next GuildCreate.
pub const MAX_TRIES: i64 = 5;

impl Deferred {
    /// `first` and `tries` from the job's payload, else from a pending job (a GuildCreate must
    /// not restart the cap or the count).
    pub async fn new(
        app: &App,
        gid: Id<GuildMarker>,
        kind: &'static str,
        job: Option<&serde_json::Value>,
    ) -> Self {
        let payload = match job {
            Some(p) => Some(p.clone()),
            None => sqlx::query_scalar::<_, serde_json::Value>(
                "SELECT payload FROM scheduled_jobs WHERE guild_id = $1 AND kind = $2 LIMIT 1",
            )
            .bind(gid.get() as i64)
            .bind(kind)
            .fetch_optional(&app.pool)
            .await
            .ok()
            .flatten(),
        };
        let field = |k: &str| payload.as_ref().and_then(|p| p[k].as_i64());
        Deferred {
            kind,
            first: field("first").unwrap_or_else(now_secs),
            tries: field("tries").unwrap_or(0),
        }
    }

    /// True while a raid or lock is on and the 30 minutes are not up. A failed check runs.
    pub async fn waits(&self, app: &App, gid: Id<GuildMarker>) -> bool {
        use brim_core::protect::Why;
        match crate::protecting::now(app, gid).await {
            // Panic, a nuke case or a load do not hold it: these checks are protection too.
            Ok(on) => {
                matches!(on, Some(Why::Raid | Why::Lock)) && now_secs() - self.first < MAX_WAIT_SECS
            }
            Err(e) => {
                tracing::warn!(?e, "raid or lock check failed, running anyway");
                false
            }
        }
    }

    /// Runs the check again in 5 minutes, keeping `first`. `failed`: the error of a failed run,
    /// counted; past [`MAX_TRIES`], or when only staff can end it, they hear of it once and nothing is
    /// queued (the next GuildCreate runs it again).
    pub async fn later(
        &self,
        app: &App,
        gid: Id<GuildMarker>,
        failed: Option<&anyhow::Error>,
    ) -> Result<()> {
        let tries = self.tries + i64::from(failed.is_some());
        let last = |e: &&anyhow::Error| tries >= MAX_TRIES || crate::http_err::needs_staff(e);
        if let Some(e) = failed.filter(last) {
            tracing::warn!(
                guild = gid.get(),
                kind = self.kind,
                tries,
                "startup check gave up"
            );
            let (g, none) = (gid.get() as i64, serde_json::json!({}));
            let log = startup_failed_log(self.kind, e, tries);
            crate::scheduler::gave_up(app, g, self.kind, &none, e, log).await;
            // The claimed row goes too, so the scheduler does not retry it either.
            sqlx::query("DELETE FROM scheduled_jobs WHERE guild_id = $1 AND kind = $2")
                .bind(gid.get() as i64)
                .bind(self.kind)
                .execute(&app.pool)
                .await?;
            return Ok(());
        }
        let payload = serde_json::json!({ "first": self.first, "tries": tries });
        brim_core::jobs::replace(
            &app.pool,
            gid.get() as i64,
            self.kind,
            payload,
            now_secs() + 300,
        )
        .await
    }
}

/// The Lockdown Updates log of a lock (`lift` false) or unlock.
pub(crate) fn state_log(lift: bool) -> Log {
    if lift {
        Log::new("Server Unlocked", DONE)
            .entry("log.mod_command.server_unlocked")
            .text(&format!("{YES} **The server has been unlocked.**"))
    } else {
        Log::new("Server Locked", ALERT)
            .entry("log.mod_command.server_locked")
            .text(&format!("{YES} **The server has been locked down.**"))
    }
}

pub(crate) fn incomplete_log(failed: impl std::fmt::Display) -> Log {
    Log::new("Unlock Incomplete", ALERT)
        .text(&format!("`{failed}` changes could not be undone. Check Brim's role and permissions. Brim tries again for about 15 minutes; after that, fix them by hand."))
        .var("tries", &failed.to_string())
}

/// What a lock left (`Plan::kept`).
pub(crate) fn kept_log(kept: u64) -> Log {
    let kept = names_and(kept);
    Log::new("Lock Incomplete", ALERT)
        .text(&format!("The lock left {kept}. Brim's own role does not have it, so Brim could not give it back later. Give it to Brim's role in Discord, then unlock and lock again."))
        .var("permissions", &kept)
}

/// The staff roles that a lock leaves without writing (`Plan::above`).
pub(crate) fn above_log(roles: &[u64]) -> Log {
    let names: Vec<String> = roles.iter().map(|r| format!("<@&{r}>")).collect();
    let names = names.join(", ");
    Log::new("Lock Incomplete", ALERT)
        .entry("log.server.lock_staff_above")
        .text(&format!("Staff with {names} cannot write during this lock. They write through the members' role, and Brim cannot change a role above its own. Move Brim's role above them in Discord, then unlock and lock again."))
        .var("roles", &names)
}

/// The channels that a lock that hides the server leaves visible (`Plan::visible`).
pub(crate) fn visible_log(channels: &[u64]) -> Log {
    let names: Vec<String> = channels.iter().map(|c| format!("<#{c}>")).collect();
    let names = first_names(&names);
    Log::new("Lock Incomplete", ALERT)
        .entry("log.server.lock_still_visible")
        .text(&format!("Members still see {names}. Each of these was locked by itself before, so this lock left it as it was: members can read there but not write. To hide it too, unlock the server and that channel, then lock again."))
        .var("channels", &names)
}

/// `names` as a list for a log, the first 20.
fn first_names(names: &[String]) -> String {
    const SHOWN: usize = 20;
    let mut list = names[..names.len().min(SHOWN)].join(", ");
    if names.len() > SHOWN {
        list.push_str(&format!(" and {} more", names.len() - SHOWN));
    }
    list
}

/// The roles and channels Discord did not let a lock change.
pub(crate) fn refused_log(refused: &[String]) -> Log {
    let names = first_names(refused);
    Log::new("Lock Incomplete", ALERT)
        .entry("log.server.lock_refused")
        .text(&format!("Brim could not lock {names}. The rest is locked. Move Brim's role above every role it must lock and check its permissions there, then unlock and lock again."))
        .var("targets", &names)
}

pub(crate) fn startup_failed_log(kind: &str, e: &anyhow::Error, tries: i64) -> Log {
    let (job, error) = (brim_core::job_words::name(kind), crate::scheduler::cause(e));
    Log::new("Scheduled Action Failed", RED)
        .entry("log.server.startup_check_failed")
        .text(&format!("Brim could not finish {job}."))
        .line("Why", &error)
        .text("Brim does it again when it starts next time. To do it sooner, open Overview on the dashboard and press Run again at “Brim gave up on some work”.")
        .var("job", job)
        .var("error", &error)
        .var("tries", &tries.to_string())
}

/// The join lock that is on, if there is one. `at`: the time (ms) of a join Brim missed; a lock that
/// was made after it judges it only when a raid that had begun by then was the reason.
pub async fn join_lock(
    app: &App,
    gid: Id<GuildMarker>,
    at: Option<i64>,
) -> Result<Option<JoinLock>> {
    let locks = active_locks(app, gid.get()).await?;
    for (kind, lock) in join_locks(&locks) {
        let Some(at) = at else {
            return Ok(Some(lock));
        };
        let Some(made) = store::lock_created(&app.pool, gid.get(), kind).await? else {
            continue;
        };
        let made = (made * 1000.0) as i64;
        if at >= made || raid_began(app, gid, made).is_some_and(|r| at >= r) {
            return Ok(Some(lock));
        }
    }
    Ok(None)
}

/// When the join raid began (ms) that was on at `then`, live or among the joins Brim missed.
fn raid_began(app: &App, gid: Id<GuildMarker>, then: i64) -> Option<i64> {
    let of = |raids: &std::sync::Mutex<
        std::collections::HashMap<u64, brim_automod::join::RaidDetector>,
    >| {
        let raids = raids.lock().unwrap();
        let raid = raids.get(&gid.get())?;
        (raid.started <= then && raid.active(then)).then_some(raid.started)
    };
    [of(&app.raids), of(&app.missed_raids)]
        .into_iter()
        .flatten()
        .min()
}

fn join_locks(locks: &[Snapshot]) -> impl Iterator<Item = (&LockKind, JoinLock)> {
    let on = locks.iter().filter(|s| !s.is_left());
    on.filter_map(|s| s.kind.as_ref().and_then(|k| Some((k, join_lock_of(k)?))))
}

fn join_lock_of(kind: &LockKind) -> Option<JoinLock> {
    kind.covers().2
}

/// Every lock and unlock goes to the mod command log.
async fn announce(app: &App, gid: Id<GuildMarker>, log: Log) {
    if let Err(e) = send_log(app, gid.get(), LogKind::ModCommand, log).await {
        tracing::warn!(?e, "lockdown update log failed");
    }
}

/// A lifted lock takes its end with it: its timed unlock job, and panic mode's unlock when panic
/// made it. Otherwise either would lift a later lock of the same part. Only logged on failure.
async fn forget_timers(app: &App, gid: Id<GuildMarker>, kind: &LockKind) {
    let timer = sqlx::query(
        "DELETE FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'unlock' AND payload->'lock' = $2",
    )
    .bind(gid.get() as i64)
    .bind(sqlx::types::Json(kind))
    .execute(&app.pool)
    .await;
    if let Err(e) = timer {
        tracing::warn!(?e, "dropping the timed unlock failed");
    }
    if kind.overlaps(&LockKind::Role) {
        crate::panic::own_lock(app, gid, crate::panic::ROLE_LOCK, false).await;
    }
    if kind.overlaps(&LockKind::Server) {
        crate::panic::own_lock(app, gid, crate::panic::SERVER_LOCK, false).await;
    }
}

/// A role a restore made again (old id -> new id) under an active lock comes with the backup's
/// permissions, so it would be the one main role still writing. Locks it as the lock locked the
/// old one and moves the snapshot's entry to the new id, so the unlock gives it back. A role that was
/// gone before the lock is planned now, as the lock would have. Only logged.
pub async fn relink_roles(
    app: &App,
    gid: Id<GuildMarker>,
    map: &std::collections::HashMap<u64, u64>,
) {
    if let Err(e) = relink_roles_now(app, gid, map).await {
        tracing::warn!(?e, "locking recreated roles failed");
    }
}

async fn relink_roles_now(
    app: &App,
    gid: Id<GuildMarker>,
    map: &std::collections::HashMap<u64, u64>,
) -> Result<()> {
    let _one = exclusive(app, gid).await;
    let locks = store::locks(&app.pool, gid.get()).await?;
    // The map also names what a restore found in its place. The lock knows those as they were.
    let moved_to = |r: &u64| map.get(r).copied().filter(|n| n != r);
    if locks.iter().all(|s| s.is_left()) || map.iter().all(|(old, new)| old == new) {
        return Ok(());
    }
    let seen = seen(app, gid).await?;
    let free = seen.without(locks.iter());
    let live: Vec<(u64, u64)> = seen.roles.iter().map(|r| (r.id, r.perms)).collect();
    // Every lock's entry moves to the new id first, so a failed PATCH or a crash still leaves an
    // unlock that knows the role; then one PATCH per role takes what all its locks take.
    let mut strip: std::collections::BTreeSet<u64> = Default::default();
    let mut writes = vec![];
    let mut moved = vec![];
    let mut touched = vec![];
    for mut snap in locks {
        // What is left of a refused unlock locks nothing: the role came back as it was.
        if snap.is_left() {
            continue;
        }
        let new = |old: u64| {
            let new = moved_to(&old)?;
            live.iter().find(|(r, _)| *r == new).copied()
        };
        let mut changed = false;
        for m in snap.masks.iter_mut() {
            m.0 = new(m.0).map_or(m.0, |n| n.0);
        }
        for entry in snap.role_perms.iter_mut() {
            if let Some(n) = new(entry.0) {
                *entry = n;
                strip.insert(n.0);
                changed = true;
            }
        }
        for entry in snap.given.iter_mut() {
            if let Some((role, now)) = new(entry.0) {
                *entry = (role, entry.1 & !now);
                strip.insert(role);
                changed = true;
            }
        }
        // Its channels too: Discord took the role out of them.
        for at in snap.channel_denies.iter_mut() {
            if let Some(n) = moved_to(&at.1) {
                at.1 = n;
                writes.push((snap.kind.clone(), *at));
                changed = true;
            }
        }
        for o in snap.shown.iter_mut().chain(&mut snap.denied) {
            o.1 = moved_to(&o.1).unwrap_or(o.1);
        }
        for o in snap.prior.iter_mut() {
            o.1 = moved_to(&o.1).unwrap_or(o.1);
        }
        if let Some(kind) = snap.kind.clone() {
            let all = plan(&kind, gid.get(), seen.who(), &free, snap.voice).snapshot;
            let roles = map.iter().filter(|(old, new)| old != new).map(|m| *m.1);
            for role in roles {
                let mut known = snap.role_perms.iter().chain(&snap.given);
                if known.any(|r| r.0 == role) {
                    continue;
                }
                let of = |list: &[(u64, u64)]| list.iter().find(|r| r.0 == role).copied();
                let (before, given) = (of(&all.role_perms), of(&all.given));
                snap.role_perms.extend(before);
                snap.masks.extend(before.and(of(&all.masks)));
                snap.given.extend(given);
                if before.or(given).is_some() {
                    strip.insert(role);
                    changed = true;
                }
            }
        }
        if changed {
            // Not `save_lock`: the lock keeps its state and its age, which tells it apart.
            let r = store::update_lock(&app.pool, gid.get(), &snap).await;
            forget_locks(gid.get());
            r?;
            touched.push(snap.kind.clone());
        }
        moved.push(snap);
    }
    // Cut off until all is written: a failure or a restart then leaves them for the finish job.
    // One that was cut off before stays so.
    let cut = store::locking(&app.pool, gid.get()).await?;
    let ours: Vec<Snapshot> = moved
        .iter()
        .filter(|s| touched.contains(&s.kind) && !cut.iter().any(|c| c.kind == s.kind))
        .cloned()
        .collect();
    for snap in &ours {
        store::lock_cut(&app.pool, gid.get(), snap).await?;
    }
    let mut roles = vec![];
    for (role, now) in live.into_iter().filter(|r| strip.contains(&r.0)) {
        let taken = moved.iter().fold(now, |p, l| p & l.locked_role(role, p));
        let perms = moved.iter().fold(taken, |p, l| p | l.locked_role(role, 0));
        if perms != now {
            roles.push(Op::SetRolePerms { role, perms });
        }
    }
    let mut done = run_ops(app, gid, &mut Snapshot::default(), roles).await;
    for snap in &mut moved {
        // A channel that is gone too is locked when it is made again.
        let ops: Vec<Op> = writes
            .iter()
            .filter(|w| w.0 == snap.kind)
            .map(|&(_, (channel, role))| Op::Overwrite { channel, role })
            .collect();
        let r = run_ops(app, gid, snap, ops).await;
        done = done.and_then(|mut all| {
            all.extend(r?);
            Ok(all)
        });
    }
    match done {
        Ok(refused) => {
            for snap in &ours {
                store::lock_done(&app.pool, gid.get(), snap).await?;
            }
            tell_kept(app, gid, 0, &refused).await;
            Ok(())
        }
        Err(e) => {
            for kind in ours.iter().filter_map(|s| s.kind.as_ref()) {
                finish_later(app, gid, kind).await?;
            }
            Err(e)
        }
    }
}

/// A locked channel a restore made again (old id -> new id) comes with the backup's overwrites, so
/// it would be open. Moves each channel lock and its timed unlock to the new id, and locks the new
/// channel as the lock locked the old one; the unlock puts the backup's overwrites back. Only
/// logged. A blind lock hides remade channels through [`lock_new_channels`].
pub async fn relink_channels(
    app: &App,
    gid: Id<GuildMarker>,
    map: &std::collections::HashMap<u64, u64>,
) {
    if let Err(e) = relink_channels_now(app, gid, map).await {
        tracing::warn!(?e, "locking recreated locked channels failed");
    }
}

async fn relink_channels_now(
    app: &App,
    gid: Id<GuildMarker>,
    map: &std::collections::HashMap<u64, u64>,
) -> Result<()> {
    let _one = exclusive(app, gid).await;
    let locks = store::locks(&app.pool, gid.get()).await?;
    // A channel that already has its own lock (a live channel of the same name the restore took
    // for the deleted one) stays under that lock.
    let held = |n: &u64| locks.iter().any(|s| s.kind == Some(LockKind::Channel(*n)));
    let moving: Vec<(Snapshot, u64)> = locks
        .iter()
        .filter(|s| !s.is_left())
        .filter_map(|s| match s.kind {
            Some(LockKind::Channel(c)) => map
                .get(&c)
                .filter(|n| **n != c && !held(n))
                .map(|n| (s.clone(), *n)),
            _ => None,
        })
        .collect();
    if moving.is_empty() {
        return Ok(());
    }
    let made: Vec<u64> = moving.iter().map(|m| m.1).collect();
    let channels = crate::live::channels(app, gid, &made).await?;
    for (old, new) in moving {
        let ows: Vec<(u64, u64, u64)> = channels
            .iter()
            .filter(|c| c.id.get() == new)
            .flat_map(|c| c.permission_overwrites.iter().flatten())
            .filter(|o| o.kind == ModelOverwriteType::Role)
            .map(|o| (o.id.get(), o.allow.bits(), o.deny.bits()))
            .collect();
        let snap = moved_channel_lock(&old, new, map, &ows);
        // One lock that fails does not stop the others.
        let r = async {
            move_lock_rows(app, gid, &old, &snap).await?;
            // As a new lock: cut off until all is written.
            store::lock_cut(&app.pool, gid.get(), &snap).await?;
            let refused = match apply(app, gid, snap.clone(), lock_ops(&snap, &[])).await {
                Ok(refused) => refused,
                Err(e) => {
                    finish_later(app, gid, &LockKind::Channel(new)).await?;
                    return Err(e);
                }
            };
            tell_kept(app, gid, 0, &refused).await;
            anyhow::Ok(())
        };
        if let Err(e) = r.await {
            tracing::warn!(
                ?e,
                channel = new,
                "moving a channel lock to its remade channel failed"
            );
        }
    }
    Ok(())
}

/// The channel lock `old` moved to the remade channel `new`: its denies (a remade main role too)
/// and, as the prior state the unlock puts back, the new channel's own role overwrites `ows`
/// (role, allow, deny).
fn moved_channel_lock(
    old: &Snapshot,
    new: u64,
    map: &std::collections::HashMap<u64, u64>,
    ows: &[(u64, u64, u64)],
) -> Snapshot {
    let mut snap = old.clone();
    snap.kind = Some(LockKind::Channel(new));
    snap.channel_denies = old
        .channel_denies
        .iter()
        .map(|&(_, r)| (new, *map.get(&r).unwrap_or(&r)))
        .collect();
    let moved = |&(_, r, bits): &(u64, u64, u64)| (new, *map.get(&r).unwrap_or(&r), bits);
    snap.shown = old.shown.iter().map(moved).collect();
    snap.denied = old.denied.iter().map(moved).collect();
    snap.prior = snap
        .channel_denies
        .iter()
        .filter_map(|&(c, r)| ows.iter().find(|o| o.0 == r).map(|o| (c, r, o.1, o.2)))
        .collect();
    snap
}

/// Saves the moved lock and moves its timed unlock, before any Discord call: an unlock after a
/// failure still knows the channel.
async fn move_lock_rows(
    app: &App,
    gid: Id<GuildMarker>,
    old: &Snapshot,
    snap: &Snapshot,
) -> Result<()> {
    let r = store::move_lock(&app.pool, gid.get(), old, snap).await;
    forget_locks(gid.get());
    r?;
    sqlx::query(
        "UPDATE scheduled_jobs SET payload = jsonb_set(payload, '{lock}', $3)
         WHERE guild_id = $1 AND kind = 'unlock' AND payload->'lock' = $2",
    )
    .bind(gid.get() as i64)
    .bind(sqlx::types::Json(&old.kind))
    .bind(sqlx::types::Json(&snap.kind))
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// Lifts the active locks that overlap `which`, or all of them; returns how many were lifted.
/// A lock lifted during panic that covered a part panic does not hold is taken again by panic.
/// `by`: the cause that the stats count, None for an unlock that is counted already.
pub(crate) async fn unlock_for(
    app: &App,
    gid: Id<GuildMarker>,
    which: Option<&LockKind>,
    by: Option<&'static str>,
) -> Result<usize> {
    let (n, lifted) = unlock_now(app, gid, which, by).await?;
    crate::panic::relock(app, gid, which, &lifted).await;
    Ok(n)
}

/// [`unlock_for`] of a timer.
#[cfg(test)]
pub async fn unlock(app: &App, gid: Id<GuildMarker>, which: Option<&LockKind>) -> Result<usize> {
    unlock_for(app, gid, which, Some("timer")).await
}

/// [`unlock_for`] that staff asked for: it also ends the wait of a lock that a rule or a raid still wants
/// to make ([`crate::automod::auto_lock`], [`crate::joingate::raid_lock`]). The end of panic mode or of a timer does not.
pub(crate) async fn unlock_by_staff(
    app: &App,
    gid: Id<GuildMarker>,
    which: Option<&LockKind>,
) -> Result<usize> {
    crate::automod::forget_waiting_locks(app, gid, which).await?;
    unlock_for(app, gid, which, Some("staff")).await
}

/// How often Brim tries a part of an unlock that Discord refuses, and the wait in between. A try
/// that Discord did not answer does not count.
const UNLOCK_TRIES: u8 = 4;
const UNLOCK_AGAIN: i64 = 300;

/// Tries again what Discord refused of an unlock of `kind`. Never lifts a lock that is on: a new
/// one of the same part may have been made since.
pub(crate) async fn unlock_left(
    app: &App,
    gid: Id<GuildMarker>,
    kind: Option<&LockKind>,
) -> Result<usize> {
    let _one = exclusive(app, gid).await;
    let mut all = store::locks(&app.pool, gid.get()).await?;
    all.retain(|s| s.is_left() && s.kind.as_ref() == kind);
    Ok(lift(app, gid, all, None).await?.0)
}

/// [`unlock_for`] without panic taking anything back: how many locks it lifted, and their kinds.
pub(crate) async fn unlock_now(
    app: &App,
    gid: Id<GuildMarker>,
    which: Option<&LockKind>,
    by: Option<&'static str>,
) -> Result<(usize, Vec<LockKind>)> {
    let _one = exclusive(app, gid).await;
    keep_stopped(app, gid).await?;
    let mut all = store::locks(&app.pool, gid.get()).await?;
    all.retain(|snap| match (which, &snap.kind) {
        (Some(w), Some(k)) => w.overlaps(k),
        (Some(_), None) => false,
        (None, _) => true,
    });
    // A thread lock has no snapshot, and what has one is no thread.
    if let Some(k) = which.filter(|_| all.is_empty()) {
        if lock_thread(app, gid, k, false).await? {
            forget_timers(app, gid, k).await;
            done_by_hand(app, gid, vec![k.clone()]).await;
            if let Some(by) = by {
                count(app, gid, "unlock", by, 1);
            }
            return Ok((1, vec![k.clone()]));
        }
    }
    let (n, lifted) = lift(app, gid, all, by).await?;
    let done = lifted.iter().chain(which).cloned().collect();
    done_by_hand(app, gid, done).await;
    Ok((n, lifted))
}

/// These parts are open: what Brim gave up on for them leaves the Overview. Only logged on failure.
async fn done_by_hand(app: &App, gid: Id<GuildMarker>, open: Vec<LockKind>) {
    let r = async {
        let all = holding(app, gid).await?.is_empty();
        let open = open.iter().map(serde_json::to_value);
        let open = open.collect::<Result<Vec<_>, _>>()?;
        brim_core::job_words::unlocked(&app.pool, gid.get() as i64, &open, all).await?;
        anyhow::Ok(())
    };
    if let Err(e) = r.await {
        tracing::warn!(?e, "taking solved work off the Overview failed");
    }
}

/// How long after a locked channel was deleted its lock ends: a restore that makes the channel again
/// moves the lock to the new one ([`relink_channels`]), and it runs within this time.
const GONE_AFTER: i64 = 300;

/// A deleted channel takes its own lock with it: queues [`channel_gone`] when it has one.
pub(crate) async fn channel_deleted(app: &App, gid: Id<GuildMarker>, channel: u64) -> Result<()> {
    let one = LockKind::Channel(channel);
    if active(app, gid).await?.contains(&one) {
        let job = json!({ "lock": one, "gone": true });
        let at = now_secs() + GONE_AFTER;
        brim_core::jobs::enqueue(&app.pool, gid.get() as i64, "unlock", job, at).await?;
    }
    Ok(())
}

/// Ends the lock of a channel that Discord no longer has. One that is there keeps its lock.
pub(crate) async fn channel_gone(app: &App, gid: Id<GuildMarker>, kind: &LockKind) -> Result<()> {
    let LockKind::Channel(c) = *kind else {
        return Ok(());
    };
    let _one = exclusive(app, gid).await;
    match app.http.channel(Id::new(c)).await.map_err(Into::into) {
        Err(e) if crate::http_err::gone_any(&e) => {}
        Err(e) if !crate::http_err::refused(&e) => return Err(e),
        _ => return Ok(()),
    }
    let mut all = store::locks(&app.pool, gid.get()).await?;
    all.retain(|s| s.kind.as_ref() == Some(kind));
    for snap in all {
        let r = async {
            store::take_lock(&app.pool, gid.get(), &snap).await?;
            store::drop_lock(&app.pool, gid.get(), &snap).await
        };
        let r = r.await;
        forget_locks(gid.get());
        r?;
        forget_timers(app, gid, kind).await;
    }
    forget_updates(app, gid).await
}

/// `lock ... update` texts end with the last lock, so a later lock does not post them again.
async fn forget_updates(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    if active(app, gid).await?.is_empty() {
        sqlx::query("DELETE FROM lock_updates WHERE guild_id=$1")
            .bind(gid.get() as i64)
            .execute(&app.pool)
            .await?;
    }
    Ok(())
}

/// What an unlock still has to put back.
struct Rest {
    guild: Id<GuildMarker>,
    of: Snapshot,
    /// The database takes the notes.
    noted: bool,
}

impl Rest {
    fn new(guild: Id<GuildMarker>, snap: &Snapshot) -> Self {
        let of = snap.clone();
        Rest {
            guild,
            of,
            noted: true,
        }
    }

    /// Saves it in the database. Not again after a write that failed: the unlock does not wait for a
    /// database that is away, and its end saves the whole rest.
    async fn note(&mut self, app: &App) {
        if !self.noted {
            return;
        }
        if let Err(e) = store::update_lock(&app.pool, self.guild.get(), &self.of).await {
            tracing::warn!(?e, "noting a step of an unlock failed");
            self.noted = false;
        }
    }
}

/// Undoes these locks. A lock that was on is counted for `by` as soon as it is claimed: an unlock
/// that stops here goes on as what is left of it, which is not counted again. Run under
/// [`exclusive`].
async fn lift(
    app: &App,
    gid: Id<GuildMarker>,
    locks: Vec<Snapshot>,
    by: Option<&'static str>,
) -> Result<(usize, Vec<LockKind>)> {
    // `failed`: what Discord refused of a lock that was on.
    let (mut lifted, mut failed, mut some_left) = (0, 0, false);
    let mut kinds = vec![];
    let later = locks.iter().all(|s| s.is_left());
    for mut snap in locks {
        // Read before the snapshot is taken, so a failed read leaves the lock to retry.
        let current = role_perms(app, gid).await?;
        set_unsaved(gid.get(), &snap.kind, None);
        let took = store::take_lock(&app.pool, gid.get(), &snap).await;
        forget_locks(gid.get());
        if !took? {
            continue;
        }
        if let Some(by) = by.filter(|_| !snap.is_left()) {
            count(app, gid, "unlock", by, 1);
        }
        // The lock is claimed now, so one failed step must not leave the rest locked. A deleted
        // channel or role has nothing to restore.
        let (mut refused, mut unanswered) = (0, 0);
        let mut step = |r: Result<()>| match r {
            Err(e) if !crate::http_err::gone_any(&e) => {
                tracing::warn!(?e, "unlock step failed");
                match crate::http_err::refused(&e) {
                    true => refused += 1,
                    false => unanswered += 1,
                }
                false
            }
            _ => true,
        };
        // What is still to put back. Each step that is done leaves it, and the database notes that at
        // once: an unlock that stops here never does a step twice, over what staff changed since.
        let mut rest = Rest::new(gid, &snap);
        let ops = unlock_ops(&snap, &current);
        let changed = |role: u64| {
            let mut all = ops.iter();
            all.any(|o| matches!(o, Op::SetRolePerms { role: r, .. } if *r == role))
        };
        for (role, _) in snap.role_perms.iter().chain(&snap.given) {
            if !changed(*role) {
                rest.of.role_done(*role);
            }
        }
        if rest.of != snap {
            rest.note(app).await;
        }
        for op in ops {
            if step(exec(app, gid, &op, &mut snap).await) {
                if let Op::SetRolePerms { role, .. } = op {
                    rest.of.role_done(role);
                    rest.note(app).await;
                }
            }
        }
        if snap.invites_paused {
            let now = now_secs() * 1000;
            if step(app.api.set_pauses(gid.get(), now, snap.prior_pauses).await) {
                rest.of.invites_paused = false;
                rest.note(app).await;
            }
        }
        // In each channel the denies first: Brim may see it only by an allow of the lock's own. That
        // allow stays for the next try when a deny stayed.
        let mut overwrites = snap.channel_denies.clone();
        overwrites.sort_by_key(|o| (o.0, snap.shown_in(o.0, o.1).is_some()));
        for (channel, role) in overwrites {
            let at = (channel, role);
            let mut left = rest.of.channel_denies.iter();
            let stuck = left.any(|&(c, r)| c == channel && snap.shown_in(c, r).is_none());
            if stuck && snap.shown_in(channel, role).is_some() {
                continue;
            }
            let r = match snap.prior.iter().find(|p| (p.0, p.1) == at) {
                Some(&(_, _, allow, deny)) => put_overwrite(app, gid, at, allow, deny).await,
                None => {
                    crate::verify::given::mark_own(gid, channel);
                    let of = crate::live::Of::Role(Id::new(role));
                    crate::live::drop_overwrite(app, gid, Id::new(channel), of, None)
                        .await
                        .map_err(Into::into)
                }
            };
            if step(r) {
                rest.of.overwrite_done(at);
                rest.note(app).await;
            }
        }
        // The notice channel, and one that Discord made without an answer to Brim.
        let mut notice: Vec<u64> = snap.locked_channel.into_iter().collect();
        let mut gone = true;
        if let Some(since) = snap.notice_since {
            let found = notices(app, gid, since).await;
            gone = step(found.map(|all| {
                notice.extend(all.into_iter().filter(|c| Some(*c) != snap.locked_channel))
            }));
        }
        for c in notice {
            let r = app.http.delete_channel(Id::new(c)).await;
            gone &= step(r.map(drop).map_err(Into::into));
        }
        if gone {
            (rest.of.locked_channel, rest.of.notice_since) = (None, None);
        }
        // At least 1, so what is left never counts as a lock.
        let tries = snap.tries.saturating_add(u8::from(refused > 0)).max(1);
        some_left |= refused + unanswered > 0;
        if !snap.is_left() {
            failed += refused;
        }
        let retry =
            snap.kind.is_some() && (unanswered > 0 || (refused > 0 && tries < UNLOCK_TRIES));
        let r = async {
            if let Some(k) = &snap.kind {
                // The timers of a lock went with its first unlock: later ones are a newer lock's.
                if !snap.is_left() {
                    forget_timers(app, gid, k).await;
                }
                if retry {
                    // Queued first: a restart before the next line finds the unlock cut off.
                    let job = json!({ "lock": k, "left": true });
                    let at = now_secs() + UNLOCK_AGAIN;
                    brim_core::jobs::enqueue(&app.pool, gid.get() as i64, "unlock", job, at)
                        .await?;
                }
            }
            match retry {
                true => {
                    let mut left = rest.of.clone();
                    (left.tries, left.join_lock) = (tries, false);
                    store::keep_lock(&app.pool, gid.get(), &left).await?;
                }
                false => store::drop_lock(&app.pool, gid.get(), &snap).await?,
            }
            anyhow::Ok(())
        };
        let r = r.await;
        // The database went away: this knows better than the row there what is left.
        set_unsaved(gid.get(), &snap.kind, r.is_err().then_some(rest.of));
        forget_locks(gid.get());
        r?;
        if let Some(LockKind::Channel(c)) = snap.kind.as_ref().filter(|_| !retry) {
            crate::temp_voice_panel::unlocked(app, gid, *c).await;
        }
        kinds.extend(snap.kind.clone());
        lifted += 1;
    }
    if failed > 0 {
        let log = incomplete_log(failed);
        if let Err(e) = send_log(app, gid.get(), LogKind::Server, log).await {
            tracing::warn!(?e, "could not log the incomplete unlock");
        }
    }
    if lifted > 0 {
        forget_updates(app, gid).await?;
        // A later try unlocks the server when nothing is left and no new lock is on.
        if !later || (!some_left && holding(app, gid).await?.is_empty()) {
            announce(app, gid, state_log(true)).await;
        }
    }
    Ok((lifted, kinds))
}

/// `lock MESSAGE ?t update`: adds the message as UPDATE n to the blind lock's notice, or, without a
/// blind lock, posts the last five updates in `channel`.
pub async fn update(
    app: &App,
    gid: Id<GuildMarker>,
    channel: Id<ChannelMarker>,
    (actor_id, actor): (Id<UserMarker>, &brim_core::permits::Level),
    text: &str,
) -> Result<crate::reply::Said> {
    let said = |key: &'static str| crate::reply::say(app, gid, key, &[]);
    if !actor.has("lock_updates") {
        return Ok(said("reply.lock.update_no_permit").await);
    }
    if let Some(why) = crate::commands::gated(app, gid, actor_id, actor, "lock_updates").await? {
        return Ok(crate::reply::Said {
            text: why,
            embeds: vec![],
            edited: false,
            security: false,
        });
    }
    let locks = store::locks(&app.pool, gid.get()).await?;
    if locks.is_empty() {
        return Ok(said("reply.lock.nothing_locked").await);
    }
    let g = gid.get() as i64;
    sqlx::query("INSERT INTO lock_updates (guild_id, author_id, message) VALUES ($1,$2,$3)")
        .bind(g)
        .bind(actor_id.get() as i64)
        .bind(embed::clip(text, 500))
        .execute(&app.pool)
        .await?;
    if let Some(ch) = locks.iter().find_map(|s| s.locked_channel) {
        refresh_notice(app, gid, Id::new(ch)).await?;
        return Ok(said("reply.lock.update_added").await);
    }
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "SELECT message, EXTRACT(EPOCH FROM created_at)::bigint FROM lock_updates
         WHERE guild_id=$1 ORDER BY id DESC LIMIT 5",
    )
    .bind(g)
    .fetch_all(&app.pool)
    .await?;
    let list: Vec<String> = rows
        .iter()
        .rev()
        .map(|(m, at)| format!("{ARROW} <t:{at}:R> {m}"))
        .collect();
    let notice = crate::reply::whole(
        app,
        gid,
        "reply.lock.updates_notice",
        &[("text", &list.join("\n"))],
    )
    .await;
    let r = post_notice(app, channel, &notice).await;
    crate::http_err::best_effort(r, "post lock update");
    Ok(said("reply.lock.update_posted").await)
}

/// Rewrites the blind lock's notice in `ch` with every stored update as UPDATE n.
async fn refresh_notice(app: &App, gid: Id<GuildMarker>, ch: Id<ChannelMarker>) -> Result<()> {
    let rows: Vec<(i64, String)> =
        sqlx::query_as("SELECT author_id, message FROM lock_updates WHERE guild_id=$1 ORDER BY id")
            .bind(gid.get() as i64)
            .fetch_all(&app.pool)
            .await?;
    let said = locked_notice(app, gid, &rows).await;
    // The channel only holds the notice: nobody else may write there.
    let notice = app
        .http
        .channel_messages(ch)
        .after(Id::new(1))
        .limit(1)
        .await?
        .models()
        .await?;
    match notice.first() {
        Some(m) => {
            app.http
                .update_message(ch, m.id)
                .content(Some(&said.0))
                .embeds(Some(&said.1))
                .allowed_mentions(Some(
                    &twilight_model::channel::message::AllowedMentions::default(),
                ))
                .await?;
        }
        None => {
            post_notice(app, ch, &said).await?;
        }
    }
    Ok(())
}

/// Dashboard "Send an update" during a blind lock (job `lock_update`): stores it and refreshes the notice.
pub async fn dashboard_update(app: &App, gid: Id<GuildMarker>, by: u64, text: &str) -> Result<()> {
    let locks = store::locks(&app.pool, gid.get()).await?;
    let Some(ch) = locks.iter().find_map(|s| s.locked_channel) else {
        return Ok(());
    };
    sqlx::query("INSERT INTO lock_updates (guild_id, author_id, message) VALUES ($1,$2,$3)")
        .bind(gid.get() as i64)
        .bind(by as i64)
        .bind(embed::clip(text, 500))
        .execute(&app.pool)
        .await?;
    refresh_notice(app, gid, Id::new(ch)).await
}

/// The red notice in `#server-locked`, with every update (author id, text) numbered, newest last.
/// Only the last six fit, so the numbers keep counting past the dropped ones.
async fn locked_notice(
    app: &App,
    gid: Id<GuildMarker>,
    updates: &[(i64, String)],
) -> (String, Vec<Embed>) {
    crate::reply::whole(
        app,
        gid,
        "reply.lock.locked_notice",
        &[("text", &updates_text(updates))],
    )
    .await
}

/// Posts a lock notice. Staff write the updates in it, so nothing in it pings.
async fn post_notice(
    app: &App,
    ch: Id<ChannelMarker>,
    (text, embeds): &(String, Vec<Embed>),
) -> Result<twilight_http::Response<twilight_model::channel::Message>, twilight_http::Error> {
    app.http
        .create_message(ch)
        .content(text)
        .embeds(embeds)
        .allowed_mentions(Some(
            &twilight_model::channel::message::AllowedMentions::default(),
        ))
        .await
}

/// The `{text}` of the lock notice: the last six updates, numbered, each after a blank line.
fn updates_text(updates: &[(i64, String)]) -> String {
    let skip = updates.len().saturating_sub(6);
    updates
        .iter()
        .enumerate()
        .skip(skip)
        .map(|(n, (author, text))| {
            format!(
                "\n{} **UPDATE {}** (<@{author}>):\n{ARROW} {text}",
                brim_logging::emoji::PIN,
                n + 1
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

pub(crate) fn lock_name(k: &LockKind) -> String {
    match k {
        LockKind::Server => "server channels".into(),
        LockKind::Blind => "hidden server channels".into(),
        LockKind::Channel(c) => format!("<#{c}>"),
        LockKind::Role => "server roles".into(),
        LockKind::Join(JoinLock::Kick) => "kick new members".into(),
        LockKind::Join(JoinLock::Ban) => "ban new members".into(),
        LockKind::All => "everything".into(),
        LockKind::Mixed {
            channels,
            roles,
            joins,
        } => [
            (*channels, "server channels"),
            (*roles, "server roles"),
            (*joins, "ban new members"),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, n)| *n)
        .collect::<Vec<_>>()
        .join(" + "),
    }
}

pub const LOCK_TYPES: &str =
    "Lock type: server (sc), blind, role (r), channel (c), kick (k), ban (b) or all (s)";

/// A lock command's answer: `text` for compact replies, `embed` otherwise.
pub struct Reply {
    pub text: String,
    pub embed: Embed,
    /// The Bot Messages entry of the embed and its values.
    pub(crate) entry: Entry,
}

/// An answer's entry key and the values an edited version of it fills.
pub(crate) type Entry = (&'static str, Vec<(&'static str, String)>);

/// The server's edited version of answer entry `key` in place of the built `embed`, when it has one.
async fn own(app: &App, gid: Id<GuildMarker>, (key, vars): &Entry, embed: Embed) -> Embed {
    let vars: Vec<(&str, &str)> = vars.iter().map(|(k, v)| (*k, v.as_str())).collect();
    debug_assert!(brim_logging::botmsg::one_embed(key), "{key}");
    let said = crate::reply::say(app, gid, key, &vars).await;
    match said.edited {
        true => said.embeds.into_iter().next().unwrap_or(embed),
        false => embed,
    }
}

impl Reply {
    async fn own(mut self, app: &App, gid: Id<GuildMarker>) -> Self {
        self.embed = own(app, gid, &self.entry, self.embed).await;
        self
    }
}

pub(crate) fn fail(lift: bool, text: String) -> Reply {
    let (title, key) = if lift {
        ("Unlock Result:", "reply.lock.unlock_result")
    } else {
        ("Lock Result:", "reply.lock.lock_result")
    };
    let embed = Log::new(title, BLUE)
        .text(&format!("{ARROW} {text}"))
        .build();
    let entry = (key, vec![("result", text.clone())]);
    Reply { text, embed, entry }
}

/// [`fail`] with the sentence of the short reply entry `key`. An edited version with an embed
/// replaces the result embed; one with only text goes into the usual result embed.
async fn fail_key(
    app: &App,
    gid: Id<GuildMarker>,
    lift: bool,
    key: &str,
    vars: &[(&str, &str)],
) -> Reply {
    let mut said = crate::reply::say(app, gid, key, vars).await;
    // Compact replies send only the text: a saved embed with none keeps the default sentence.
    if said.text.is_empty() {
        said.text = crate::reply::default_line(key, vars);
    }
    let r = fail(lift, said.text);
    match said.edited {
        true => Reply {
            embed: said.embeds.into_iter().next().unwrap_or(r.embed),
            ..r
        },
        false => r.own(app, gid).await,
    }
}

/// Shown while a server-wide lock or unlock runs; replaced by the result.
pub async fn loading(
    app: &App,
    gid: Id<GuildMarker>,
    kind: Option<&LockKind>,
    lift: bool,
) -> Embed {
    let (embed, entry) = loading_embed(kind, lift);
    own(app, gid, &entry, embed).await
}

pub(crate) fn loading_embed(kind: Option<&LockKind>, lift: bool) -> (Embed, Entry) {
    let name = kind.map_or("all".into(), type_name);
    let (title, verb, key) = if lift {
        ("Brim Unlocking:", "Disabling", "reply.lock.unlocking")
    } else {
        ("Brim Lockdown:", "Enabling", "reply.lock.locking")
    };
    let embed = Log::new(title, BLUE)
        .text(&format!("{RUNNING} {verb} `{name}` lockdown!"))
        .build();
    (embed, (key, vec![("lock_type", name)]))
}

/// `server channels` -> `Server channels`, as the Type line shows it.
fn type_name(k: &LockKind) -> String {
    let n = lock_name(k);
    let mut c = n.chars();
    c.next()
        .map_or(n.clone(), |f| f.to_uppercase().chain(c).collect())
}

/// The finished lock or unlock, with how long it took.
pub(crate) fn finished(
    kind: Option<&LockKind>,
    name: String,
    lift: bool,
    took: Duration,
    actor: Id<UserMarker>,
) -> Reply {
    if let Some(LockKind::Channel(c)) = kind {
        let (color, icon, done, body, key) = if lift {
            (
                GREEN,
                UNLOCK,
                "unlocked",
                "Everyone now has access to this channel.",
                "reply.lock.channel_unlocked",
            )
        } else {
            (
                RED,
                LOCK,
                "locked",
                "You will gain access again once the lockdown is lifted.",
                "reply.lock.channel_locked",
            )
        };
        let embed = Log::new("", color)
            .text(&format!("{icon} **<#{c}> has been {done}!**"))
            .text(body)
            .build();
        return Reply {
            text: format!("<#{c}> has been {done}"),
            embed,
            entry: (key, vec![("channel", format!("<#{c}>"))]),
        };
    }
    let ms = took.as_secs_f64() * 1000.0;
    let (title, icon, line, ok, verb, key) = if lift {
        (
            "Brim Unlocking:",
            UNLOCK,
            "has been lifted",
            "Unlocking",
            "unlocking",
            "reply.lock.unlocked",
        )
    } else {
        (
            "Brim Lockdown:",
            LOCK,
            "has been successfully enforced",
            "Lockdown",
            "locking down",
            "reply.lock.locked",
        )
    };
    let embed = Log::new(title, GREEN)
        .text(&format!(
            "{icon} `{name}` lockdown mode {line} in `{ms:.0} ms`."
        ))
        .text("")
        .text(&format!("{YES} **{ok} successful!**"))
        .text(&format!(
            "{ARROW} *Brim has finished {verb} in `{ms:.2} ms`.*"
        ))
        .text(&format!("{MODERATOR} **Staff:** <@{actor}> `{actor}`"))
        .line("Type", &name)
        .build();
    let entry = vec![
        ("lock_type", name.clone()),
        ("took", format!("{ms:.0}")),
        ("took_exact", format!("{ms:.2}")),
        ("moderator", format!("<@{actor}> `{actor}`")),
    ];
    Reply {
        text: format!("{ok} successful: {name} ({ms:.0} ms)"),
        embed,
        entry: (key, entry),
    }
}

/// A bare prefix `lock`: the active locks, or how to add one.
pub async fn overview(app: &App, gid: Id<GuildMarker>) -> Result<Embed> {
    let active = active(app, gid).await?;
    let prefix = app.cfg(gid.get()).await?.misc.prefix.clone();
    let (embed, entry) = overview_embed(&active, &prefix);
    Ok(own(app, gid, &entry, embed).await)
}

pub(crate) fn overview_embed(active: &[LockKind], prefix: &str) -> (Embed, Entry) {
    let mut log = Log::new("Active lockdown modes:", RED);
    if active.is_empty() {
        log = log
            .text(&format!(
                "{NO} There are no active lockdown modes currently!"
            ))
            .text("")
            .text(&format!("{ANNOUNCE} **Add a lockdown:**"))
            .text(&format!(
                "You can add a lockdown by doing `{prefix}lock ?t [TYPE]`"
            ));
    }
    let locks: Vec<String> = active
        .iter()
        .map(|k| format!("{LOCK} {}", type_name(k)))
        .collect();
    for l in &locks {
        log = log.text(l);
    }
    let entry = match active.is_empty() {
        true => (
            "reply.lock.none_active",
            vec![("prefix", prefix.to_string())],
        ),
        false => ("reply.lock.active", vec![("locks", locks.join("\n"))]),
    };
    (log.build(), entry)
}

/// Lock or unlock the server; shared by the prefix and slash commands. `kind` overrides the dashboard's lock type.
pub async fn command(
    app: &App,
    gid: Id<GuildMarker>,
    (actor_id, actor): (Id<UserMarker>, &brim_core::permits::Level),
    lift: bool,
    kind: Option<LockKind>,
    duration_s: Option<i64>,
) -> Result<Reply> {
    if !actor.has("lockdown") {
        let key = if lift {
            "reply.lock.no_permit_unlock"
        } else {
            "reply.lock.no_permit_lock"
        };
        return Ok(fail_key(app, gid, lift, key, &[]).await);
    }
    if let Some(why) = crate::commands::gated(app, gid, actor_id, actor, "lockdown").await? {
        return Ok(fail(lift, why).own(app, gid).await);
    }
    let start = Instant::now();
    if lift {
        // Lifting a lock needs the same permit as setting it, for every lock `unlock` lifts: a
        // named kind lifts each active lock that overlaps it, also a combined one.
        let lifts: Vec<LockKind> = active(app, gid)
            .await?
            .into_iter()
            .filter(|a| kind.as_ref().is_none_or(|k| k.overlaps(a)))
            .chain(kind.clone())
            .collect();
        if let Some(p) = lifts.iter().find_map(|k| missing(|p| actor.has(p), k)) {
            return Ok(fail_key(
                app,
                gid,
                lift,
                "reply.lock.unlock_needs_permit",
                &[("permit", p)],
            )
            .await);
        }
        // Named before the locks are gone, for the Type line.
        let name = match &kind {
            Some(k) => type_name(k),
            None => active(app, gid)
                .await?
                .iter()
                .map(type_name)
                .collect::<Vec<_>>()
                .join(" + "),
        };
        return Ok(match unlock_by_staff(app, gid, kind.as_ref()).await? {
            0 => fail_key(app, gid, lift, "reply.lock.nothing_to_unlock", &[]).await,
            _ => {
                finished(kind.as_ref(), name, lift, start.elapsed(), actor_id)
                    .own(app, gid)
                    .await
            }
        });
    }
    let kind = match kind {
        Some(k) => k,
        None => app.cfg(gid.get()).await?.lockdown_prefs.kind(),
    };
    let name = lock_name(&kind);
    if let Some(p) = missing(|p| actor.has(p), &kind) {
        let vars = [("lock", name.as_str()), ("permit", p)];
        return Ok(fail_key(app, gid, lift, "reply.lock.lock_needs_permit", &vars).await);
    }
    // The reply names what the lock takes: a combined lock skips the parts already locked.
    let took = kind
        .rest(&holding(app, gid).await?)
        .unwrap_or_else(|| kind.clone());
    Ok(if lock_for(app, gid, kind.clone(), duration_s).await? {
        finished(
            Some(&took),
            type_name(&took),
            lift,
            start.elapsed(),
            actor_id,
        )
        .own(app, gid)
        .await
    } else {
        fail_key(
            app,
            gid,
            lift,
            "reply.lock.already_covered",
            &[("lock", name.as_str())],
        )
        .await
    })
}

/// [`lock_for`] with no end.
#[cfg(test)]
pub async fn lock(app: &App, gid: Id<GuildMarker>, kind: LockKind) -> Result<bool> {
    lock_for(app, gid, kind, None).await
}

#[cfg(test)]
mod exact_tests;
#[cfg(test)]
mod tests {
    use super::*;

    /// A saved refusal that is only an embed still has a sentence for compact replies.
    #[tokio::test]
    async fn an_embed_only_refusal_keeps_its_sentence() {
        let Some(t) = crate::test_support::T::new(874).await else {
            return;
        };
        let gid = t.g(0);
        t.server_config(0, t.owner(), serde_json::json!({})).await;
        sqlx::query("INSERT INTO bot_messages (guild_id, key, message, updated_by) VALUES ($1, 'reply.lock.no_permit_lock', $2, 1)")
            .bind(gid.get() as i64)
            .bind(serde_json::json!({"embeds": [{"description": "Ask staff."}]}))
            .execute(&t.app.pool)
            .await
            .unwrap();
        let actor = (Id::new(t.base + 5), &brim_core::permits::Level::None);
        let r = command(&t.app, gid, actor, false, None, None)
            .await
            .unwrap();
        assert!(!r.text.is_empty());
        assert_eq!(r.embed.description.as_deref(), Some("Ask staff."));
        t.exec("DELETE FROM bot_messages WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    /// A deleted locked channel ends its lock, and with the last lock its update texts.
    #[tokio::test]
    async fn a_deleted_channel_takes_the_lock_updates_with_the_last_lock() {
        let Some(t) = crate::test_support::T::new(122).await else {
            return;
        };
        let gid = t.g(0);
        t.server_config(0, t.owner(), serde_json::json!({})).await;
        t.set(|m| m.gone_channels.push(5));
        let lock = Snapshot {
            kind: Some(LockKind::Channel(5)),
            ..Default::default()
        };
        store::save_lock(&t.app.pool, gid.get(), &lock)
            .await
            .unwrap();
        t.exec("INSERT INTO lock_updates (guild_id, author_id, message) VALUES ($1, 2, 'old')")
            .await;
        channel_gone(&t.app, gid, &LockKind::Channel(5))
            .await
            .unwrap();
        let left = "SELECT count(*) FROM lock_updates WHERE guild_id = $1";
        assert_eq!(t.count(left).await, 0);
        t.cleanup().await;
    }

    /// No DB needed, so CI catches a twilight upgrade that drops the vendored patch: a role read
    /// from Discord keeps bits twilight does not know (1<<48, Set Voice Channel Status).
    #[test]
    fn twilight_keeps_unknown_permission_bits() {
        let bits = (1u64 << 48) | (1 << 47) | 8;
        let role: twilight_model::guild::Role = serde_json::from_value(serde_json::json!({
            "id": "5", "name": "r", "color": 0, "colors": {"primary_color": 0}, "hoist": false,
            "managed": false, "mentionable": false, "permissions": bits.to_string(),
            "position": 1, "flags": 0
        }))
        .unwrap();
        assert_eq!(role.permissions.bits(), bits);
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres. Lifting a lock drops its timer
    /// (not another lock's) and tells panic mode the role lock is no longer its own.
    #[tokio::test]
    async fn a_lifted_lock_takes_its_timers_with_it() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let pool = brim_core::db::connect(&url).await.unwrap();
        let app = App::new(
            twilight_http::Client::new(String::new()),
            twilight_http::Client::new(String::new()),
            pool,
            brim_automod::discord_api::Api::new(""),
            Id::new(1),
        );
        let gid = Id::new(6_470_000_000 + std::process::id() as u64);
        let g = gid.get() as i64;
        let later = now_secs() + 600;
        for kind in [LockKind::Role, LockKind::Channel(5)] {
            let job = serde_json::json!({ "lock": kind });
            brim_core::jobs::enqueue(&app.pool, g, "unlock", job, later)
                .await
                .unwrap();
        }
        let end = serde_json::json!({ "unlock": true, "locked": false });
        brim_core::jobs::enqueue(&app.pool, g, "panic_end", end, later)
            .await
            .unwrap();
        let jobs = || async {
            let rows: Vec<(String, serde_json::Value)> = sqlx::query_as(
                "SELECT kind, payload FROM scheduled_jobs WHERE guild_id = $1 ORDER BY id",
            )
            .bind(g)
            .fetch_all(&app.pool)
            .await
            .unwrap();
            rows
        };
        crate::panic::own_lock(&app, gid, crate::panic::ROLE_LOCK, true).await;
        assert_eq!(jobs().await[2].1["locked"], true);
        forget_timers(&app, gid, &LockKind::Role).await;
        let left = jobs().await;
        assert_eq!(left.len(), 2);
        assert_eq!(left[0].1["lock"], serde_json::json!(LockKind::Channel(5)));
        assert_eq!(left[1].1["locked"], false);
        sqlx::query("DELETE FROM scheduled_jobs WHERE guild_id = $1")
            .bind(g)
            .execute(&app.pool)
            .await
            .unwrap();
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres. A channel lock whose channel a
    /// restore made again moves to the new id with its timer, and puts back the new channel's
    /// overwrites on unlock.
    #[tokio::test]
    async fn a_channel_lock_moves_to_the_remade_channel() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let pool = brim_core::db::connect(&url).await.unwrap();
        let app = App::new(
            twilight_http::Client::new(String::new()),
            twilight_http::Client::new(String::new()),
            pool,
            brim_automod::discord_api::Api::new(""),
            Id::new(1),
        );
        let gid = Id::new(6_480_000_000 + std::process::id() as u64);
        let g = gid.get() as i64;
        let old = Snapshot {
            kind: Some(LockKind::Channel(5)),
            channel_denies: vec![(5, 10), (5, 11)],
            prior: vec![(5, 10, 1, 2)],
            ..Default::default()
        };
        store::save_lock(&app.pool, gid.get(), &old).await.unwrap();
        let job = serde_json::json!({ "lock": LockKind::Channel(5) });
        brim_core::jobs::enqueue(&app.pool, g, "unlock", job, now_secs() + 600)
            .await
            .unwrap();
        let map = std::collections::HashMap::from([(5, 50), (11, 110)]);
        let snap = moved_channel_lock(&old, 50, &map, &[(110, 4, 8), (99, 1, 1)]);
        assert_eq!(snap.kind, Some(LockKind::Channel(50)));
        assert_eq!(snap.channel_denies, [(50, 10), (50, 110)]);
        // Role 10 has no overwrite on the new channel: the unlock deletes the one the lock made.
        assert_eq!(snap.prior, [(50, 110, 4, 8)]);
        move_lock_rows(&app, gid, &old, &snap).await.unwrap();
        assert_eq!(store::locks(&app.pool, gid.get()).await.unwrap(), [snap]);
        let lock: serde_json::Value =
            sqlx::query_scalar("SELECT payload->'lock' FROM scheduled_jobs WHERE guild_id = $1")
                .bind(g)
                .fetch_one(&app.pool)
                .await
                .unwrap();
        assert_eq!(lock, serde_json::json!(LockKind::Channel(50)));
        for q in [
            "DELETE FROM scheduled_jobs WHERE guild_id = $1",
            "DELETE FROM lock_snapshots WHERE guild_id = $1",
        ] {
            sqlx::query(q).bind(g).execute(&app.pool).await.unwrap();
        }
    }

    #[test]
    fn lock_replies_read_like_the_panels() {
        assert_eq!(type_name(&LockKind::Server), "Server channels");
        let r = finished(
            Some(&LockKind::Channel(5)),
            String::new(),
            true,
            Duration::ZERO,
            Id::new(1),
        );
        assert_eq!(r.text, "<#5> has been unlocked");
        let r = finished(
            Some(&LockKind::Role),
            "Roles".into(),
            false,
            Duration::from_micros(390_110),
            Id::new(1),
        );
        assert_eq!(r.text, "Lockdown successful: Roles (390 ms)");
        assert!(r.embed.description.unwrap().contains("`390.11 ms`"));
    }

    #[test]
    fn lock_notice_numbers_updates_past_the_dropped_ones() {
        let notice = |u: &[(i64, String)]| {
            crate::reply::bot_embed(
                "reply.lock.locked_notice",
                None,
                &[("text", &updates_text(u))],
            )
        };
        let e = notice(&[]);
        assert_eq!(e.color, Some(RED));
        assert!(!e.description.unwrap().contains("UPDATE"));
        let ups: Vec<(i64, String)> = (1..=8).map(|n| (7, format!("note {n}"))).collect();
        let d = notice(&ups).description.unwrap();
        assert!(
            !d.contains("UPDATE 2**")
                && d.contains("**UPDATE 3** (<@7>):")
                && d.contains("UPDATE 8")
        );
        assert!(d.contains("note 8"));
        // Byte-equal to the notice the code built before it became an entry.
        let two = notice(&ups[..2]).description.unwrap();
        let (up, ar) = ("📢", "▸");
        let old = format!(
            "{up} Staff have locked this server down.\n{ar} You cannot see or talk in the channels until the lockdown ends.\n{ar} **Hang tight while staff sort everything out.**\n\n📌 **UPDATE 1** (<@7>):\n{ar} note 1\n\n📌 **UPDATE 2** (<@7>):\n{ar} note 2"
        );
        assert_eq!(two.replace('\u{fe0f}', ""), old.replace('\u{fe0f}', ""));
    }

    #[test]
    fn a_stripped_role_is_judged_by_its_saved_permissions() {
        let info = std::sync::Arc::new(crate::hierarchy::GuildInfo {
            owner: Id::new(1),
            roles: Default::default(),
            role_perms: [(Id::new(5), 1 << 10), (Id::new(6), 0)].into(),
            managed: Default::default(),
            bots: Default::default(),
            unpermittable: Default::default(),
            parents: Default::default(),
            channels: Default::default(),
            nsfw: Default::default(),
            voice: Default::default(),
            bot_top: 0,
            bot_perms: 1 << 3,
            fetched: Instant::now(),
        });
        let lock: Snapshot = serde_json::from_value(serde_json::json!({
            "kind": null, "role_perms": [[5, 8], [9, 8]], "channel_denies": [],
            "join_lock": false, "invites_paused": false
        }))
        .unwrap();
        let got = with_saved(info.clone(), &[lock]);
        assert_eq!(got.role_perms[&Id::new(5)], (1 << 10) | 8);
        assert_eq!(got.role_perms[&Id::new(6)], 0);
        assert!(!got.role_perms.contains_key(&Id::new(9)), "deleted since");
        assert!(std::sync::Arc::ptr_eq(
            &with_saved(info.clone(), &[]),
            &info
        ));
    }

    #[test]
    fn join_lock_maps_from_kind() {
        assert_eq!(
            join_lock_of(&LockKind::Join(JoinLock::Kick)),
            Some(JoinLock::Kick)
        );
        assert_eq!(join_lock_of(&LockKind::All), Some(JoinLock::Ban));
        assert_eq!(join_lock_of(&LockKind::Server), None);
        assert_eq!(join_lock_of(&LockKind::Channel(1)), None);
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres.
    #[tokio::test]
    async fn join_lock_reads_saved_snapshot() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let pool = brim_core::db::connect(&url).await.unwrap();
        let gid = 4_000_000_000_000_000_000 + std::process::id() as u64;
        let who = Who {
            main: &[],
            staff: &[],
            brim: &[],
        };
        let p = plan(&LockKind::Join(JoinLock::Kick), gid, who, &[], false);
        store::save_lock(&pool, gid, &p.snapshot).await.unwrap();
        let on = |l: Vec<Snapshot>| join_locks(&l).map(|l| l.1).next();
        assert_eq!(
            on(store::locks(&pool, gid).await.unwrap()),
            Some(JoinLock::Kick)
        );
        store::take_lock(&pool, gid, &p.snapshot).await.unwrap();
        assert_eq!(on(store::locks(&pool, gid).await.unwrap()), None);
        store::drop_lock(&pool, gid, &p.snapshot).await.unwrap();
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres. The active locks are read once and
    /// kept, until a lock write forgets them.
    #[tokio::test]
    async fn active_locks_are_kept_until_a_lock_write() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let pool = brim_core::db::connect(&url).await.unwrap();
        let app = App::new(
            twilight_http::Client::new(String::new()),
            twilight_http::Client::new(String::new()),
            pool,
            brim_automod::discord_api::Api::new(""),
            Id::new(1),
        );
        let gid = 4_200_000_000_000_000_000 + std::process::id() as u64;
        // A lock write in another test's server during the read keeps nothing: read again.
        while !LOCKS.lock().unwrap().1.contains_key(&gid) {
            assert!(active_locks(&app, gid).await.unwrap().is_empty());
        }
        let snap: Snapshot = serde_json::from_value(serde_json::json!({
            "kind": "Role", "role_perms": [[5, 8]], "channel_denies": [],
            "join_lock": false, "invites_paused": false
        }))
        .unwrap();
        store::save_lock(&app.pool, gid, &snap).await.unwrap();
        assert!(active_locks(&app, gid).await.unwrap().is_empty(), "kept");
        forget_locks(gid);
        assert_eq!(active_locks(&app, gid).await.unwrap().len(), 1);
        store::take_lock(&app.pool, gid, &snap).await.unwrap();
        store::drop_lock(&app.pool, gid, &snap).await.unwrap();
    }
}
