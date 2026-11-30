//! The owner's panel of a temporary voice channel (see `temp_voice`): the message in the
//! channel's own chat, its buttons and pop-ups. Brim checks on every press who the member is and
//! does the change itself with its own rights; the owner holds no Discord permission.
use anyhow::Result;
use brim_core::temp_voice::{self as store, Row, MAX_ACCESS};
use brim_logging::embed::{Log, ORANGE};
use serde_json::Value;
use twilight_http::request::AuditLogReason;
use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
};
use twilight_model::{
    application::interaction::{Interaction, InteractionData},
    channel::message::{
        component::{
            ActionRow, Component, Label, SelectMenu, SelectMenuType, TextInput, TextInputStyle,
        },
        AllowedMentions, Embed, MessageFlags,
    },
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
    id::{
        marker::{ChannelMarker, GuildMarker, UserMarker},
        Id,
    },
};

use crate::{
    app::{App, GuildCfg},
    automod::now_ms,
    giveaways::rendered,
    http_err,
    temp_voice::{self as engine, is_own},
};

/// Discord lets a channel's name change twice in ten minutes.
const RENAMES: usize = 2;
const RENAME_WINDOW_MS: i64 = 10 * 60_000;
static RENAMED: LazyLock<Mutex<HashMap<u64, Vec<i64>>>> = LazyLock::new(Default::default);

// ---------------------------------------------------------------------------------------------
// Logs

pub(crate) fn made_log(owner: u64, channel: u64, name: &str) -> Log {
    Log::new("Temporary Channel Made", ORANGE)
        .entry("log.voice.temporary_channel_made")
        .user_fact("Owner", "owner", owner)
        .fact("Channel", "channel", &brim_logging::embed::channel(channel))
        .fact("Name", "name", name)
}

pub(crate) fn removed_log(owner: u64) -> Log {
    Log::new("Temporary Channel Removed", ORANGE)
        .entry("log.voice.temporary_channel_removed")
        .user_fact("Owner", "owner", owner)
}

pub(crate) fn stopped_log(why: &str) -> Log {
    Log::new("Temporary Channel Not Made", ORANGE)
        .entry("log.voice.temporary_channel_not_made")
        .fact("Why", "why", why)
}

fn action_log(title: &str, key: &str, who: u64, channel: u64, what: &str) -> Log {
    Log::new(title, ORANGE)
        .entry(key)
        .user_fact("Member", "member", who)
        .fact("Channel", "channel", &brim_logging::embed::channel(channel))
        .fact("What", "what", what)
}

// ---------------------------------------------------------------------------------------------
// Names

/// The name `text` of a channel as Auto Mod's word and link filters allow it; the fallback name
/// when they refuse it. For the first name of a channel, from the member's own names: nobody is
/// punished for it.
pub(crate) async fn fit_name(_app: &App, cfg: &GuildCfg, _gid: Id<GuildMarker>, text: &str) -> String {
    if cfg.automod.enabled && crate::automod::name_refused(&cfg.automod, text).is_some() {
        return store::FALLBACK_NAME.into();
    }
    text.to_string()
}

// ---------------------------------------------------------------------------------------------
// The panel post

async fn post(
    app: &App,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    key: &str,
    owner: Id<UserMarker>,
    buttons: bool,
) -> Result<()> {
    let (text, embeds) = rendered(app, gid, key, &[("owner", &format!("<@{owner}>"))]).await;
    let rows: Vec<Component> = if buttons {
        serde_json::from_value(Value::Array(store::panel_rows()))?
    } else {
        vec![]
    };
    let mentions = AllowedMentions {
        users: vec![owner],
        ..Default::default()
    };
    app.http
        .create_message(ch)
        .content(&text)
        .embeds(&embeds)
        .components(&rows)
        .allowed_mentions(Some(&mentions))
        .await?;
    Ok(())
}

/// A new channel: the Voice log line and the panel, tagging the owner.
pub(crate) async fn made(
    app: &App,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    owner: Id<UserMarker>,
    _cfg: &GuildCfg,
    name: &str,
) {
    engine::log(app, gid, made_log(owner.get(), ch.get(), name)).await;
    if let Err(e) = post(app, gid, ch, "voice.panel", owner, true).await {
        tracing::warn!(?e, %gid, "posting the panel of a temporary channel failed");
    }
}

