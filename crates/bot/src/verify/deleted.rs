//! The verification channel was deleted: make it again and deal with whoever deleted it.

use super::{adopt, CHANNEL_LOCKS};
use crate::{
    app::{now_secs, App},
    events::send_log,
};
use anyhow::Result;
use brim_logging::{Log, LogKind};
use std::{collections::BTreeMap, sync::Mutex};
use twilight_model::{
    channel::Channel,
    guild::audit_log::{AuditLogEntry, AuditLogEventType as A},
    id::{
        marker::{ChannelMarker, GuildMarker},
        Id,
    },
};

/// New verification channels per server in [`REMAKE_WINDOW`]; the next delete is left alone.
const REMAKE_CAP: usize = 3;
const REMAKE_WINDOW: i64 = 600;
type Seen<K, V> = Mutex<BTreeMap<K, V>>;
/// Per guild: when the bot made a verification channel again.
static REMADE: Seen<u64, Vec<i64>> = Mutex::new(BTreeMap::new());
/// Deleted verification channels, kept for the audit entry that names who deleted them.
static DELETED: Seen<u64, Deleted> = Mutex::new(BTreeMap::new());

struct Deleted {
    name: String,
    remade: Remade,
    at: i64,
}

/// Whether a deleted verification channel was made again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Remade {
    Pending,
    Made(Id<ChannelMarker>),
    Not,
}
/// (guild, user) -> when they deleted the verification channel, kept a day.
static DELETERS: Seen<(u64, u64), i64> = Mutex::new(BTreeMap::new());

/// The verification channel `id` was deleted and Brim made it again: a recreate from a
/// backup leaves it out, so there are not two (P16).
pub(crate) fn remade(id: u64) -> bool {
    DELETED
        .lock()
        .unwrap()
        .get(&id)
        .is_some_and(|d| matches!(d.remade, Remade::Made(_)))
}

/// Counts a remake in `times` unless [`REMAKE_CAP`] were made in the window.
pub(crate) fn remake_allowed(times: &mut Vec<i64>, now: i64) -> bool {
    times.retain(|t| now - t < REMAKE_WINDOW);
    let ok = times.len() < REMAKE_CAP;
    if ok {
        times.push(now);
    }
    ok
}

/// One more new verification channel in this server, or no more for now ([`REMAKE_CAP`]).
pub(super) fn may_remake(gid: Id<GuildMarker>) -> bool {
    let mut all = REMADE.lock().unwrap();
    remake_allowed(all.entry(gid.get()).or_default(), now_secs())
}

/// When Brim made the last new verification channel in this server.
pub(super) fn last_made(gid: Id<GuildMarker>) -> Option<i64> {
    REMADE.lock().unwrap().get(&gid.get())?.last().copied()
}

#[derive(Debug, PartialEq, Eq)]
enum Deleter {
    Ignore,
    DmOwner,
    Quarantine,
    /// The level could not be read: the channel is made again, nobody is punished.
    Unread,
}

/// What happens to whoever deleted the verification channel. Trusted (Owner, Extra Owner,
/// Trusted Admin) get one warning; the Discord server owner cannot be quarantined. `trusted` is
/// `None` when the owner or the level could not be read.
fn deleted_by(
    is_me: bool,
    trusted: Option<bool>,
    server_owner: bool,
    deleted_before: bool,
) -> Deleter {
    match trusted {
        _ if is_me => Deleter::Ignore,
        None => Deleter::Unread,
        Some(t) if server_owner || (t && !deleted_before) => Deleter::DmOwner,
        Some(_) => Deleter::Quarantine,
    }
}

