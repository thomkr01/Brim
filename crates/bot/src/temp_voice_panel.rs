//! The owner's panel of a temporary voice channel (see `temp_voice`): the message in the
//! channel's own chat, its buttons and pop-ups. Brim checks on every press who the member is and
//! does the change itself with its own rights; the owner holds no Discord permission.
use anyhow::Result;
use brim_core::temp_voice::{self as store, Row, MAX_ACCESS};
use brim_logging::embed::{Log, ORANGE};
use serde_json::Value;
use twilight_http::request::AuditLogReason;
use twilight_model::{
    application::interaction::{Interaction, InteractionData},
    channel::message::{
        component::{
            ActionRow, Component, Label, SelectMenu, SelectMenuType, TextInput, TextInputStyle,
        },
        AllowedMentions, Embed, MessageFlags,
    },
    channel::permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
    guild::Permissions,
    http::interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
    id::{
        marker::{ChannelMarker, GuildMarker, MessageMarker, UserMarker},
        Id,
    },
};

use crate::{
    app::{App, GuildCfg},
    giveaways::rendered,
    http_err,
    temp_voice::{self as engine, is_own},
};

// ---------------------------------------------------------------------------------------------
// Logs

pub(crate) fn made_log(owner: u64, channel: u64, name: &str) -> Log {
    Log::new("Temporary Channel Made", ORANGE)
        .entry("log.temp_voice.temporary_channel_made")
        .user_fact("Owner", "channel_owner", owner)
        .fact("Channel", "channel", &brim_logging::embed::channel(channel))
        .fact("Name", "new_name", &brim_core::msgvars::escape(name))
}

pub(crate) fn removed_log(owner: u64) -> Log {
    Log::new("Temporary Channel Removed", ORANGE)
        .entry("log.temp_voice.temporary_channel_removed")
        .user_fact("Owner", "channel_owner", owner)
}