/// Gives the channel to `to` (Transfer, Claim, or the one minute pass). False when `from` is not
/// the owner any more or `to` owns a channel already.
pub(crate) async fn give(
    app: &App,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    from: i64,
    to: Id<UserMarker>,
) -> Result<()> {
    if !store::set_owner(&app.pool, ch.get() as i64, from, to.get() as i64).await? {
        return Ok(());
    }
    if let Some(row) = store::get(&app.pool, ch.get() as i64).await? {
        apply(app, gid, &row).await?;
    }
    if let Err(e) = post(app, gid, ch, "voice.owner_changed", to, false).await {
        tracing::warn!(?e, %gid, "telling the new owner of a temporary channel failed");
    }
    Ok(())
}

/// Brings the channel's rights in line with its record: one list, so any retry ends the same.
pub(crate) async fn apply(app: &App, gid: Id<GuildMarker>, row: &Row) -> Result<()> {
    let g = gid.get() as i64;
    let access: Vec<(u64, bool)> = store::access(&app.pool, row.channel_id)
        .await?
        .into_iter()
        .map(|(u, k)| (u as u64, k == "invited"))
        .collect();
    let source = match app.http.channel(Id::new(row.creator_id as u64)).await {
        Ok(r) => r.model().await?.permission_overwrites.unwrap_or_default(),
        // The create channel is gone: the channel starts from nothing.
        Err(e) if http_err::gone(&e) => vec![],
        Err(e) => return Err(e.into()),
    };
    let staff = brim_core::permits::staff_role(&app.pool, g)
        .await?
        .map(|s| s.0 as u64);
    let ows = engine::overwrites(
        gid.get(),
        &source,
        (row.locked, row.hidden),
        (app.me.get(), row.owner_id as u64, &access),
        staff,
    );
    app.http
        .update_channel(Id::new(row.channel_id as u64))
        .permission_overwrites(&ows)
        .await?;
    Ok(())
}

// ---------------------------------------------------------------------------------------------
// Presses

fn answer(text: &str, embeds: Vec<Embed>, components: Vec<Component>) -> InteractionResponse {
    InteractionResponse {
        kind: InteractionResponseType::ChannelMessageWithSource,
        data: Some(InteractionResponseData {
            content: Some(text.to_string()).filter(|t| !t.is_empty()),
            embeds: Some(embeds),
            components: Some(components),
            flags: Some(MessageFlags::EPHEMERAL),
            ..Default::default()
        }),
    }
}

async fn tell(app: &App, gid: Id<GuildMarker>, text: &str) -> InteractionResponse {
    let (t, e) = rendered(app, gid, "voice.reply", &[("text", text)]).await;
    answer(&t, e, vec![])
}

fn input(id: &str, label: &str, max: u16, current: &str) -> Component {
    #[allow(deprecated)]
    let input = Component::TextInput(TextInput {
        id: None,
        custom_id: id.into(),
        label: None,
        max_length: Some(max),
        min_length: Some(1),
        placeholder: None,
        required: Some(true),
        style: TextInputStyle::Short,
        value: Some(current.to_string()).filter(|v| !v.is_empty()),
    });
    Component::Label(Label {
        id: None,
        description: None,
        label: label.into(),
        component: Box::new(input),
    })
}

fn modal(id: &str, title: &str, field: Component) -> InteractionResponse {
    InteractionResponse {
        kind: InteractionResponseType::Modal,
        data: Some(InteractionResponseData {
            custom_id: Some(id.into()),
            title: Some(title.into()),
            components: Some(vec![field]),
            ..Default::default()
        }),
    }
}

/// A member picker as a private message: `what` is `invite`, `remove` or `transfer`.
fn picker(what: &str, text: &str, many: bool) -> InteractionResponse {
    let menu = Component::SelectMenu(SelectMenu {
        channel_types: None,
        custom_id: format!("{}pick:{what}", store::PANEL_ID),
        default_values: None,
        disabled: false,
        id: None,
        kind: SelectMenuType::User,
        max_values: Some(if many { 5 } else { 1 }),
        min_values: Some(1),
        options: None,
        placeholder: Some("Pick a member".into()),
        required: None,
    });
    answer(
        text,
        vec![],
        vec![Component::ActionRow(ActionRow {
            id: None,
            components: vec![menu],
        })],
    )
}

fn typed(i: &Interaction) -> Option<String> {
    match &i.data {
        Some(InteractionData::ModalSubmit(m)) => {
            m.components.iter().find_map(crate::verify::typed_text)
        }
        _ => None,
    }
}

