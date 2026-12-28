//! The panel (the Verify button) in the verification channel: posted once for each channel,
//! whoever made the channel and however often the settings are saved.

use super::{
    limit::{self, Who},
    verify_panel, CHANNEL_LOCKS, START,
};
use crate::{app::App, hierarchy::GuildInfo};
use anyhow::Result;
use std::{collections::BTreeMap, sync::Mutex, time::Instant};
use twilight_model::{
    channel::{
        message::component::Component,
        permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
        Channel, ChannelType,
    },
    guild::{Member, Permissions},
    id::{
        marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker, UserMarker},
        Id,
    },
};
use twilight_util::permission_calculator::PermissionCalculator;

/// Posts the panel in the saved verification channel when Brim has not posted it there. Runs
/// after each save, so a channel the dashboard's setup made gets its panel, also when the bot was
/// down at the save.
pub(crate) async fn ensure(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    let found = check(app, gid, false).await?;
    let v = &app.cfg(gid.get()).await?.verification;
    if !v.enabled && found == Look::Hidden {
        tracing::info!(%gid, "no Verify button: new members do not see the verification channel");
    }
    // The first join makes a channel, not a save.
    if v.channel.is_some() || !v.enabled {
        // The save may be the fix, or have broken it.
        super::no_way_in(app, gid).await?;
    }
    Ok(())
}

/// What [`look`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    There,
    /// It was gone: posted now, in a new channel when the channel was gone too.
    New,
    /// It is there, and new members do not see it.
    Hidden,
    /// There is none now, and why, for staff.
    Not(&'static str),
}

/// Who sees the button of a server.
#[derive(Clone)]
struct Sight {
    /// When this was read; None: something changed since.
    at: Option<Instant>,
    channel: Option<Id<ChannelMarker>>,
    /// New members see it.
    open: bool,
    /// The roles through which they do.
    ways: Vec<Id<RoleMarker>>,
    /// What the channel says of who sees it.
    ows: Vec<PermissionOverwrite>,
}

/// The last look at each server's button. An old one stays, to see what a new one changed.
static SEEN: Mutex<BTreeMap<u64, Sight>> = Mutex::new(BTreeMap::new());
const SEEN_FOR: std::time::Duration = std::time::Duration::from_secs(60);
/// When Brim posted a deleted button again, per server: one that is deleted again and again (by
/// another bot) is not posted more often than a channel is made.
static REPOSTED: Mutex<BTreeMap<u64, Vec<i64>>> = Mutex::new(BTreeMap::new());

/// The channel or the message was deleted: the next [`look`] reads again.
pub(super) fn unseen(gid: Id<GuildMarker>) {
    if let Some(s) = SEEN.lock().unwrap().get_mut(&gid.get()) {
        s.at = None;
    }
}

/// Brim made the deleted button or its channel again a few minutes ago.
pub(super) fn made_lately(gid: Id<GuildMarker>) -> bool {
    let posted = REPOSTED.lock().unwrap();
    let posted = posted.get(&gid.get()).and_then(|l| l.last().copied());
    let last = posted.max(super::deleted::last_made(gid));
    last.is_some_and(|at| crate::app::now_secs() - at < super::CLOSED_WAIT / 2)
}

/// Whether someone with these roles sees the channel and the button in it, as Discord counts it.
fn sees(
    info: &GuildInfo,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    roles: &[Id<RoleMarker>],
    ows: &[PermissionOverwrite],
) -> bool {
    let p = |r: Id<RoleMarker>| {
        Permissions::from_bits_truncate(info.role_perms.get(&r).copied().unwrap_or(0))
    };
    let mine: Vec<_> = roles.iter().map(|r| (*r, p(*r))).collect();
    PermissionCalculator::new(gid, user, p(gid.cast()), &mine)
        .in_channel(ChannelType::GuildText, ows)
        .contains(Permissions::VIEW_CHANNEL | Permissions::READ_MESSAGE_HISTORY)
}