pub(crate) fn stopped_log(why: &str) -> Log {
    Log::new("Temporary Channel Not Made", ORANGE)
        .entry("log.temp_voice.temporary_channel_not_made")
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
pub(crate) fn fit_name(cfg: &GuildCfg, text: &str) -> String {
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
) -> Result<Id<MessageMarker>> {
    let (text, embeds) =
        rendered(app, gid, key, &[("channel_owner", &format!("<@{owner}>"))]).await;
    let row = store::get(&app.pool, ch.get() as i64).await?;
    let rows: Vec<Component> = match (&row, buttons) {
        (Some(r), true) => buttons_of(r)?,
        _ => vec![],
    };
    // `@here` pings only while the channel is hidden, so it reaches only those who may see it.
    let private = row.is_some_and(|r| r.hidden);
    let mentions = AllowedMentions {
        users: vec![owner],
        parse: if key == "voice.claim_open" && private {
            vec![twilight_model::channel::message::MentionType::Everyone]
        } else {
            vec![]
        },
        ..Default::default()
    };
    let sent = app
        .http
        .create_message(ch)
        .content(&text)
        .embeds(&embeds)
        .components(&rows)
        .allowed_mentions(Some(&mentions))
        .await?
        .model()
        .await?;
    Ok(sent.id)
}

/// The panel's buttons for the channel's state now (`store::panel_rows`).
fn buttons_of(row: &Row) -> Result<Vec<Component>> {
    Ok(serde_json::from_value(Value::Array(store::panel_rows(
        row.locked,
        row.hidden,
        row.claimable_since.is_some(),
    )))?)
}

/// Puts the panel's buttons in line with the channel's record: the one place that edits them, so
/// a press, the owner leaving or coming back, and a claim all end the same. A deleted panel is
/// left alone.
pub(crate) async fn refresh(app: &App, ch: Id<ChannelMarker>) {
    let go = async || -> Result<()> {
        let Some(row) = store::get(&app.pool, ch.get() as i64).await? else {
            return Ok(());
        };
        let Some(msg) = row.panel_msg.and_then(|m| Id::new_checked(m as u64)) else {
            return Ok(());
        };
        let rows = buttons_of(&row)?;
        match app
            .http
            .update_message(ch, msg)
            .components(Some(&rows))
            .await
        {
            Err(e) if http_err::gone(&e) => Ok(()),
            r => r.map(drop).map_err(Into::into),
        }
    };
    if let Err(e) = go().await {
        tracing::warn!(
            ?e,
            "updating the buttons of a temporary channel panel failed"
        );
    }
}

/// The owner left and others are inside: tells them in the channel's chat that Claim is open.
pub(crate) async fn claim_open(
    app: &App,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    owner: Id<UserMarker>,
) {
    // An owner who leaves and returns again and again pings once a minute at most.
    {
        static LAST: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, i64>>> =
            std::sync::LazyLock::new(Default::default);
        let mut m = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let now = crate::automod::now_ms();
        if m.len() > 10_000 {
            m.retain(|_, t| now - *t < 60_000);
        }
        if m.get(&ch.get()).is_some_and(|t| now - *t < 60_000) {
            return;
        }
        m.insert(ch.get(), now);
    }
    if let Err(e) = post(app, gid, ch, "voice.claim_open", owner, false).await {
        tracing::warn!(?e, %gid, "telling that a temporary channel can be claimed failed");
    }
}

/// A new channel: the Voice log line and the panel, tagging the owner.
pub(crate) async fn made(
    app: &App,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    owner: Id<UserMarker>,
    name: &str,
) {
    engine::log(app, gid, made_log(owner.get(), ch.get(), name)).await;
    match post(app, gid, ch, "voice.panel", owner, true).await {
        Ok(msg) => {
            if let Err(e) = store::set_panel(&app.pool, ch.get() as i64, msg.get() as i64).await {
                tracing::warn!(?e, %gid, "saving the panel of a temporary channel failed");
            }
        }
        Err(e) => tracing::warn!(?e, %gid, "posting the panel of a temporary channel failed"),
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
) -> Result<bool> {
    if !store::set_owner(&app.pool, ch.get() as i64, from, to.get() as i64).await? {
        return Ok(false);
    }
    if let Some(row) = store::get(&app.pool, ch.get() as i64).await? {
        apply(app, gid, &row).await?;
    }
    refresh(app, ch).await;
    if let Err(e) = post(app, gid, ch, "voice.owner_changed", to, false).await {
        tracing::warn!(?e, %gid, "telling the new owner of a temporary channel failed");
    }
    Ok(true)
}

/// Brings the channel's rights in line with its record: one list, so any retry ends the same.
/// Nothing while staff locked this channel: the unlock runs it ([`unlocked`]).
///
/// An access row with `added_at` = `infinity` is not on the channel yet, so a channel update
/// does not take its missing overwrite for a removal ([`on_channel_update`]).
pub(crate) async fn apply(app: &App, gid: Id<GuildMarker>, row: &Row) -> Result<()> {
    if brim_core::protect::channel_locked(&app.pool, row.channel_id as u64).await? {
        sqlx::query("UPDATE temp_voice_access SET added_at = 'infinity' WHERE channel_id = $1")
            .bind(row.channel_id)
            .execute(&app.pool)
            .await?;
        return Ok(());
    }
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
    let mut ows = engine::overwrites(
        gid.get(),
        &source,
        (row.locked, row.hidden),
        (app.me.get(), row.owner_id as u64, &access),
        staff,
    );
    keep_quarantined_out(app, g, row.channel_id, &mut ows).await?;
    app.http
        .update_channel(Id::new(row.channel_id as u64))
        .permission_overwrites(&ows)
        .await?;
    sqlx::query(
        "UPDATE temp_voice_access SET added_at = now()
         WHERE channel_id = $1 AND added_at = 'infinity'",
    )
    .bind(row.channel_id)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// A quarantined member gets no access of their own here (an allow for one member beats the
/// quarantine role's deny), and the deny that the quarantine put on this channel stays. The
/// release gives back what was there before.
async fn keep_quarantined_out(
    app: &App,
    guild: i64,
    channel: i64,
    ows: &mut Vec<PermissionOverwrite>,
) -> Result<()> {
    let held: Vec<(i64, bool)> = sqlx::query_as(
        "SELECT q.user_id, o.user_id IS NOT NULL FROM quarantines q
         LEFT JOIN quarantine_overwrites o
           ON o.guild_id = $1 AND o.user_id = q.user_id AND o.channel_id = $2
         WHERE q.guild_id = $1 AND (o.user_id IS NOT NULL OR q.user_id = ANY($3))",
    )
    .bind(guild)
    .bind(channel)
    .bind(ows.iter().map(|o| o.id.get() as i64).collect::<Vec<_>>())
    .fetch_all(&app.pool)
    .await?;
    for (user, denied) in held {
        let id = Id::new(user as u64);
        ows.retain(|o| o.id != id || (!denied && o.allow.is_empty()));
        if denied {
            ows.push(PermissionOverwrite {
                allow: Permissions::empty(),
                deny: Permissions::VIEW_CHANNEL | Permissions::CONNECT,
                id,
                kind: PermissionOverwriteType::Member,
            });
        }
    }
    Ok(())
}

/// Staff unlocked channel `ch`: what changed in a temporary channel during the lock is written now.
/// Only logs a failure; the next press writes it too.
pub(crate) async fn unlocked(app: &App, gid: Id<GuildMarker>, ch: u64) {
    let r = async {
        match store::get(&app.pool, ch as i64).await? {
            Some(row) => apply(app, gid, &row).await,
            None => Ok(()),
        }
    };
    if let Err(e) = r.await {
        tracing::warn!(?e, %gid, "writing a temporary channel's rights after its unlock failed");
    }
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

/// The member picker of Transfer, as a private message.
fn picker(text: &str) -> InteractionResponse {
    let menu = Component::SelectMenu(SelectMenu {
        channel_types: None,
        custom_id: format!("{}pick:transfer", store::PANEL_ID),
        default_values: None,
        disabled: false,
        id: None,
        kind: SelectMenuType::User,
        max_values: Some(1),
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
    let (Some(gid), Some(ch), Some(user)) =
        (i.guild_id, i.channel.as_ref().map(|c| c.id), i.author())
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

const PROTECTING: &str = "Brim is protecting the server now. This works again when it ends.";

const CHANNEL_LOCKED: &str =
    "This channel is locked by the staff now. This works again when they unlock it.";

/// Why the buttons that change who may come in or see a channel wait now: Brim protects the server
/// (`crate::protecting`), or staff locked this channel. So they neither open a locked channel nor
/// write over a lock's overwrites. A failed read counts as locked.
async fn waits(app: &App, gid: Id<GuildMarker>, ch: Id<ChannelMarker>) -> Option<&'static str> {
    if crate::protecting::now_or_doubt(app, gid).await.is_some() {
        return Some(PROTECTING);
    }
    let locked = brim_core::protect::channel_locked(&app.pool, ch.get()).await;
    locked.unwrap_or(true).then_some(CHANNEL_LOCKED)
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
    let action = rest.split(':').next().unwrap_or_default();
    if action == "claim" {
        return claim(app, gid, ch, user, &row).await;
    }
    if !may(app, gid, &row, user).await? {
        return Ok(tell(app, gid, "Only the owner of this channel can do that.").await);
    }
    let c = ch.get() as i64;
    Ok(match (action, &i.data) {
        ("lock" | "hide" | "unlock" | "show", _) => {
            if let Some(why) = waits(app, gid, ch).await {
                return Ok(tell(app, gid, why).await);
            }
            let (locked, hidden, what) = match action {
                "lock" => (
                    Some(true),
                    None,
                    "The channel is locked: only invited members come in.",
                ),
                "hide" => (
                    None,
                    Some(true),
                    "The channel is hidden: only members inside and invited members see it.",
                ),
                "unlock" => (Some(false), None, "The channel is unlocked."),
                _ => (None, Some(false), "The channel is shown."),
            };
            store::set_flags(&app.pool, c, locked, hidden).await?;
            apply(app, gid, &store::get(&app.pool, c).await?.unwrap_or(row)).await?;
            refresh(app, ch).await;
            tell(app, gid, what).await
        }
        ("limit", Some(InteractionData::MessageComponent(_))) => modal(
            &format!("{}limit", store::PANEL_ID),
            "User limit",
            input("v", "How many members (0 to 99, 0 is no limit)", 2, ""),
        ),
        ("limit", _) => {
            let n: Option<u16> = typed(i)
                .and_then(|t| t.trim().parse().ok())
                .filter(|n| *n <= 99);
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
        ("name" | "invite" | "remove", _) => {
            tell(
                app,
                gid,
                "That button is gone. The name is set on the dashboard. The owner invites and removes members with the `voice` command in this channel's chat.",
            )
            .await
        }
        ("transfer", Some(InteractionData::MessageComponent(_))) => {
            picker("Who gets the channel? They must be inside it.")
        }
        ("pick", Some(InteractionData::MessageComponent(m))) => {
            let picked: Vec<Id<UserMarker>> = m
                .values
                .iter()
                .filter_map(|v| v.parse::<u64>().ok().and_then(Id::new_checked))
                .collect();
            transfer(app, gid, &row, user, &picked).await?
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
    let here = engine::inside(app, gid, ch);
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
    // The owner must have been away for a while: a short drop does not hand the channel over.
    let waited = row.claimable_since.is_some_and(|t| {
        (sqlx::types::chrono::Utc::now() - t).num_seconds() >= brim_core::temp_voice::EMPTY_SECS
    });
    if !waited {
        return Ok(tell(
            app,
            gid,
            "The owner has only just left. Try again in a minute.",
        )
        .await);
    }
    if !give(app, gid, ch, row.owner_id, user).await? {
        return Ok(tell(app, gid, "The channel has a new owner already.").await);
    }
    Ok(tell(app, gid, "You own the channel now.").await)
}

async fn transfer(
    app: &App,
    gid: Id<GuildMarker>,
    row: &Row,
    by: Id<UserMarker>,
    picked: &[Id<UserMarker>],
) -> Result<InteractionResponse> {
    let ch = Id::new(row.channel_id as u64);
    let Some(to) = picked.first().copied() else {
        return Ok(tell(app, gid, "Pick a member.").await);
    };
    let inside = engine::inside(app, gid, ch);
    if to == by || !inside.contains(&to) {
        return Ok(tell(
            app,
            gid,
            "The new owner must be another member inside the channel.",
        )
        .await);
    }
    if !http_err::member(&app.http, gid, to)
        .await?
        .is_some_and(|m| !m.user.bot)
    {
        return Ok(tell(app, gid, "Bots cannot own a channel.").await);
    }
    if store::owned(&app.pool, gid.get() as i64, to.get() as i64)
        .await?
        .is_some()
    {
        return Ok(tell(app, gid, "That member owns a channel already.").await);
    }
    if !give(app, gid, ch, row.owner_id, to).await? {
        return Ok(tell(app, gid, "The channel changed owner already. Try again.").await);
    }
    Ok(tell(app, gid, "The channel has a new owner.").await)
}

/// Invites (`invite`) or removes (`remove`) the members `picked`: the one place for both, run by
/// the `voice` command. Returns what to tell the owner.
async fn change_access(
    app: &App,
    gid: Id<GuildMarker>,
    row: &Row,
    by: Id<UserMarker>,
    what: &str,
    picked: &[Id<UserMarker>],
) -> Result<String> {
    let ch = Id::new(row.channel_id as u64);
    let c = row.channel_id;
    let (mut done, mut skipped, mut full) = (vec![], false, false);
    let owner = Id::new(row.owner_id as u64);
    for u in picked {
        let member = http_err::member(&app.http, gid, *u).await?;
        let mut skip = member.as_ref().is_none_or(|m| m.user.bot) || *u == owner || *u == app.me;
        if what == "invite" {
            skip = skip || crate::antinuke::quarantined(app, gid, *u).await?;
        } else {
            // A permit holder, Owner, Extra Owner or Trusted Admin is never removed.
            skip = skip || {
                let guild_owner = app.guild_info(gid).await?.owner;
                let level = app.level_of(gid, guild_owner, *u, member.as_ref()).await?;
                level != brim_core::permits::Level::None
            };
        }
        if skip {
            skipped = true;
            continue;
        }
        let kind = if what == "invite" {
            "invited"
        } else {
            "blocked"
        };
        if !store::set_access(&app.pool, c, u.get() as i64, kind).await? {
            // The ones saved before the cap still take effect.
            full = true;
            break;
        }
        done.push(*u);
    }
    if !done.is_empty() {
        if let Some(r) = store::get(&app.pool, c).await? {
            apply(app, gid, &r).await?;
        }
    }
    if what == "remove" && !done.is_empty() {
        let inside = engine::inside(app, gid, ch);
        for u in done.iter().filter(|u| inside.contains(u)) {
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
                "log.temp_voice.temporary_channel_member_removed",
                by.get(),
                ch.get(),
                &done
                    .iter()
                    .map(|u| format!("<@{u}>"))
                    .collect::<Vec<_>>()
                    .join(" "),
            ),
        )
        .await;
    }
    let mut parts = vec![];
    if !full || !done.is_empty() {
        let verb = if what == "invite" {
            "Invited"
        } else {
            "Removed"
        };
        let s = if done.len() == 1 { "" } else { "s" };
        parts.push(format!("{verb} {} member{s}.", done.len()));
    }
    if full {
        parts.push(format!(
            "A channel holds at most {MAX_ACCESS} invited and removed members."
        ));
    }
    if skipped {
        parts.push(
            "Brim did not use bots, the owner, quarantined members, or members with a permit."
                .into(),
        );
    }
    Ok(parts.join(" "))
}

/// `voice invite MEMBER...` and `voice remove MEMBER...` (up to five members), typed in the chat
/// of the owner's own temporary channel. The same rule as the panel's buttons had: the channel's
/// owner, or Owner, Extra Owner and Trusted Admin.
pub(crate) async fn command(
    app: &App,
    gid: Id<GuildMarker>,
    invoker: Id<UserMarker>,
    here: Option<Id<ChannelMarker>>,
    args: &[&str],
) -> Result<(
    String,
    Vec<Embed>,
    Vec<twilight_model::channel::message::Component>,
)> {
    let say = async |text: &str| {
        let (t, e) = rendered(app, gid, "voice.reply", &[("text", text)]).await;
        Ok((t, e, vec![]))
    };
    let what = match args.first().copied() {
        Some(w @ ("invite" | "remove")) if args.len() > 1 => w,
        _ => return say("Use `voice invite MEMBER` or `voice remove MEMBER`, in the chat of your temporary channel.").await,
    };
    let row = match here {
        Some(ch) => store::get(&app.pool, ch.get() as i64).await?,
        None => None,
    };
    let Some(row) = row else {
        return say("Use this in the chat of your temporary channel.").await;
    };
    if !may(app, gid, &row, invoker).await? {
        return say("Only the owner of this channel can do that.").await;
    }
    if what == "invite" {
        if let Some(why) = waits(app, gid, Id::new(row.channel_id as u64)).await {
            return say(why).await;
        }
    }
    let mut picked = vec![];
    for w in args[1..].iter().take(5) {
        if let Some(u) = crate::giveaways::mention_id(w).and_then(Id::new_checked) {
            picked.push(u);
            continue;
        }
        match crate::targets::resolve(app, gid, w).await? {
            Ok(u) => picked.push(u),
            Err(e) => return say(&e).await,
        }
    }
    let text = change_access(app, gid, &row, invoker, what, &picked).await?;
    say(&text).await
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
        .filter(|o| o.kind == PermissionOverwriteType::Member)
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::T;
    use serde_json::json;

    const CREATE: u64 = 5000;

    #[test]
    fn the_logs_read_as_their_defaults() {
        use crate::d3_texts_tests::check;
        check("temp_voice", made_log(6, 7, "Chess night"), true);
        check("temp_voice", removed_log(6), true);
        check("temp_voice", stopped_log("the cap is reached"), true);
        check(
            "temp_voice",
            action_log(
                "Temporary Channel Member Removed",
                "log.temp_voice.temporary_channel_member_removed",
                6,
                7,
                "<@8>",
            ),
            true,
        );
    }

    fn first(t: &T) -> u64 {
        t.base + 1000
    }

    /// A server with the part on, one open channel owned by `a`, and members a, b, c.
    async fn setup(t: &T) -> (u64, u64, u64) {
        let cfg = json!({"voice": {"enabled": true, "creators": [{"channel": CREATE.to_string()}]},
            "automod": {"enabled": true, "filters": {"words": {"filter": {"enabled": true, "action": "delete"}, "strict": ["darn"]}}}});
        t.server_config(0, t.owner(), cfg).await;
        let g = t.g(0).get();
        let (a, b, c) = (t.base + 101, t.base + 102, t.base + 103);
        t.set(|m| {
            m.overwrites.insert(CREATE, vec![]);
            m.channel_guild.insert(CREATE, g);
            for u in [a, b, c] {
                m.members.insert((g, u), vec![]);
            }
        });
        assert!(store::insert(
            &t.app.pool,
            g as i64,
            first(t) as i64,
            CREATE as i64,
            a as i64
        )
        .await
        .unwrap());
        (a, b, c)
    }

    fn who(t: &T, user: u64) -> Value {
        json!({"user": {"id": user.to_string(), "username": "u", "discriminator": "0", "avatar": null},
            "roles": [], "joined_at": "2020-01-01T00:00:00.000000+00:00", "deaf": false, "mute": false,
            "flags": 0, "permissions": "0", "guild_id": t.g(0).get().to_string()})
    }

    fn base(t: &T, user: u64, kind: u8, data: Value) -> Interaction {
        serde_json::from_value(json!({
            "id": "1", "application_id": "1", "type": kind, "token": "x", "version": 1,
            "attachment_size_limit": 0, "authorizing_integration_owners": {}, "entitlements": [],
            "guild_id": t.g(0).get().to_string(),
            "channel": {"id": first(t).to_string(), "type": 2},
            "member": who(t, user), "data": data}))
        .unwrap()
    }

    fn press(t: &T, user: u64, id: &str, values: &[u64]) -> Interaction {
        let kind = if values.is_empty() { 2 } else { 5 };
        let values: Vec<String> = values.iter().map(|v| v.to_string()).collect();
        base(
            t,
            user,
            3,
            json!({"custom_id": format!("tv:{id}"), "component_type": kind, "values": values}),
        )
    }

    fn typed_in(t: &T, user: u64, id: &str, text: &str) -> Interaction {
        base(
            t,
            user,
            5,
            json!({"custom_id": format!("tv:{id}"), "components": [{"type": 18, "id": 1,
                "component": {"type": 4, "id": 2, "custom_id": "v", "value": text}}]}),
        )
    }

    async fn go(t: &T, user: u64, i: Interaction) -> String {
        let rest = match &i.data {
            Some(InteractionData::MessageComponent(c)) => c.custom_id.clone(),
            Some(InteractionData::ModalSubmit(m)) => m.custom_id.clone(),
            _ => unreachable!(),
        };
        let rest = rest.strip_prefix("tv:").unwrap().to_string();
        let r = route(&t.app, &i, t.g(0), Id::new(first(t)), Id::new(user), &rest)
            .await
            .unwrap();
        serde_json::to_string(&r).unwrap()
    }

    async fn row(t: &T) -> Row {
        store::get(&t.app.pool, first(t) as i64)
            .await
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    async fn only_the_owner_or_a_trusted_admin_changes_the_channel() {
        let Some(t) = T::new(892).await else { return };
        let (a, b, _) = setup(&t).await;
        let path = format!("PATCH /channels/{} ", first(&t));
        // Someone else: refused, nothing changes.
        let said = go(&t, b, press(&t, b, "unlock", &[])).await;
        assert!(said.contains("Only the owner"), "{said}");
        assert!(row(&t).await.locked && t.calls(&path) == 0);
        // The owner: the channel opens, Brim writes the list of rights once, and the panel's
        // buttons follow the new state.
        store::set_panel(&t.app.pool, first(&t) as i64, 777)
            .await
            .unwrap();
        go(&t, a, press(&t, a, "unlock", &[])).await;
        assert_eq!(
            t.calls(&format!("PATCH /channels/{}/messages/777 ", first(&t))),
            1
        );
        assert!(!row(&t).await.locked);
        assert_eq!(t.calls(&path), 1);
        go(&t, a, press(&t, a, "lock", &[])).await;
        assert!(row(&t).await.locked);
        // A Trusted Admin works on any channel.
        t.exec("INSERT INTO trusted_admins (guild_id, user_id) VALUES ($1, $1 + 104)")
            .await;
        let ta = t.base + 104;
        t.set(|m| {
            m.members.insert((t.g(0).get(), ta), vec![]);
        });
        go(&t, ta, press(&t, ta, "hide", &[])).await;
        assert!(row(&t).await.hidden);
        t.cleanup().await;
    }

    #[tokio::test]
    async fn invite_and_remove_keep_the_cap_and_spare_staff() {
        let Some(t) = T::new(893).await else { return };
        let (a, b, c) = setup(&t).await;
        let ch = first(&t) as i64;
        let say = async |who: u64, words: &[&str]| {
            let here = Some(Id::new(first(&t)));
            let r = command(&t.app, t.g(0), Id::new(who), here, words)
                .await
                .unwrap();
            serde_json::to_string(&r).unwrap()
        };
        let (mb, mc) = (format!("<@{b}>"), format!("<@{c}>"));
        // Only the owner may; a word that is no command says how to use it.
        let said = say(b, &["invite", &mb]).await;
        assert!(said.contains("Only the owner"), "{said}");
        assert!(say(a, &["invite"]).await.contains("voice invite MEMBER"));
        say(a, &["invite", &mb]).await;
        assert_eq!(
            store::access(&t.app.pool, ch).await.unwrap(),
            [(b as i64, "invited".to_string())]
        );
        // Removing turns the invite into a block and disconnects the member who is inside.
        t.app
            .logger
            .lock()
            .unwrap()
            .voice_update(t.g(0), Id::new(b), Some(Id::new(first(&t))));
        say(a, &["remove", &mb]).await;
        assert_eq!(
            store::access(&t.app.pool, ch).await.unwrap(),
            [(b as i64, "blocked".to_string())]
        );
        assert_eq!(
            t.calls(&format!("PATCH /guilds/{}/members/{b} ", t.g(0).get())),
            1
        );
        // A Trusted Admin is never removed.
        t.exec("INSERT INTO trusted_admins (guild_id, user_id) VALUES ($1, $1 + 103)")
            .await;
        say(a, &["remove", &mc]).await;
        assert!(store::access(&t.app.pool, ch)
            .await
            .unwrap()
            .iter()
            .all(|x| x.0 != c as i64));
        // The cap of 25 invited and removed members.
        for i in 0..25 {
            store::set_access(&t.app.pool, ch, 9_000 + i, "invited")
                .await
                .unwrap();
        }
        let said = say(a, &["invite", &mc]).await;
        assert!(said.contains("at most 25"), "{said}");
        // The old buttons say where they went.
        let said = go(&t, a, press(&t, a, "invite", &[])).await;
        assert!(said.contains("button is gone"), "{said}");
        assert_eq!(
            store::access_count(&t.app.pool, ch).await.unwrap(),
            MAX_ACCESS
        );
        t.cleanup().await;
    }

    #[tokio::test]
    async fn transfer_and_claim_follow_who_is_inside() {
        let Some(t) = T::new(894).await else { return };
        let (a, b, c) = setup(&t).await;
        let ch = Id::new(first(&t));
        let inside = |u: u64| {
            t.app
                .logger
                .lock()
                .unwrap()
                .voice_update(t.g(0), Id::new(u), Some(ch));
        };
        inside(a);
        inside(b);
        // Transfer: only to a member inside.
        let said = go(&t, a, press(&t, a, "pick:transfer", &[c])).await;
        assert!(said.contains("inside"), "{said}");
        go(&t, a, press(&t, a, "pick:transfer", &[b])).await;
        assert_eq!(row(&t).await.owner_id, b as i64);
        // Claim: refused while the owner is inside, works when the owner has left.
        let said = go(&t, a, press(&t, a, "claim", &[])).await;
        assert!(said.contains("owner is inside"), "{said}");
        t.app
            .logger
            .lock()
            .unwrap()
            .voice_update(t.g(0), Id::new(b), None);
        // Just left: a short drop does not hand the channel over.
        let said = go(&t, a, press(&t, a, "claim", &[])).await;
        assert!(said.contains("only just left"), "{said}");
        store::mark_claimable(&t.app.pool, first(&t) as i64)
            .await
            .unwrap();
        sqlx::query("UPDATE temp_voice_channels SET claimable_since = now() - interval '2 minutes' WHERE channel_id = $1")
            .bind(first(&t) as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
        let said = go(&t, a, press(&t, a, "claim", &[])).await;
        assert!(said.contains("own the channel now"), "{said}");
        assert_eq!(row(&t).await.owner_id, a as i64);
        t.cleanup().await;
    }

    #[tokio::test]
    async fn the_limit_is_a_number_from_0_to_99() {
        let Some(t) = T::new(895).await else { return };
        let (a, _, _) = setup(&t).await;
        // The limit: a number from 0 to 99.
        let said = go(&t, a, typed_in(&t, a, "limit", "100")).await;
        assert!(said.contains("0 to 99"), "{said}");
        go(&t, a, typed_in(&t, a, "limit", "4")).await;
        assert_eq!(t.calls("\"user_limit\":4"), 1);
        t.cleanup().await;
    }

    #[tokio::test]
    async fn fifty_owners_pressing_at_once_all_land() {
        let Some(t) = T::new(896).await else { return };
        let (a, _, _) = setup(&t).await;
        let g = t.g(0).get() as i64;
        let mut owners = vec![(first(&t) as i64, a)];
        for i in 1..50u64 {
            let (ch, u) = (first(&t) + i, t.base + 200 + i);
            t.set(|m| {
                m.members.insert((g as u64, u), vec![]);
            });
            store::insert(&t.app.pool, g, ch as i64, CREATE as i64, u as i64)
                .await
                .unwrap();
            owners.push((ch as i64, u));
        }
        let mut all = vec![];
        for (ch, u) in owners.clone() {
            let (app, gid) = (t.app.clone(), t.g(0));
            let mut i = press(&t, u, "unlock", &[]);
            i.channel = serde_json::from_value(json!({"id": ch.to_string(), "type": 2})).ok();
            all.push(tokio::spawn(async move {
                route(&app, &i, gid, Id::new(ch as u64), Id::new(u), "unlock")
                    .await
                    .unwrap();
            }));
        }
        for h in all {
            h.await.unwrap();
        }
        let open = store::of_guild(&t.app.pool, g).await.unwrap();
        assert_eq!(open.len(), 50);
        assert!(open.iter().all(|r| !r.locked), "every change landed once");
        t.cleanup().await;
    }

    async fn say(t: &T, who: u64, words: &[&str]) -> String {
        let here = Some(Id::new(first(t)));
        let r = command(&t.app, t.g(0), Id::new(who), here, words).await;
        serde_json::to_string(&r.unwrap()).unwrap()
    }

    fn inside(t: &T, u: u64) {
        let ch = Some(Id::new(first(t)));
        let mut l = t.app.logger.lock().unwrap();
        l.voice_update(t.g(0), Id::new(u), ch);
    }

    /// The overwrites of the last write to the channel, by member or role id: (allow, deny).
    fn written(t: &T) -> std::collections::HashMap<u64, (u64, u64)> {
        let head = format!("PATCH /channels/{} ", first(t));
        let m = t.mock.lock().unwrap();
        let line = m.log.iter().rev().find_map(|l| {
            let at = l.find(&head)?;
            Some(l[at + head.len()..].to_string())
        });
        let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        let n = |v: &Value| -> u64 { v.as_str().unwrap().parse().unwrap() };
        v["permission_overwrites"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| (n(&o["id"]), (n(&o["allow"]), n(&o["deny"]))))
            .collect()
    }

    /// The log of `voice remove` names who was removed, not who was skipped, and nobody removed is
    /// no log line. A removal that reaches the cap still disconnects and logs the ones before it.
    #[tokio::test]
    async fn a_removal_logs_and_disconnects_exactly_the_removed_members() {
        let Some(t) = T::new(314).await else { return };
        let (a, b, c) = setup(&t).await;
        let ch = first(&t) as i64;
        sqlx::query("UPDATE guild_config SET config = config || $2 WHERE guild_id = $1")
            .bind(t.g(0).get() as i64)
            .bind(json!({"logging": {"routes": {"voice": "88"}}}))
            .execute(&t.app.pool)
            .await
            .unwrap();
        t.app.forget_cfg(t.g(0).get());
        t.app
            .log_public
            .lock()
            .unwrap()
            .insert((t.g(0), Id::new(88)), (false, std::time::Instant::now()));
        t.exec("INSERT INTO trusted_admins (guild_id, user_id) VALUES ($1, $1 + 103)")
            .await;
        let (mb, mc) = (format!("<@{b}>"), format!("<@{c}>"));
        assert!(say(&t, a, &["remove", &mc]).await.contains("Removed 0"));
        assert_eq!(t.calls("POST /channels/88/messages"), 0, "nobody removed");
        // One place is left: b takes it, the next one does not fit.
        for i in 0..MAX_ACCESS - 1 {
            store::set_access(&t.app.pool, ch, 9_000 + i, "blocked")
                .await
                .unwrap();
        }
        let d = t.base + 104;
        t.set(|m| {
            m.members.insert((t.g(0).get(), d), vec![]);
        });
        inside(&t, b);
        let said = say(&t, a, &["remove", &mc, &mb, &format!("<@{d}>")]).await;
        assert!(
            said.contains("Removed 1 member.") && said.contains("at most 25"),
            "{said}"
        );
        let kick = format!("PATCH /guilds/{}/members/{b} ", t.g(0).get());
        assert_eq!(t.calls(&kick), 1);
        let log = |who: &str| {
            let m = t.mock.lock().unwrap();
            let mut l = m.log.iter();
            l.any(|l| l.starts_with("POST /channels/88/messages") && l.contains(who))
        };
        assert!(log(&mb) && !log(&mc), "only the removed member is named");
        t.cleanup().await;
    }

    /// A quarantined member gets no access from the owner: not by an invite, and not when a press
    /// writes the rights of the channel again.
    #[tokio::test]
    async fn a_quarantined_member_stays_out_of_a_temporary_channel() {
        let Some(t) = T::new(315).await else { return };
        let (a, b, c) = setup(&t).await;
        say(&t, a, &["invite", &format!("<@{b}>")]).await;
        assert_ne!(written(&t)[&b].0, 0, "invited");
        for q in [
            "INSERT INTO quarantines (guild_id, user_id, saved_roles)
             VALUES ($1, $1 + 102, '{}'), ($1, $1 + 103, '{}')",
            "INSERT INTO quarantine_overwrites (guild_id, user_id, channel_id, had, allow, deny)
             VALUES ($1, $1 + 102, $1 + 1000, true, 1024, 0)",
        ] {
            t.exec(q).await;
        }
        let said = say(&t, a, &["invite", &format!("<@{c}>")]).await;
        assert!(said.contains("Invited 0"), "{said}");
        go(&t, a, press(&t, a, "unlock", &[])).await;
        let ows = written(&t);
        let shut = (Permissions::VIEW_CHANNEL | Permissions::CONNECT).bits();
        assert_eq!(ows[&b], (0, shut), "the quarantine's deny stays");
        assert!(!ows.contains_key(&c));
        t.exec("DELETE FROM quarantine_overwrites WHERE guild_id = $1")
            .await;
        t.cleanup().await;
    }

    /// Staff locked this one channel: no press writes over the lock, and the unlock writes what
    /// the owner changed meanwhile.
    #[tokio::test]
    async fn a_staff_lock_on_the_channel_stays_until_the_unlock() {
        let Some(t) = T::new(316).await else { return };
        let (a, b, _) = setup(&t).await;
        let lock = brim_automod::lockdown::LockKind::Channel(first(&t));
        let snap = json!({"kind": lock, "role_perms": [], "channel_denies": [], "join_lock": false,
            "invites_paused": false});
        sqlx::query("INSERT INTO lock_snapshots (guild_id, kind, state, snapshot) VALUES ($1, $3, 'locked', $2)")
            .bind(t.g(0).get() as i64)
            .bind(snap)
            .bind(format!("{:?}", Some(&lock)))
            .execute(&t.app.pool)
            .await
            .unwrap();
        let path = format!("PATCH /channels/{} ", first(&t));
        for id in ["unlock", "show"] {
            let said = go(&t, a, press(&t, a, id, &[])).await;
            assert!(said.contains("locked by the staff"), "{said}");
        }
        say(&t, a, &["remove", &format!("<@{b}>")]).await;
        assert_eq!(t.calls(&path), 0, "the lock's overwrites stay");
        // An update with no overwrite for `b`, more than 30 seconds later.
        crate::temp_voice::own(first(&t), true);
        let bare: twilight_model::channel::Channel =
            serde_json::from_value(json!({"id": first(&t).to_string(), "type": 2})).unwrap();
        let later = async || {
            t.exec("UPDATE temp_voice_access SET added_at = added_at - interval '1 minute'")
                .await;
            on_channel_update(&t.app, &bare).await.unwrap();
            t.count("SELECT count(*) FROM temp_voice_access WHERE channel_id = $1 + 1000")
                .await
        };
        assert_eq!(later().await, 1, "during the lock");
        crate::lockdown::unlock(&t.app, t.g(0), Some(&lock))
            .await
            .unwrap();
        assert_eq!(written(&t)[&b], (0, Permissions::CONNECT.bits()));
        assert_eq!(later().await, 0, "written, so a removal counts again");
        t.exec("DELETE FROM lock_snapshots WHERE guild_id = $1")
            .await;
        t.cleanup().await;
    }
}