/// Handles the panel's buttons, pop-ups and member pickers. False for other interactions.
pub async fn handle(app: &App, i: &Interaction) -> Result<bool> {
    let id = match &i.data {
        Some(InteractionData::MessageComponent(c)) => c.custom_id.as_str(),
        Some(InteractionData::ModalSubmit(m)) => m.custom_id.as_str(),
        _ => return Ok(false),
    };
    let Some(rest) = id.strip_prefix(store::PANEL_ID) else {
        return Ok(false);
    };
    let (Some(gid), Some(ch), Some(user)) = (i.guild_id, i.channel.as_ref().map(|c| c.id), i.author())
    else {
        return Ok(true);
    };
    let out = match route(app, i, gid, ch, user.id, rest).await {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(?e, %gid, "a temporary channel button failed");
            let busy = e.chain().any(|c| {
                c.downcast_ref::<sqlx::Error>()
                    .is_some_and(|s| matches!(s, sqlx::Error::PoolTimedOut))
            });
            let text = if busy {
                "Brim is busy right now. Try again in a moment."
            } else {
                "That did not work. Try again in a moment."
            };
            tell(app, gid, text).await
        }
    };
    app.http
        .interaction(app.me.cast())
        .create_response(i.id, &i.token, &out)
        .await?;
    Ok(true)
}

/// Who presses: the owner, or Owner, Extra Owner and Trusted Admin on any channel.
async fn may(app: &App, gid: Id<GuildMarker>, row: &Row, user: Id<UserMarker>) -> Result<bool> {
    Ok(row.owner_id == user.get() as i64 || app.is_immune(gid, user).await?)
}

/// A temporary channel that is still open and not under a lockdown (for the buttons that let
/// people in).
async fn lockdown_on(app: &App, gid: Id<GuildMarker>) -> bool {
    crate::lockdown::active(app, gid)
        .await
        .map(|l| !l.is_empty())
        .unwrap_or(true)
}

async fn route(
    app: &App,
    i: &Interaction,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    user: Id<UserMarker>,
    rest: &str,
) -> Result<InteractionResponse> {
    let Some(row) = store::get(&app.pool, ch.get() as i64).await? else {
        return Ok(tell(app, gid, "This is not an open temporary channel.").await);
    };
    let cfg = app.cfg(gid.get()).await?;
    let mut parts = rest.split(':');
    let action = parts.next().unwrap_or_default();
    if action == "claim" {
        return claim(app, gid, ch, user, &row).await;
    }
    if !may(app, gid, &row, user).await? {
        return Ok(tell(app, gid, "Only the owner of this channel can do that.").await);
    }
    let c = ch.get() as i64;
    Ok(match (action, &i.data) {
        ("lock" | "hide", _) => {
            let (l, h) = if action == "lock" {
                (Some(true), None)
            } else {
                (None, Some(true))
            };
            store::set_flags(&app.pool, c, l, h).await?;
            apply(app, gid, &store::get(&app.pool, c).await?.unwrap_or(row)).await?;
            let what = if action == "lock" {
                "The channel is locked: only invited members come in."
            } else {
                "The channel is hidden: only members inside and invited members see it."
            };
            tell(app, gid, what).await
        }
        ("unlock" | "show", _) => {
            if lockdown_on(app, gid).await {
                return Ok(tell(app, gid, "The server is in lockdown. This works again when it ends.").await);
            }
            let (l, h) = if action == "unlock" {
                (Some(false), None)
            } else {
                (None, Some(false))
            };
            store::set_flags(&app.pool, c, l, h).await?;
            apply(app, gid, &store::get(&app.pool, c).await?.unwrap_or(row)).await?;
            let what = if action == "unlock" {
                "The channel is unlocked."
            } else {
                "The channel is shown."
            };
            tell(app, gid, what).await
        }
        ("limit", Some(InteractionData::MessageComponent(_))) => modal(
            &format!("{}limit", store::PANEL_ID),
            "User limit",
            input("v", "How many members (0 to 99, 0 is no limit)", 2, ""),
        ),
        ("limit", _) => {
            let n: Option<u16> = typed(i).and_then(|t| t.trim().parse().ok()).filter(|n| *n <= 99);
            let Some(n) = n else {
                return Ok(tell(app, gid, "Type a number from 0 to 99.").await);
            };
            app.http.update_channel(ch).user_limit(n).await?;
            let text = if n == 0 {
                "No limit.".to_string()
            } else {
                format!("The limit is {n}.")
            };
            tell(app, gid, &text).await
        }
        ("name", Some(InteractionData::MessageComponent(_))) => modal(
            &format!("{}name", store::PANEL_ID),
            "Rename the channel",
            input("v", "New name", 100, ""),
        ),
        ("name", _) => rename(app, &cfg, gid, ch, user, typed(i).unwrap_or_default().as_str()).await?,
        ("invite", Some(InteractionData::MessageComponent(_))) => {
            if lockdown_on(app, gid).await {
                return Ok(tell(app, gid, "The server is in lockdown. This works again when it ends.").await);
            }
            picker("invite", "Who do you want to invite?", true)
        }
        ("remove", Some(InteractionData::MessageComponent(_))) => {
            picker("remove", "Who do you want to remove?", true)
        }
        ("transfer", Some(InteractionData::MessageComponent(_))) => {
            picker("transfer", "Who gets the channel? They must be inside it.", false)
        }
        ("pick", Some(InteractionData::MessageComponent(m))) => {
            let what = parts.next().unwrap_or_default();
            let picked: Vec<Id<UserMarker>> = m
                .values
                .iter()
                .filter_map(|v| v.parse::<u64>().ok().and_then(Id::new_checked))
                .collect();
            picked_members(app, gid, &row, user, what, &picked).await?
        }
        _ => tell(app, gid, "That button does nothing here.").await,
    })
}