/// The verification channel was deleted: make it again where it was (at most [`REMAKE_CAP`] in
/// 10 minutes), and remember it for [`on_audit`], which learns who deleted it.
pub async fn on_channel_delete(app: &App, c: &Channel) -> Result<()> {
    let Some(gid) = c.guild_id else {
        return Ok(());
    };
    let cfg = app.cfg(gid.get()).await?;
    if !cfg.verification.enabled || cfg.verification.channel != Some(c.id) {
        return Ok(());
    }
    super::panel::unseen(gid);
    // A restore or nuke revert that runs puts the channel back itself and points the setting at
    // it: wait for it, then look again, so the channel is not made twice (P16).
    if crate::backup::rewriting(gid) {
        crate::backup::after_rewrites(gid).await;
        let cfg = app.cfg(gid.get()).await?;
        if cfg.verification.channel != Some(c.id) {
            return Ok(());
        }
    }
    let name = c.name.clone().unwrap_or_else(|| "verification".into());
    let now = now_secs();
    // Noted before the remake, so an audit entry that comes in meanwhile still finds it.
    let note = |remade| {
        let mut deleted = DELETED.lock().unwrap();
        deleted.retain(|_, d: &mut Deleted| now - d.at < REMAKE_WINDOW);
        deleted.insert(
            c.id.get(),
            Deleted {
                name: name.clone(),
                remade,
                at: now,
            },
        );
    };
    note(Remade::Pending);
    let lock = CHANNEL_LOCKS.of(gid.get());
    let _one_at_a_time = lock.lock().await;
    // A time limit that ran out found it gone and made it meanwhile.
    if let Some(ch) = app.cfg(gid.get()).await?.verification.channel {
        if ch != c.id {
            note(Remade::Made(ch));
            return Ok(());
        }
    }
    let remade = if may_remake(gid) {
        match remake(app, gid, c, &name).await {
            Ok(id) => Remade::Made(id),
            Err(e) => {
                let why = crate::http_err::why(&e);
                let vars = [("channel.name", name.as_str()), ("error", &why)];
                alert(app, gid, deleted_log("not_remade", &vars)).await;
                Remade::Not
            }
        }
    } else {
        let vars = [
            ("channel.name", name.as_str()),
            ("count", &REMAKE_CAP.to_string()),
        ];
        alert(app, gid, deleted_log("deleted_again", &vars)).await;
        Remade::Not
    };
    note(remade);
    Ok(())
}

/// The log of entry `log.anti_nuke.verification_channel_<kind>`.
pub(crate) fn deleted_log(kind: &str, vars: &[(&str, &str)]) -> Log {
    brim_logging::overlay::security_log(
        "Verification Channel Deleted",
        &format!("log.anti_nuke.verification_channel_{kind}"),
        vars,
    )
}

/// The anti-nuke log and a DM to the owner with the log's text.
async fn alert(app: &App, gid: Id<GuildMarker>, log: Log) {
    let text = log.lines_text();
    if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
        tracing::warn!(?e, "verification channel log failed");
    }
    crate::reply::dm_owner(app, gid, "dm.security", &text).await;
}

/// A new channel with the deleted one's name, category, position and overwrites, the quarantine
/// role's set to the verification shape (the old one may have been broken), and with Brim's own
/// entry, so Brim can post there without Administrator. Once it exists it
/// counts as made; a failed save or panel post is reported on its own.
async fn remake(
    app: &App,
    gid: Id<GuildMarker>,
    c: &Channel,
    name: &str,
) -> Result<Id<ChannelMarker>> {
    let mut overwrites = c.permission_overwrites.clone().unwrap_or_default();
    let q = app.cfg(gid.get()).await?.antinuke.quarantine_role;
    let own = brim_core::shapes::verification_own(app.me.get(), q.map(|q| q.get()));
    overwrites.retain(|o| own.iter().all(|n| n.target != o.id.get()));
    let mut all = brim_core::make::overwrites(&own);
    all.extend(overwrites.iter().map(|o| serde_json::json!(o)));
    let ch = crate::make::channel(
        app,
        gid,
        name,
        twilight_model::channel::ChannelType::GuildText,
        brim_core::make::Access::Own(all),
        serde_json::json!({"parent_id": c.parent_id, "position": c.position.unwrap_or(0).max(0),
            "topic": c.topic}),
    )
    .await?;
    if let Err(e) = adopt(app, gid, ch).await {
        let why = crate::http_err::why(&e);
        let channel = format!("<#{}>", ch);
        let vars = [("channel", channel.as_str()), ("error", &why)];
        alert(app, gid, deleted_log("not_set_up", &vars)).await;
    }
    Ok(ch)
}