/// Whether new members see the verification channel and the button in it, and how: @everyone, a role
/// that another bot may give at the join, or an entry of their own that another bot gave them.
/// Members who join into quarantine see it through that role. A role of members who verified, of
/// staff or of a bot is no way in, nor one with dangerous permissions, which nobody gives at a join.
async fn sight(app: &App, gid: Id<GuildMarker>) -> Result<Sight> {
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    let Some(ch) = v.channel.filter(|_| v.enabled) else {
        return Ok(Sight {
            at: Some(Instant::now()),
            channel: v.channel,
            open: true,
            ways: vec![],
            ows: vec![],
        });
    };
    let live = app.http.channel(ch).await?.model().await?;
    sight_of(app, gid, &live).await
}

/// [`sight`] for a channel that was read already, whether verification is on or not.
async fn sight_of(app: &App, gid: Id<GuildMarker>, live: &Channel) -> Result<Sight> {
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    let mut s = Sight {
        at: Some(Instant::now()),
        channel: Some(live.id),
        open: true,
        ways: vec![],
        ows: live.permission_overwrites.clone().unwrap_or_default(),
    };
    let info = app.guild_info(gid).await?;
    let quarantine = cfg.antinuke.quarantine_role;
    let at_join: Vec<_> = quarantine
        .filter(|_| v.verify.quarantine_on_join)
        .into_iter()
        .collect();
    if sees(&info, gid, NOBODY, &at_join, &s.ows) {
        s.ways = vec![gid.cast()];
        return Ok(s);
    }
    let staff = brim_core::permits::all_staff_roles(&app.pool, gid.get() as i64).await?;
    let given = info.role_perms.iter().filter(|(r, perms)| {
        let known = r.get() == gid.get()
            || Some(**r) == quarantine
            || v.roles.contains(r)
            || cfg.lockdown.main_roles.contains(r)
            || info.managed.contains(r)
            || staff.contains(&(r.get() as i64))
            || brim_antinuke::has_dangerous(**perms);
        !known && sees(&info, gid, NOBODY, &[**r], &s.ows)
    });
    s.ways = given.map(|(r, _)| *r).collect();
    s.ways.sort_unstable();
    s.open = !s.ways.is_empty() || entry_of_member(app, gid, &info, &s.ows).await?;
    Ok(s)
}

/// No member has this id.
const NOBODY: Id<UserMarker> = Id::new(1);
/// How many entries of single persons are looked at to find a member among them.
const ENTRIES: usize = 5;

/// The persons whose own entry shows them the channel.
fn entries(info: &GuildInfo, gid: Id<GuildMarker>, ows: &[PermissionOverwrite]) -> Vec<u64> {
    ows.iter()
        .filter(|o| o.kind == PermissionOverwriteType::Member)
        .filter(|o| sees(info, gid, o.id.cast(), &[], ows))
        .map(|o| o.id.get())
        .collect()
}