/// A press on Claim: the first member inside takes a channel whose owner is away.
async fn claim(
    app: &App,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    user: Id<UserMarker>,
    row: &Row,
) -> Result<InteractionResponse> {
    let here = app
        .logger
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .voice_members(gid, ch);
    if !here.contains(&user) {
        return Ok(tell(app, gid, "Join the channel to claim it.").await);
    }
    if row.owner_id == user.get() as i64 {
        return Ok(tell(app, gid, "You own this channel.").await);
    }
    if here.iter().any(|u| u.get() as i64 == row.owner_id) {
        return Ok(tell(app, gid, "The owner is inside, so it cannot be claimed.").await);
    }
    if store::owned(&app.pool, gid.get() as i64, user.get() as i64)
        .await?
        .is_some()
    {
        return Ok(tell(app, gid, "You own another channel already.").await);
    }
    give(app, gid, ch, row.owner_id, user).await?;
    Ok(tell(app, gid, "You own the channel now.").await)
}

async fn rename(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    user: Id<UserMarker>,
    text: &str,
) -> Result<InteractionResponse> {
    let name = store::clean_name(text);
    if name == store::FALLBACK_NAME && text.trim().is_empty() {
        return Ok(tell(app, gid, "Type a name.").await);
    }
    // Auto Mod's word and link filters. A refused name is not used; the member is punished as
    // for a message, unless they are Owner, Extra Owner or Trusted Admin.
    if cfg.automod.enabled && !app.is_immune(gid, user).await? {
        if let Some((filter, reason)) = crate::automod::name_refused(&cfg.automod, &name) {
            if let Err(e) =
                crate::automod::punish_name(app, cfg, gid, user, ch, &name, (filter, reason)).await
            {
                tracing::warn!(?e, %gid, "punishing a refused channel name failed");
            }
            return Ok(tell(app, gid, "That name is not allowed in this server.").await);
        }
    }
    let now = now_ms();
    let wait = {
        let mut r = RENAMED.lock().unwrap_or_else(|e| e.into_inner());
        if r.len() > 10_000 {
            r.retain(|_, v| v.iter().any(|t| now - t < RENAME_WINDOW_MS));
        }
        let v = r.entry(ch.get()).or_default();
        v.retain(|t| now - t < RENAME_WINDOW_MS);
        if v.len() >= RENAMES {
            Some((v[0] + RENAME_WINDOW_MS - now).max(0) / 60_000 + 1)
        } else {
            v.push(now);
            None
        }
    };
    if let Some(min) = wait {
        return Ok(tell(
            app,
            gid,
            &format!("Discord allows two name changes in ten minutes. Try again in {min} min."),
        )
        .await);
    }
    app.http.update_channel(ch).name(&name).await?;
    engine::log(
        app,
        gid,
        action_log(
            "Temporary Channel Renamed",
            "log.voice.temporary_channel_renamed",
            user.get(),
            ch.get(),
            &name,
        ),
    )
    .await;
    Ok(tell(app, gid, &format!("The name is now **{}**.", brim_logging::embed::clip(&name, 100))).await)
}