/// The audit entry of a verification channel delete names who did it: tell the owner, and
/// quarantine them per [`deleted_by`].
pub async fn on_audit(app: &App, e: &AuditLogEntry) -> Result<()> {
    let (A::ChannelDelete, Some(gid), Some(actor), Some(target)) =
        (e.action_type, e.guild_id, e.user_id, e.target_id)
    else {
        return Ok(());
    };
    let peek = || {
        DELETED
            .lock()
            .unwrap()
            .get(&target.get())
            .map(|d| (d.name.clone(), d.remade))
    };
    let mut found = peek();
    // Wait while the gateway delete has not come in yet, or the new channel is being made.
    let unseen =
        found.is_none() && app.cfg(gid.get()).await?.verification.channel == Some(target.cast());
    if unseen || matches!(found, Some((_, Remade::Pending))) {
        for _ in 0..20 {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            found = peek();
            if found.as_ref().is_some_and(|f| f.1 != Remade::Pending) {
                break;
            }
        }
    }
    let Some((name, remade)) = found else {
        return Ok(());
    };
    DELETED.lock().unwrap().remove(&target.get());
    // An error is never read as "not trusted" before a quarantine: unread punishes nobody.
    let owner = match app.guild_info(gid).await {
        Ok(i) => Some(i.owner),
        Err(e) => {
            tracing::warn!(?e, %gid, "verification channel delete: owner lookup failed");
            None
        }
    };
    let trusted = match owner {
        Some(o) => match app.level(gid, o, actor).await {
            Ok(level) => Some(level.immune()),
            Err(e) => {
                tracing::warn!(?e, %gid, %actor, "verification channel delete: level lookup failed");
                None
            }
        },
        None => None,
    };
    // The bot owner: a Discord owner paused by a rescue claim is not told it was them.
    let is_owner = owner.is_some() && app.bot_owner(gid).await.ok() == Some(actor);
    let now = now_secs();
    let before = {
        let mut d = DELETERS.lock().unwrap();
        d.retain(|_, at| now - *at < 86_400);
        d.insert((gid.get(), actor.get()), now).is_some()
    };
    let made = match remade {
        Remade::Made(id) => format!("Brim made a new one: <#{id}>."),
        Remade::Pending => "Brim is making a new one.".into(),
        Remade::Not => "Brim did not make a new one.".into(),
    };
    let deleted = format!(
        "The verification channel #{name} was deleted by {}. {made}",
        brim_core::people::person(actor)
    );
    let by = brim_core::people::person(actor);
    let vars = [
        ("channel.name", name.as_str()),
        ("by", by.as_str()),
        ("made", made.as_str()),
    ];
    match deleted_by(actor == app.me, trusted, is_owner, before) {
        Deleter::Ignore => {}
        Deleter::Unread => alert(app, gid, deleted_log("level_unread", &vars)).await,
        Deleter::DmOwner if is_owner => {
            alert(app, gid, deleted_log("deleted_by_owner", &vars)).await
        }
        Deleter::DmOwner => alert(app, gid, deleted_log("deleted_by_trusted", &vars)).await,
        Deleter::Quarantine => {
            let why = "Deleted the verification channel";
            match crate::antinuke::quarantine_actor(app, gid, actor, why).await {
                // The quarantine has its own anti-nuke log.
                Ok(done) => {
                    let what = if done.applied == crate::antinuke::Applied::Kicked {
                        "was kicked (the bot could not be quarantined)"
                    } else {
                        "was quarantined"
                    };
                    let text = format!("{deleted} {} {what}.", brim_core::people::person(actor));
                    crate::reply::dm_owner(app, gid, "dm.security", &text).await
                }
                Err(e) => {
                    let why = crate::http_err::why(&e);
                    let vars = [vars[0], vars[1], vars[2], ("error", why.as_str())];
                    alert(app, gid, deleted_log("not_quarantined", &vars)).await
                }
            }
        }
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn at_most_three_new_channels_in_ten_minutes() {
        let mut times = vec![];
        assert!(remake_allowed(&mut times, 0));
        assert!(remake_allowed(&mut times, 100));
        assert!(remake_allowed(&mut times, 200));
        assert!(!remake_allowed(&mut times, 300));
        assert!(!remake_allowed(&mut times, 599));
        // The first one is 10 minutes old: room for one more.
        assert!(remake_allowed(&mut times, 600));
        assert!(!remake_allowed(&mut times, 601));
    }

    #[test]
    fn who_deleted_the_channel_decides_the_quarantine() {
        use Deleter::*;
        // (is me, trusted, server owner, deleted before)
        assert_eq!(deleted_by(true, Some(false), false, false), Ignore);
        assert_eq!(deleted_by(true, None, false, false), Ignore);
        assert_eq!(deleted_by(false, Some(false), false, false), Quarantine);
        assert_eq!(deleted_by(false, Some(true), false, false), DmOwner);
        assert_eq!(deleted_by(false, Some(true), false, true), Quarantine);
        assert_eq!(deleted_by(false, Some(true), true, false), DmOwner);
        assert_eq!(deleted_by(false, Some(true), true, true), DmOwner);
        // A failed lookup punishes nobody, also for a repeat deleter.
        assert_eq!(deleted_by(false, None, false, false), Unread);
        assert_eq!(deleted_by(false, None, false, true), Unread);
    }
}
