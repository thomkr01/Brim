//! The panel (the Verify button) in the verification channel: posted once for each channel,
//! whoever made the channel and however often the settings are saved.

use super::{verify_panel, CHANNEL_LOCK, START};
use crate::{app::App, hierarchy::GuildInfo};
use anyhow::Result;
use std::{collections::BTreeMap, sync::Mutex, time::Instant};
use twilight_model::{
    channel::{
        message::component::Component, permission_overwrite::PermissionOverwrite, Channel,
        ChannelType,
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
    check(app, gid, false).await?;
    // The save may be the fix.
    sqlx::query("UPDATE scheduled_jobs SET run_at = now() WHERE guild_id = $1 AND kind = $2")
        .bind(gid.get() as i64)
        .bind(super::LOOK)
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// What [`look`] found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    There,
    /// It was gone: posted now, in a new channel when the channel was gone too.
    New,
    /// There is none now, and why, for staff.
    Not(&'static str),
}

/// Servers whose button was seen there a moment ago, with what the channel says of who sees it.
static SEEN: Mutex<BTreeMap<u64, (Instant, Vec<PermissionOverwrite>)>> =
    Mutex::new(BTreeMap::new());
const SEEN_FOR: std::time::Duration = std::time::Duration::from_secs(60);
/// When Brim posted a deleted button again, per server: one that is deleted again and again (by
/// another bot) is not posted more often than a channel is made.
static REPOSTED: Mutex<BTreeMap<u64, Vec<i64>>> = Mutex::new(BTreeMap::new());

/// The channel or the message was deleted: the next [`look`] reads again.
pub(super) fn unseen(gid: Id<GuildMarker>) {
    SEEN.lock().unwrap().remove(&gid.get());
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

/// Whether new members see the verification channel and the button in it (then with the channel's
/// entries): @everyone, or a role that another bot may give at the join. Members who join into
/// quarantine see it through that role. A role of members who verified, of staff or of a bot is no
/// way in, nor one with dangerous permissions, which nobody gives at a join.
async fn in_sight(app: &App, gid: Id<GuildMarker>) -> Result<Option<Vec<PermissionOverwrite>>> {
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    let Some(ch) = v.channel.filter(|_| v.enabled) else {
        return Ok(Some(vec![]));
    };
    let live = app.http.channel(ch).await?.model().await?;
    let ows = live.permission_overwrites.unwrap_or_default();
    let info = app.guild_info(gid).await?;
    let quarantine = cfg.antinuke.quarantine_role;
    let at_join: Vec<_> = quarantine
        .filter(|_| v.verify.quarantine_on_join)
        .into_iter()
        .collect();
    // No member has this id.
    let nobody = Id::new(1);
    if sees(&info, gid, nobody, &at_join, &ows) {
        return Ok(Some(ows));
    }
    let staff = brim_core::permits::all_staff_roles(&app.pool, gid.get() as i64).await?;
    let given = info.role_perms.iter().any(|(r, perms)| {
        let known = r.get() == gid.get()
            || Some(*r) == quarantine
            || v.roles.contains(r)
            || cfg.lockdown.main_roles.contains(r)
            || info.managed.contains(r)
            || staff.contains(&(r.get() as i64))
            || brim_antinuke::has_dangerous(*perms);
        !known && sees(&info, gid, nobody, &[*r], &ows)
    });
    Ok(given.then_some(ows))
}

/// Whether this member sees the button, with their own roles and their own entry in the channel.
/// Right after a [`look`] that found it.
pub(super) async fn seen_by(app: &App, gid: Id<GuildMarker>, m: &Member) -> Result<bool> {
    let seen = SEEN.lock().unwrap().get(&gid.get()).cloned();
    let Some((_, ows)) = seen else {
        return Ok(true);
    };
    let info = app.guild_info(gid).await?;
    Ok(sees(&info, gid, m.user.id, &m.roles, &ows))
}

/// [`ensure`], and the message is really there and seen: read at most once a minute.
pub(crate) async fn look(app: &App, gid: Id<GuildMarker>) -> Result<Look> {
    let seen = SEEN.lock().unwrap().get(&gid.get()).map(|s| s.0);
    if seen.is_some_and(|at| at.elapsed() < SEEN_FOR) {
        return Ok(Look::There);
    }
    let found = check(app, gid, true).await?;
    if found == Look::There {
        let Some(ows) = in_sight(app, gid).await? else {
            return Ok(Look::Not("New members do not see the verification channel. Give @everyone View Channel and Read Message History there."));
        };
        let seen = (Instant::now(), ows);
        SEEN.lock().unwrap().insert(gid.get(), seen);
    }
    Ok(found)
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
    let _one_at_a_time = CHANNEL_LOCK.lock().await;
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    let ch = match v.channel {
        Some(ch) if v.enabled => ch,
        // A save makes none: the first join or time limit does.
        None if v.enabled && look => return Ok(Found::NoChannel(None)),
        _ => return Ok(Found::Is(Look::There, None)),
    };
    let (channel, message) = noted(app, gid).await?;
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
    let (embed, buttons) = verify_panel(&super::guild_name(app, gid).await, stored.as_ref());
    let sent = app
        .http
        .create_message(ch)
        .embeds(&[embed])
        .components(&[buttons])
        .await?;
    note(app, gid, ch, sent.model().await?.id).await?;
    // Deleted again and again: the limits begin again when a later look finds it ([`super::no_way_in`]).
    if super::is_closed(app, gid.get() as i64).await? {
        return Ok(());
    }
    super::more_time(app, gid, &app.cfg(gid.get()).await?.verification).await;
    Ok(())
}

/// For tests: ten minutes later.
#[cfg(test)]
pub(super) fn age(gid: Id<GuildMarker>) {
    unseen(gid);
    let mut all = REPOSTED.lock().unwrap();
    let times = all.get_mut(&gid.get()).into_iter().flatten();
    times.for_each(|t| *t -= 601);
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
        });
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