async fn picked_members(
    app: &App,
    gid: Id<GuildMarker>,
    row: &Row,
    by: Id<UserMarker>,
    what: &str,
    picked: &[Id<UserMarker>],
) -> Result<InteractionResponse> {
    let ch = Id::new(row.channel_id as u64);
    let c = row.channel_id;
    let mut done = 0;
    let mut skipped = vec![];
    match what {
        "transfer" => {
            let Some(to) = picked.first().copied() else {
                return Ok(tell(app, gid, "Pick a member.").await);
            };
            let inside = app
                .logger
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .voice_members(gid, ch);
            if to == by || !inside.contains(&to) {
                return Ok(tell(app, gid, "The new owner must be another member inside the channel.").await);
            }
            if !http_err::member(&app.http, gid, to).await?.is_some_and(|m| !m.user.bot) {
                return Ok(tell(app, gid, "Bots cannot own a channel.").await);
            }
            if store::owned(&app.pool, gid.get() as i64, to.get() as i64).await?.is_some() {
                return Ok(tell(app, gid, "That member owns a channel already.").await);
            }
            give(app, gid, ch, row.owner_id, to).await?;
            return Ok(tell(app, gid, "The channel has a new owner.").await);
        }
        "invite" | "remove" => {
            let owner = Id::new(row.owner_id as u64);
            for u in picked {
                let member = http_err::member(&app.http, gid, *u).await?;
                if member.as_ref().is_none_or(|m| m.user.bot) || *u == owner || *u == app.me {
                    skipped.push(*u);
                    continue;
                }
                if what == "remove" && app.level(gid, app.guild_info(gid).await?.owner, *u).await? != brim_core::permits::Level::None {
                    // A permit holder, Owner, Extra Owner or Trusted Admin is never removed.
                    skipped.push(*u);
                    continue;
                }
                let kind = if what == "invite" { "invited" } else { "blocked" };
                if !store::set_access(&app.pool, c, u.get() as i64, kind).await? {
                    return Ok(tell(
                        app,
                        gid,
                        &format!("A channel holds at most {MAX_ACCESS} invited and removed members."),
                    )
                    .await);
                }
                done += 1;
            }
            if done > 0 {
                if let Some(r) = store::get(&app.pool, c).await? {
                    apply(app, gid, &r).await?;
                }
            }
            if what == "remove" {
                let inside = app
                    .logger
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .voice_members(gid, ch);
                for u in picked.iter().filter(|u| inside.contains(u) && !skipped.contains(u)) {
                    let r = app
                        .http
                        .update_guild_member(gid, *u)
                        .channel_id(None)
                        .reason("Removed from a temporary channel")
                        .await;
                    if let Err(e) = r {
                        tracing::warn!(?e, "disconnecting a removed member failed");
                    }
                }
                engine::log(
                    app,
                    gid,
                    action_log(
                        "Temporary Channel Member Removed",
                        "log.voice.temporary_channel_member_removed",
                        by.get(),
                        ch.get(),
                        &picked.iter().map(|u| format!("<@{u}>")).collect::<Vec<_>>().join(" "),
                    ),
                )
                .await;
            }
        }
        _ => return Ok(tell(app, gid, "That did nothing.").await),
    }
    let verb = if what == "invite" { "Invited" } else { "Removed" };
    let mut text = format!("{verb} {done} member{}.", if done == 1 { "" } else { "s" });
    if !skipped.is_empty() {
        text.push_str(" Brim did not use bots, the owner, or members with a permit.");
    }
    Ok(tell(app, gid, &text).await)
}

/// A channel Brim made was changed by someone else: an invited or removed member whose own
/// overwrite is gone loses the row too.
pub(crate) async fn on_channel_update(
    app: &App,
    channel: &twilight_model::channel::Channel,
) -> Result<()> {
    if !is_own(channel.id.get()) {
        return Ok(());
    }
    let have: Vec<i64> = channel
        .permission_overwrites
        .iter()
        .flatten()
        .filter(|o| o.kind == twilight_model::channel::permission_overwrite::PermissionOverwriteType::Member)
        .map(|o| o.id.get() as i64)
        .collect();
    sqlx::query(
        "DELETE FROM temp_voice_access WHERE channel_id = $1 AND NOT (user_id = ANY($2))
         AND added_at < now() - interval '30 seconds'",
    )
    .bind(channel.id.get() as i64)
    .bind(&have)
    .execute(&app.pool)
    .await?;
    Ok(())
}