/// A member who is no bot and no staff sees the channel through an entry of their own: another bot
/// opens it for each new member that way.
async fn entry_of_member(
    app: &App,
    gid: Id<GuildMarker>,
    info: &GuildInfo,
    ows: &[PermissionOverwrite],
) -> Result<bool> {
    let mut all = entries(info, gid, ows);
    all.retain(|u| *u != app.me.get());
    for u in all.into_iter().rev().take(ENTRIES).map(Id::new) {
        let member = crate::http_err::member(&app.http, gid, u).await?;
        let Some(m) = member.filter(|m| !m.user.bot) else {
            continue;
        };
        if app.level_of(gid, info.owner, u, Some(&m)).await? == brim_core::permits::Level::None {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether this member sees the button, with their own roles and their own entry in the channel.
/// Right after a [`look`].
pub(super) async fn seen_by(app: &App, gid: Id<GuildMarker>, m: &Member) -> Result<bool> {
    roles_see(app, gid, m.user.id, &m.roles).await
}

/// [`seen_by`] for a member with these roles.
pub(super) async fn roles_see(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    roles: &[Id<RoleMarker>],
) -> Result<bool> {
    let known = || SEEN.lock().unwrap().get(&gid.get()).cloned();
    let seen = match known() {
        Some(s) => Some(s),
        None => {
            look(app, gid).await?;
            known()
        }
    };
    let Some(s) = seen else {
        return Ok(false);
    };
    let info = app.guild_info(gid).await?;
    Ok(sees(&info, gid, user, roles, &s.ows))
}

/// [`ensure`], and the message is really there and seen: read at most once a minute.
pub(crate) async fn look(app: &App, gid: Id<GuildMarker>) -> Result<Look> {
    let seen = SEEN.lock().unwrap().get(&gid.get()).cloned();
    let channel = app.cfg(gid.get()).await?.verification.channel;
    let found = |open: bool| if open { Look::There } else { Look::Hidden };
    if let Some(s) = &seen {
        if s.channel == channel && s.at.is_some_and(|at| at.elapsed() < SEEN_FOR) {
            return Ok(found(s.open));
        }
    }
    let there = check(app, gid, true).await?;
    if there != Look::There {
        return Ok(there);
    }
    let new = sight(app, gid).await?;
    if let Some(old) = &seen {
        compare(app, gid, old, &new).await?;
    }
    let open = new.open;
    SEEN.lock().unwrap().insert(gid.get(), new);
    Ok(found(open))
}

/// Who sees the channel only now starts their time now.
async fn compare(app: &App, gid: Id<GuildMarker>, old: &Sight, new: &Sight) -> Result<()> {
    let g = gid.get() as i64;
    if old.ways != new.ways {
        limit::sight_changed(&app.pool, g).await?;
    }
    if new.ways.iter().any(|r| !old.ways.contains(r)) {
        limit::again(&app.pool, Who::Server(g), None).await?;
        return Ok(());
    }
    let info = app.guild_info(gid).await?;
    let before = entries(&info, gid, &old.ows);
    for u in entries(&info, gid, &new.ows) {
        if !before.contains(&u) {
            limit::again(&app.pool, Who::Member(g, u), None).await?;
        }
    }
    Ok(())
}

/// Servers where [`changed`] looks now; true: something changed since that look began.
static LOOKING: Mutex<BTreeMap<u64, bool>> = Mutex::new(BTreeMap::new());

/// [`LOOKING`] ends however the look ends.
struct Looking(u64);

impl Drop for Looking {
    fn drop(&mut self) {
        LOOKING.lock().unwrap().remove(&self.0);
    }
}

/// A role, the channel or Brim's own place changed: looks at once if members can still verify, so a
/// short time in which they could not is no part of a time limit. Many changes in a row share looks.
pub(crate) async fn changed(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    let cfg = app.cfg(gid.get()).await?;
    if !cfg.verification.enabled {
        return Ok(());
    }
    super::grant_again(app, gid).await?;
    if cfg.verification.channel.is_none() {
        return Ok(());
    }
    unseen(gid);
    if let Some(more) = LOOKING.lock().unwrap().get_mut(&gid.get()) {
        *more = true;
        return Ok(());
    }
    LOOKING.lock().unwrap().insert(gid.get(), false);
    let _looking = Looking(gid.get());
    loop {
        if let Err(e) = super::no_way_in(app, gid).await {
            tracing::warn!(?e, %gid, "looking if members can verify failed");
            let at = crate::app::now_secs() + 60;
            brim_core::jobs::enqueue_once(&app.pool, gid.get() as i64, super::LOOK, at).await?;
        }
        let more = LOOKING.lock().unwrap().insert(gid.get(), false);
        if more != Some(true) {
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        unseen(gid);
    }
}

/// [`changed`] for a role: a new name or color changes nothing here. `same`: its permissions are
/// as before.
pub(crate) async fn role_changed(
    app: &App,
    gid: Id<GuildMarker>,
    role: Id<RoleMarker>,
    same: bool,
) -> Result<()> {
    // A verification role may have moved above Brim's.
    if same && !app.cfg(gid.get()).await?.verification.roles.contains(&role) {
        return Ok(());
    }
    changed(app, gid).await
}

/// [`changed`] for the verification channel.
pub(crate) async fn channel_changed(app: &App, c: &Channel) -> Result<()> {
    let Some(gid) = c.guild_id else {
        return Ok(());
    };
    match app.cfg(gid.get()).await?.verification.channel == Some(c.id) {
        true => changed(app, gid).await,
        false => Ok(()),
    }
}

/// Messages were deleted: when one of them was the panel, another one that is there is noted, or it
/// is posted again. Reads only memory for every other channel.
pub(crate) async fn on_delete(
    app: &App,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    gone: &[Id<MessageMarker>],
) -> Result<()> {
    let cfg = app.cfg(gid.get()).await?;
    if !cfg.verification.enabled || cfg.verification.channel != Some(ch) {
        return Ok(());
    }
    let (_, message) = noted(app, gid).await?;
    if message.is_some_and(|m| gone.iter().any(|g| g.get() as i64 == m)) {
        unseen(gid);
        super::no_way_in(app, gid).await?;
    }
    Ok(())
}

/// The bot starts: the button or its channel may have been deleted while it was down.
pub(crate) async fn at_start(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    if app.cfg(gid.get()).await?.verification.channel.is_some() {
        unseen(gid);
        super::no_way_in(app, gid).await?;
    }
    Ok(())
}

/// The channel and the message of the panel, as noted.
async fn noted(app: &App, gid: Id<GuildMarker>) -> Result<(Option<i64>, Option<i64>)> {
    let row = sqlx::query_as(
        "SELECT verify_panel, verify_panel_message FROM config_handled WHERE guild_id = $1",
    )
    .bind(gid.get() as i64)
    .fetch_optional(&app.pool)
    .await?;
    Ok(row.unwrap_or_default())
}

async fn check(app: &App, gid: Id<GuildMarker>, look: bool) -> Result<Look> {
    let (found, live) = match posted(app, gid, look).await? {
        Found::Is(found, live) => (found, live),
        // Not under the lock: making it takes the same one.
        Found::NoChannel(ch) => {
            return Ok(match super::ensure_channel(app, gid, ch).await? {
                true => Look::New,
                false => Look::Not("There is no verification channel, and Brim could not make one now. Pick one on the dashboard under Verification."),
            })
        }
    };
    let Some(live) = live else {
        return Ok(found);
    };
    // Setup saves the channel after it is made. Until then it counts as any other new channel, so
    // the full quarantine deny may be on it, and members in quarantine would not see the panel.
    // Not under the lock: the check may need it.
    crate::setup::enforce_quarantine(app, &live, false).await?;
    Ok(found)
}

enum Found {
    /// The panel, and the live channel when it was read.
    Is(Look, Option<Box<Channel>>),
    /// No verification channel: none saved, or this one is gone.
    NoChannel(Option<Id<ChannelMarker>>),
}

/// [`check`] without the quarantine role.
async fn posted(app: &App, gid: Id<GuildMarker>, look: bool) -> Result<Found> {
    // The first join and a remake save and post under this lock: wait, then read what they did.
    let lock = CHANNEL_LOCKS.of(gid.get());
    let _one_at_a_time = lock.lock().await;
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    let (channel, message) = noted(app, gid).await?;
    // A setup, or the Overview's Fix, turns verification on once the button is there and seen.
    let asked = channel == Some(brim_core::setup_run::PANEL_ASKED);
    let channel = channel.filter(|_| !asked);
    let ch = match v.channel {
        Some(ch) if v.enabled || asked => ch,
        // A save makes none: the first join or time limit does.
        None if v.enabled && look => return Ok(Found::NoChannel(None)),
        _ => return Ok(Found::Is(Look::There, None)),
    };
    let mut deleted = false;
    let same = channel == Some(ch.get() as i64);
    if same && !look {
        return Ok(Found::Is(Look::There, None));
    }
    // Setup clears the channel to have it looked at again and leaves the message: it may stand
    // above the last messages, which are all that is read below.
    let message = message.filter(|_| same || channel.is_none());
    let mut there = message.and_then(|m| Id::new_checked(m as u64));
    if let Some(m) = there {
        match app.http.message(ch, m).await {
            Ok(_) if same => return Ok(Found::Is(Look::There, None)),
            Ok(_) => {}
            Err(e) if crate::http_err::gone(&e) => (deleted, there) = (same, None),
            Err(e) => return Err(e.into()),
        }
    }
    let live = match app.http.channel(ch).await {
        Err(e) if crate::http_err::gone(&e) => return Ok(Found::NoChannel(Some(ch))),
        r => r?.model().await?,
    };
    // One of another server has its own Overview row.
    if live.guild_id != Some(gid) {
        return Ok(Found::Is(Look::Not("The saved verification channel is not in this server. Pick one on the dashboard under Verification."), None));
    }
    if asked && !sight_of(app, gid, &live).await?.open {
        return Ok(Found::Is(Look::Hidden, None));
    }
    // Posted by the command, or by a run that a stop cut off before the note.
    if there.is_none() {
        let recent = app.http.channel_messages(ch).limit(100).await?;
        let recent = recent.models().await?;
        let ours = recent.iter().find(|m| {
            m.author.id == app.me
                && m.components.iter().any(|c| {
                    match c {
                Component::ActionRow(r) => r.components.iter().any(
                    |b| matches!(b, Component::Button(b) if b.custom_id.as_deref() == Some(START)),
                ),
                _ => false,
            }
                })
        });
        there = ours.map(|m| m.id);
    }
    if let Some(m) = there {
        note(app, gid, ch, m).await?;
        return Ok(Found::Is(Look::There, Some(Box::new(live))));
    }
    let now = crate::app::now_secs();
    if deleted
        && !super::deleted::remake_allowed(
            REPOSTED.lock().unwrap().entry(gid.get()).or_default(),
            now,
        )
    {
        return Ok(Found::Is(Look::Not("The message with the Verify button was deleted several times in 10 minutes. Look who deletes it, such as another bot."), None));
    }
    post(app, gid, ch).await?;
    Ok(Found::Is(Look::New, Some(Box::new(live))))
}

/// Posts the panel in `ch` and notes that it has one. Nobody could verify before it was there, so
/// the time limits that run begin again.
pub(super) async fn post(app: &App, gid: Id<GuildMarker>, ch: Id<ChannelMarker>) -> Result<()> {
    let stored = crate::reply::stored_msg(app, gid, "verify.panel").await;
    let ((text, embeds), buttons) =
        verify_panel(&super::guild_name(app, gid).await, stored.as_ref());
    let sent = app
        .http
        .create_message(ch)
        .content(&text)
        .embeds(&embeds)
        .components(&[buttons])
        .allowed_mentions(Some(
            &twilight_model::channel::message::AllowedMentions::default(),
        ))
        .await?;
    note(app, gid, ch, sent.model().await?.id).await?;
    // Deleted again and again: the limits begin again when a later look finds it ([`super::no_way_in`]).
    if super::is_closed(app, gid.get() as i64).await? {
        return Ok(());
    }
    let time = app.cfg(gid.get()).await?.verification.verify.time_limit_ms / 1000;
    let who = Who::Server(gid.get() as i64);
    Ok(limit::again(&app.pool, who, Some(time)).await?)
}

/// For tests: as after a new start of the bot.
#[cfg(test)]
pub(super) fn forget(gid: Id<GuildMarker>) {
    SEEN.lock().unwrap().remove(&gid.get());
    REPOSTED.lock().unwrap().remove(&gid.get());
}

/// For tests: ten minutes later.
#[cfg(test)]
pub(super) fn age(gid: Id<GuildMarker>) {
    age_by(gid, 601);
}

#[cfg(test)]
pub(super) fn age_by(gid: Id<GuildMarker>, secs: i64) {
    unseen(gid);
    let mut all = REPOSTED.lock().unwrap();
    let times = all.get_mut(&gid.get()).into_iter().flatten();
    times.for_each(|t| *t -= secs);
}

async fn note(
    app: &App,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    message: Id<MessageMarker>,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO config_handled (guild_id, verify_panel, verify_panel_message)
         VALUES ($1, $2, $3)
         ON CONFLICT (guild_id) DO UPDATE SET verify_panel = $2, verify_panel_message = $3",
    )
    .bind(gid.get() as i64)
    .bind(ch.get() as i64)
    .bind(message.get() as i64)
    .execute(&app.pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::test_support::{Live, T};
    use serde_json::json;

    /// Setup makes #verification and saves it: the panel comes with the save, once, also when the
    /// save comes twice or the bot starts again, and the first join makes no second channel.
    #[tokio::test]
    async fn a_saved_channel_gets_its_panel_once() {
        let Some(t) = T::new(910).await else { return };
        let g = t.g(0).get();
        let cfg = json!({"verification": {"enabled": true, "mode": "Captcha",
            "target": "Everyone", "roles": ["503"], "channel": "700"},
            "antinuke": {"quarantine_role": "600"}});
        t.server_config(0, t.owner(), cfg).await;
        t.exec("DELETE FROM config_handled WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.set(|m| {
            let mut l = Live::new(g, t.owner(), 8);
            l.channel(700, json!({"name": "verification"}));
            m.live.insert(g, l);
            m.members.insert((g, crate::test_support::ME), vec![]);
        });
        t.app.invalidate_guild(t.g(0));
        let posts = || t.calls("POST /channels/700/messages");
        // Two saves at once.
        let (a, b) = tokio::join!(super::ensure(&t.app, t.g(0)), super::ensure(&t.app, t.g(0)));
        a.unwrap();
        b.unwrap();
        assert_eq!(posts(), 1);
        crate::verify::on_join(
            &t.app,
            t.g(0),
            twilight_model::id::Id::new(9_001),
            false,
            false,
            None,
            None,
        )
        .await;
        super::ensure(&t.app, t.g(0)).await.unwrap();
        assert_eq!(posts(), 1);
        assert_eq!(t.calls("POST /guilds/"), 0, "a second channel");
        // The note was lost with the bot: the message in the channel tells.
        t.exec("DELETE FROM config_handled WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        let (_, row) = brim_logging::embed::verify_panel("x", None);
        let mut msg = json!({"id": "5", "channel_id": "700", "content": "", "type": 0,
            "author": {"id": crate::test_support::ME.to_string(), "username": "b",
                "discriminator": "0", "avatar": null},
            "timestamp": "2026-01-01T00:00:00+00:00", "edited_timestamp": null, "tts": false,
            "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [],
            "embeds": [], "pinned": false});
        msg["components"] = json!([row]);
        t.set(|m| m.recent = vec![msg]);
        super::ensure(&t.app, t.g(0)).await.unwrap();
        assert_eq!(posts(), 1, "posted beside the one that is there");
        // Another channel is picked: it gets one of its own. While it was not saved it got the
        // full quarantine deny, as any new channel: now it is one that quarantined members see.
        let full = json!([{"id": "600", "type": 0, "allow": "0",
            "deny": brim_antinuke::QUARANTINE_DENY.to_string()}]);
        t.set(|m| {
            m.recent.clear();
            m.live.get_mut(&g).unwrap().channel(
                701,
                json!({"name": "verify", "permission_overwrites": full}),
            );
        });
        t.exec(
            r#"INSERT INTO guild_config (guild_id, version, config)
               SELECT guild_id, 2, jsonb_set(config, '{verification,channel}', '"701"')
               FROM guild_config WHERE guild_id = $1"#,
        )
        .await;
        t.app.forget_cfg(g);
        super::ensure(&t.app, t.g(0)).await.unwrap();
        let quarantine = || {
            let live = t.mock.lock().unwrap().live[&g].clone();
            let ows = live.named("verify").unwrap()["permission_overwrites"].clone();
            let o = ows.as_array().unwrap()[0].clone();
            let bits = |k: &str| o[k].as_str().unwrap().parse::<u64>().unwrap();
            brim_antinuke::verification_shape(bits("allow"), bits("deny"))
        };
        assert_eq!(t.calls("POST /channels/701/messages"), 1);
        assert!(quarantine(), "hidden from members in quarantine");
        // Setup runs again while more than 100 messages stand under the button: it is still there.
        brim_core::setup_run::check_panel(&t.app.pool, g as i64)
            .await
            .unwrap();
        super::ensure(&t.app, t.g(0)).await.unwrap();
        assert_eq!(t.calls("POST /channels/701/messages"), 1, "a second button");
        t.take(crate::app::FOLLOW_JOB).await;
        // Someone deleted the message. The channel is noted as done, so setup asks for a new look.
        let (_, message) = super::noted(&t.app, t.g(0)).await.unwrap();
        t.set(|m| m.gone_messages.push(message.unwrap() as u64));
        let said = || brim_core::setup_run::panel_in(&t.app.pool, g as i64);
        assert_eq!(said().await.unwrap(), Some(701));
        brim_core::setup_run::check_panel(&t.app.pool, g as i64)
            .await
            .unwrap();
        assert_eq!(said().await.unwrap(), None);
        assert_eq!(t.take(crate::app::FOLLOW_JOB).await.len(), 1);
        super::ensure(&t.app, t.g(0)).await.unwrap();
        assert_eq!(t.calls("POST /channels/701/messages"), 2);
        t.exec("DELETE FROM config_handled WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.cleanup().await;
    }

    /// Verification is on without a channel, a setup run makes one, and a member joins: the bot
    /// makes no second one while the run holds the lock, and then uses the one the run saved, also
    /// before it heard of the save.
    #[tokio::test]
    async fn a_join_during_a_setup_makes_no_second_channel() {
        let Some(t) = T::new(921).await else { return };
        let g = t.g(0).get();
        let cfg = json!({"verification": {"enabled": true, "mode": "Captcha",
            "target": "Everyone", "roles": ["503"]}});
        t.server_config(0, t.owner(), cfg).await;
        t.set(|m| {
            let mut l = Live::new(g, t.owner(), 8);
            l.channel(700, json!({"name": "verification"}));
            m.live.insert(g, l);
        });
        let made = || t.calls(&format!("POST /guilds/{g}/channels"));
        let join = |u| {
            crate::verify::on_join(
                &t.app,
                t.g(0),
                twilight_model::id::Id::new(u),
                false,
                false,
                None,
                None,
            )
        };
        // The bot has read the settings without a channel.
        assert!(t.app.cfg(g).await.unwrap().verification.channel.is_none());
        let mut run = t.app.pool.begin().await.unwrap();
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(brim_core::setup_run::verification_lock(g))
            .execute(&mut *run)
            .await
            .unwrap();
        join(9_001).await;
        assert_eq!(made(), 0, "made beside the one of the run");
        t.exec(
            r#"INSERT INTO guild_config (guild_id, version, config)
               SELECT guild_id, 2, jsonb_set(config, '{verification,channel}', '"700"')
               FROM guild_config WHERE guild_id = $1"#,
        )
        .await;
        run.commit().await.unwrap();
        join(9_002).await;
        assert_eq!(made(), 0, "the saved one was not seen");
        t.exec("DELETE FROM config_handled WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.cleanup().await;
    }

    /// A deleted verification channel is made again with what stood on it, and with Brim's own
    /// entry: @everyone may not write there, so without it Brim could not post the panel.
    #[tokio::test]
    async fn a_remade_channel_lets_brim_post() {
        let Some(t) = T::new(913).await else { return };
        let g = t.g(0).get();
        let cfg = json!({"verification": {"enabled": true, "mode": "Captcha",
            "target": "Everyone", "roles": ["503"], "channel": "700"},
            "antinuke": {"quarantine_role": "600"}});
        t.server_config(0, t.owner(), cfg).await;
        t.set(|m| {
            m.live.insert(g, Live::new(g, t.owner(), 8));
        });
        let old = serde_json::from_value(json!({"id": "700", "type": 0,
            "guild_id": g.to_string(), "name": "verify-here", "position": 3,
            "permission_overwrites": [
                {"id": g.to_string(), "type": 0, "allow": "66560", "deny": "2048"},
                {"id": "600", "type": 0, "allow": "0", "deny": "1024"}]}))
        .unwrap();
        crate::verify::deleted::on_channel_delete(&t.app, &old)
            .await
            .unwrap();
        let live = t.mock.lock().unwrap().live[&g].clone();
        let new = live.named("verify-here").expect("not made again");
        let ows = new["permission_overwrites"].as_array().unwrap().clone();
        let at = |id: u64| {
            let mut all = ows.iter().filter(|o| o["id"] == json!(id.to_string()));
            let o = all.next().unwrap_or_else(|| panic!("no entry for {id}"));
            assert!(all.next().is_none(), "two entries for {id}");
            let bits = |k: &str| o[k].as_str().unwrap().parse::<u64>().unwrap();
            (bits("allow"), bits("deny"))
        };
        let send = 1 << 11;
        assert_eq!(at(crate::test_support::ME).0 & send, send);
        assert_eq!(at(g), (66560, 2048));
        let (allow, deny) = at(600);
        assert!(brim_antinuke::verification_shape(allow, deny));
        t.exec("DELETE FROM config_handled WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.cleanup().await;
    }
}
