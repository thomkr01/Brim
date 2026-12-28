//! Gateway event dispatch: logging first, then commands, automod and anti-nuke.
use anyhow::{Context, Result};
use brim_logging::{embed::RED, Log, LogConfig, LogKind, LogMessage};
use std::{
    borrow::Cow,
    sync::{atomic::Ordering::Relaxed, Arc},
    time::Instant,
};
use twilight_gateway::Event;
use twilight_http_ratelimiting::pace;
use twilight_model::{
    channel::{
        message::{
            component::{ActionRow, Button, ButtonStyle, Component},
            AllowedMentions, Embed,
        },
        Channel,
    },
    http::attachment::Attachment,
    id::{
        marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker},
        Id,
    },
};

use crate::{
    antinuke, app::App, automod, commands, confirm, metrics, prefix, reports, slash, tickets,
    verify,
};

/// A thread or forum post of a channel on the log ignore list: its message logs are ignored too.
/// Returns the thread to add to the list for this event.
async fn ignored_thread(
    app: &App,
    gid: Id<GuildMarker>,
    cfg: &LogConfig,
    ev: &Event,
) -> Option<Id<ChannelMarker>> {
    if cfg.ignored_channels.is_empty() {
        return None;
    }
    let ch = match ev {
        Event::MessageCreate(m) => m.channel_id,
        Event::MessageUpdate(m) => m.0.channel_id,
        Event::MessageDelete(m) => m.channel_id,
        Event::MessageDeleteBulk(m) => m.channel_id,
        _ => return None,
    };
    if cfg.ignored_channels.contains(&ch) {
        return None;
    }
    let (parent, _) = app.channel_scope(gid, ch).await.ok()?;
    (parent != ch && cfg.ignored_channels.contains(&parent)).then_some(ch)
}

fn guild_of(ev: &Event) -> Option<u64> {
    let g = match ev {
        Event::MessageCreate(m) => m.guild_id,
        Event::MessageUpdate(m) => m.0.guild_id,
        Event::MessageDelete(m) => m.guild_id,
        Event::MessageDeleteBulk(m) => m.guild_id,
        Event::MemberAdd(m) => Some(m.guild_id),
        Event::MemberRemove(m) => Some(m.guild_id),
        Event::GuildAuditLogEntryCreate(e) => e.0.guild_id,
        Event::AutoModerationActionExecution(e) => Some(e.guild_id),
        Event::VoiceStateUpdate(v) => v.0.guild_id,
        Event::GuildScheduledEventCreate(e) => Some(e.guild_id),
        Event::GuildScheduledEventUpdate(e) => Some(e.guild_id),
        Event::GuildScheduledEventDelete(e) => Some(e.guild_id),
        Event::GuildScheduledEventUserAdd(e) => Some(e.guild_id),
        Event::GuildScheduledEventUserRemove(e) => Some(e.guild_id),
        Event::GuildUpdate(g) => Some(g.id),
        Event::ThreadCreate(t) => t.guild_id,
        Event::ThreadUpdate(t) => t.guild_id,
        Event::ThreadDelete(t) => Some(t.guild_id),
        Event::ThreadListSync(s) => Some(s.guild_id),
        _ => None,
    };
    g.map(|g| g.get())
}

/// Channel and role updates drop the cached answer sooner.
const PUBLIC_TTL: std::time::Duration = std::time::Duration::from_secs(300);

/// Logs carry deleted messages and staff actions, so they never go where @everyone, or a main
/// role every member gets, can read them. Err when the channel is not in `gid`: a stored id from
/// before the save-time checks must not post one server's logs into another.
pub(crate) async fn public(
    app: &App,
    gid: Id<GuildMarker>,
    channel: Id<ChannelMarker>,
) -> Result<bool> {
    let cached = app.log_public.lock().unwrap().get(&(gid, channel)).copied();
    if let Some((p, _)) = cached.filter(|(_, at)| at.elapsed() < PUBLIC_TTL) {
        return Ok(p);
    }
    let c = app.http.channel(channel).await?.model().await?;
    anyhow::ensure!(
        c.guild_id == Some(gid),
        "not logging to {channel}: that channel is not in this server, pick a log channel of this server"
    );
    let main = match c.guild_id {
        Some(gid) => app.cfg(gid.get()).await?.lockdown.main_roles.clone(),
        None => vec![],
    };
    public_with(app, c, &main).await
}

/// [`public`] for a fetched channel with the main roles given; it reads no config, so a caller
/// inside `App::cfg` can use it.
pub(crate) async fn public_with(
    app: &App,
    c: twilight_model::channel::Channel,
    main: &[Id<RoleMarker>],
) -> Result<bool> {
    let channel = c.id;
    let p = match c.guild_id {
        Some(gid) => {
            // By the permissions a lock saved: the channel is public again once it ends.
            let info = crate::lockdown::unlocked_info(app, gid).await?;
            let perms = |r: u64| info.role_perms.get(&Id::new(r)).copied().unwrap_or(0);
            let ows = c.permission_overwrites.unwrap_or_default();
            let ow = |r: u64| {
                ows.iter()
                    .find(|o| o.id.get() == r && o.kind == twilight_model::channel::permission_overwrite::PermissionOverwriteType::Role)
                    .map_or((0, 0), |o| (o.allow.bits(), o.deny.bits()))
            };
            let main: Vec<u64> = main.iter().map(|r| r.get()).collect();
            brim_antinuke::reach::public(perms, ow, gid.get(), &main)
        }
        None => false,
    };
    if let Some(gid) = c.guild_id {
        app.log_public
            .lock()
            .unwrap()
            .insert((gid, channel), (p, Instant::now()));
    }
    Ok(p)
}

/// A held-back log is not only in the container log: the owner hears once a day per channel.
pub(crate) async fn warn_public(app: &App, channel: Id<ChannelMarker>) {
    static LAST: std::sync::Mutex<std::collections::BTreeMap<u64, i64>> =
        std::sync::Mutex::new(std::collections::BTreeMap::new());
    if !crate::reply::alert_due(
        &mut LAST.lock().unwrap(),
        channel.get(),
        crate::app::now_secs(),
        86_400,
    ) {
        return;
    }
    let gid = match app.http.channel(channel).await {
        Ok(r) => r.model().await.ok().and_then(|c| c.guild_id),
        Err(_) => None,
    };
    if let Some(gid) = gid {
        let text = format!(
            "Brim did not post a log in <#{channel}>: every member can read that channel. Make it private, or press **Make private** under the security score on the dashboard."
        );
        crate::reply::dm_owner(app, gid, "dm.owner_alert", &text).await;
    }
}

/// A link button row under a log, or nothing.
pub(crate) fn link_row(link: Option<&(&str, String)>) -> Vec<Component> {
    link.map(|(label, url)| {
        Component::ActionRow(ActionRow {
            id: None,
            components: vec![Component::Button(brim_logging::emoji::LINK.on(Button {
                id: None,
                custom_id: None,
                disabled: false,
                emoji: None,
                label: Some((*label).into()),
                style: ButtonStyle::Link,
                url: Some(url.clone()),
                sku_id: None,
            }))],
        })
    })
    .into_iter()
    .collect()
}

/// The Bot Messages key of a log type: `log.<serde name>`.
fn log_key(kind: LogKind) -> String {
    let name = serde_json::to_value(kind).ok();
    format!(
        "log.{}",
        name.as_ref().and_then(|v| v.as_str()).unwrap_or("")
    )
}

/// What a log tells the Bot Messages entries beyond its title: the entry it belongs to when the
/// title does not name one, and the values an edited version of that entry may fill (see
/// `Log::entry`, `Log::var`).
#[derive(Default)]
pub(crate) struct Meta {
    entry: Option<String>,
    vars: Vec<(String, String)>,
}

impl Meta {
    fn of(log: &Log) -> Self {
        let (entry, vars) = log.meta();
        Self {
            entry: entry.map(Into::into),
            vars: vars.to_vec(),
        }
    }
}

/// The log with the server's saved frame laid over it (Bot Messages page); its own entry and
/// values reach an entry of facts. `key` is the log's group (`log.<group>`): the entry of its type (found by its title) wins, else the group's own entry,
/// which is also where an edit from before the per-type entries sits.
pub(crate) async fn framed_log(app: &App, gid: Id<GuildMarker>, key: &str, log: Log) -> Embed {
    let meta = Meta::of(&log);
    framed_with(app, gid, key, &log.build(), &meta).await
}

#[cfg(test)]
async fn framed(app: &App, gid: Id<GuildMarker>, key: &str, embed: &Embed) -> Embed {
    framed_with(app, gid, key, embed, &Meta::default()).await
}

async fn framed_with(
    app: &App,
    gid: Id<GuildMarker>,
    key: &str,
    embed: &Embed,
    meta: &Meta,
) -> Embed {
    let mut out = framed_by_entry(app, gid, key, embed, meta).await;
    brim_logging::titles::retitle(key, embed, &mut out);
    out
}

async fn framed_by_entry(
    app: &App,
    gid: Id<GuildMarker>,
    key: &str,
    embed: &Embed,
    meta: &Meta,
) -> Embed {
    if brim_logging::botmsg::find(key).is_none_or(|d| d.locked) {
        return embed.clone();
    }
    let typed = brim_logging::botmsg::log_type_key(key, embed.title.as_deref().unwrap_or(""));
    let own = meta.entry.as_deref();
    // A log with its own entry that shares a title with an entry of facts (two "Rule Not
    // Approved" logs) must not take that other entry's edit: it says something else.
    let typed = typed
        .filter(|t| own.is_none() || !brim_logging::botmsg::find(t).is_some_and(|d| d.details()));
    // A security log in an ordinary group (NSFW, webhook spam) never takes that group's frame,
    // which any Admin may edit without the security rules.
    let secure = |k: &str| brim_logging::botmsg::find(k).is_some_and(|d| d.security);
    let group =
        (!own.into_iter().chain(typed.as_deref()).any(secure) || secure(key)).then_some(key);
    // One read for all candidate keys (most logs have up to three), tried in order.
    let keys: Vec<&str> = own
        .into_iter()
        .chain(typed.as_deref())
        .chain(group)
        .collect();
    let stored = crate::reply::stored_msgs(app, gid, &keys).await;
    for k in keys {
        // A copy without {text} is never sent (`render` falls back), so the next entry is tried.
        if let Some(stored) = stored
            .get(k)
            .filter(|s| brim_logging::botmsg::missing_text(k, s).is_none())
        {
            // An entry that names the log's facts (`{case}`, `{reason}` ...) is the whole log;
            // a frame only wraps the log's own text.
            let detailed = brim_logging::botmsg::find(k).is_some_and(|d| d.details());
            return if detailed {
                over(k, stored, embed, &meta.vars, true)
            } else {
                frame_over(k, stored, embed)
            };
        }
    }
    embed.clone()
}

/// Lays a saved log frame over `embed`: title and text from the frame (filled with the log's own),
/// colour, footer and pictures when the frame sets them, its fields added. Over Discord's 6000
/// characters the log is sent as built, so an edit never loses a log.
pub(crate) fn frame_over(key: &str, stored: &serde_json::Value, embed: &Embed) -> Embed {
    over(key, stored, embed, &[], false)
}

use brim_logging::overlay::over;

/// Logged text is user-controlled, so it is sent with mentions disabled.
#[allow(clippy::too_many_arguments)]
async fn send_with(
    app: &App,
    gid: Id<GuildMarker>,
    channel: Id<ChannelMarker>,
    (key, meta): (&str, &Meta),
    pings: &str,
    embed: &Embed,
    rows: &[Component],
    mentions: &AllowedMentions,
    files: &[Attachment],
    gather: bool,
) -> Result<Option<Id<MessageMarker>>> {
    let embed = framed_with(app, gid, key, embed, meta).await;
    // Only for a log whose message nobody edits or replies to later: a gathered post holds others.
    if gather && pings.is_empty() && rows.is_empty() && files.is_empty() {
        let posted = Box::pin(gathered(app, gid, channel, embed)).await;
        return posted.map(|()| None);
    }
    // The caller needs the message, so no later try can take its place: a long wait of Discord is
    // waited out.
    let sent = async {
        private(app, gid, channel).await?;
        let post = app.http.create_message(channel).content(pings);
        let post = post
            .embeds(std::slice::from_ref(&embed))
            .components(rows)
            .allowed_mentions(Some(mentions))
            .attachments(files);
        anyhow::Ok(post.await?.model().await?.id)
    };
    pace::hand_back(std::time::Duration::MAX, Box::pin(sent))
        .await
        .map(Some)
}

/// An error when every member can read the log channel.
async fn private(app: &App, gid: Id<GuildMarker>, channel: Id<ChannelMarker>) -> Result<()> {
    if public(app, gid, channel).await? {
        warn_public(app, channel).await;
        anyhow::bail!(
            "not logging to {channel}: @everyone can read it, pick a private log channel"
        );
    }
    Ok(())
}

/// Posts a log that may share its message with others. While Discord cannot take it, it waits in
/// `late_logs`; an error means that it was refused.
async fn gathered(
    app: &App,
    gid: Id<GuildMarker>,
    channel: Id<ChannelMarker>,
    embed: Embed,
) -> Result<()> {
    if !app.late_logs.waiting(channel) {
        match crate::http_err::short_waits(private(app, gid, channel)).await {
            Ok(()) => return post_gathered(app, gid, channel, embed).await,
            Err(e) if !crate::http_err::passing(&e) => return Err(e),
            Err(e) => tracing::warn!(?e, %channel, "reading a log channel failed, trying again"),
        }
    }
    app.late_logs.keep(gid, channel, vec![embed], None);
    Ok(())
}

/// What a waiting log learns: that it was posted, or that it posts next for the channel.
pub enum Turn {
    Done(Result<(), String>),
    Post,
}

/// Logs waiting for a channel's post under way, with where each one learns its [`Turn`].
pub type LogPosts = std::sync::Mutex<
    std::collections::HashMap<
        Id<ChannelMarker>,
        std::collections::VecDeque<(Embed, tokio::sync::oneshot::Sender<Turn>)>,
    >,
>;

/// Discord allows 10 embeds and 6,000 characters in one message.
const GATHER_MAX: usize = 10;
const GATHER_CHARS: usize = 6000;

/// Posts `embed` in `channel`. While a post to the channel is under way, the logs that come in
/// wait; the next post takes the first of them and up to 9 more: Discord allows about 5 posts
/// in 5 seconds per channel, so a wave of joins or bans would otherwise fall minutes behind. A
/// quiet channel gets each log at once, as before. No caller waits for more than its own post
/// and the one before it.
async fn post_gathered(
    app: &App,
    gid: Id<GuildMarker>,
    channel: Id<ChannelMarker>,
    embed: Embed,
) -> Result<()> {
    let rx = {
        let mut q = app.log_posts.lock().unwrap();
        match q.get_mut(&channel) {
            Some(waiting) => {
                let (tx, rx) = tokio::sync::oneshot::channel();
                waiting.push_back((embed.clone(), tx));
                Some(rx)
            }
            None => {
                q.insert(channel, Default::default());
                None
            }
        }
    };
    if let Some(rx) = rx {
        // A waiter that stops after its turn came but before it posts hands the turn on.
        struct Waiting<'a>(
            &'a LogPosts,
            Id<ChannelMarker>,
            Option<tokio::sync::oneshot::Receiver<Turn>>,
        );
        impl Drop for Waiting<'_> {
            fn drop(&mut self) {
                if let Some(mut rx) = self.2.take() {
                    rx.close();
                    if let Ok(Turn::Post) = rx.try_recv() {
                        hand_on(self.0, self.1);
                    }
                }
            }
        }
        let mut waiting = Waiting(&app.log_posts, channel, Some(rx));
        let turn = waiting.2.as_mut().unwrap().await;
        waiting.2 = None;
        match turn {
            Ok(Turn::Done(r)) => return r.map_err(anyhow::Error::msg),
            Ok(Turn::Post) => {}
            // The posting task stopped before this log: it goes alone.
            Err(_) => return crate::late_logs::post(app, gid, channel, vec![embed]).await,
        }
    }
    // This log posts now, with the first waiting ones. The guard frees the channel when this
    // task stops early; the logs still waiting then go alone.
    struct Free<'a>(&'a App, Id<ChannelMarker>, bool);
    impl Drop for Free<'_> {
        fn drop(&mut self) {
            if self.2 {
                self.0.log_posts.lock().unwrap().remove(&self.1);
            }
        }
    }
    let mut free = Free(app, channel, true);
    let batch: Vec<_> = {
        let mut q = app.log_posts.lock().unwrap();
        let waiting = q.entry(channel).or_default();
        let mut chars = embed_chars(&embed);
        let mut n = 0;
        while n + 1 < GATHER_MAX && n < waiting.len() {
            let c = embed_chars(&waiting[n].0);
            if chars + c > GATHER_CHARS {
                break;
            }
            (n, chars) = (n + 1, chars + c);
        }
        waiting.drain(..n).collect()
    };
    let embeds: Vec<Embed> = std::iter::once(embed.clone())
        .chain(batch.iter().map(|w| w.0.clone()))
        .collect();
    let own = match crate::late_logs::post(app, gid, channel, embeds).await {
        Ok(()) => {
            for (_, tx) in batch {
                drop(tx.send(Turn::Done(Ok(()))));
            }
            Ok(())
        }
        // One bad log must not lose the others: each goes alone.
        Err(_) if !batch.is_empty() => {
            for (e, tx) in batch {
                let r = crate::late_logs::post(app, gid, channel, vec![e]).await;
                drop(tx.send(Turn::Done(r.map_err(|e| format!("{e:#}")))));
            }
            crate::late_logs::post(app, gid, channel, vec![embed]).await
        }
        Err(e) => Err(e),
    };
    // The next waiting log posts next; none waiting frees the channel.
    hand_on(&app.log_posts, channel);
    free.2 = false;
    own
}

/// The channel's turn goes to the first waiting log that still listens. With none, the channel is
/// free again.
fn hand_on(posts: &LogPosts, channel: Id<ChannelMarker>) {
    let mut q = posts.lock().unwrap();
    if let Some(waiting) = q.get_mut(&channel) {
        while let Some((e, tx)) = waiting.pop_front() {
            if tx.send(Turn::Post).is_ok() {
                return;
            }
            // Its task stopped: the log is dropped with it, as before.
            drop(e);
        }
    }
    q.remove(&channel);
}

pub(crate) async fn post_embeds(
    app: &App,
    channel: Id<ChannelMarker>,
    embeds: &[Embed],
) -> Result<()> {
    app.http
        .create_message(channel)
        .embeds(embeds)
        .allowed_mentions(Some(&AllowedMentions::default()))
        .await?;
    Ok(())
}

/// Both fit in one message.
pub(crate) fn fits(a: &[Embed], b: &[Embed]) -> bool {
    let chars: usize = a.iter().chain(b).map(embed_chars).sum();
    a.len() + b.len() <= GATHER_MAX && chars <= GATHER_CHARS
}

/// The characters Discord counts toward a message's 6,000.
fn embed_chars(e: &Embed) -> usize {
    let n = |s: &Option<String>| s.as_deref().map_or(0, |s| s.chars().count());
    n(&e.title)
        + n(&e.description)
        + e.footer.as_ref().map_or(0, |f| f.text.chars().count())
        + e.author.as_ref().map_or(0, |a| a.name.chars().count())
        + e.fields
            .iter()
            .map(|f| f.name.chars().count() + f.value.chars().count())
            .sum::<usize>()
}

/// Sends a log a purge held back, when the purge failed before its own entry.
pub(crate) async fn send_held(app: &App, m: &LogMessage) {
    if let Err(e) = send_entry(app, m).await {
        tracing::warn!(?e, channel = %m.channel_id, "log send failed");
    }
}

/// How long a log actor's roles are reused, so a burst of logs reads each member once.
const ROLES_TTL: std::time::Duration = std::time::Duration::from_secs(60);

/// Whether the ignore lists hide this log: one of its actors is an ignored user or holds an
/// ignored role. A failed read sends the log (fail open).
async fn actor_ignored(app: &App, m: &LogMessage) -> bool {
    if m.actors.is_empty() || !m.kind.ignorable() {
        return false;
    }
    let Ok(cfg) = app.cfg(m.guild.get()).await else {
        return false;
    };
    let (users, ignored) = (&cfg.logging.ignored_users, &cfg.logging.ignored_roles);
    if m.actors.iter().any(|a| users.contains(a)) {
        return true;
    }
    if ignored.is_empty() {
        return false;
    }
    for &actor in &m.actors {
        let key = (m.guild, actor);
        let cached = app.log_roles.lock().unwrap().get(&key).cloned();
        let roles = match cached.filter(|(_, at)| at.elapsed() < ROLES_TTL) {
            Some((r, _)) => r,
            None => {
                // A member who left has no roles to read: their log is sent.
                let Ok(member) = crate::http_err::member(&app.http, m.guild, actor).await else {
                    continue;
                };
                let roles = member.map(|m| m.roles).unwrap_or_default();
                let mut c = app.log_roles.lock().unwrap();
                if c.len() >= 1000 {
                    c.retain(|_, (_, at)| at.elapsed() < ROLES_TTL);
                }
                c.insert(key, (roles.clone(), Instant::now()));
                roles
            }
        };
        if roles.iter().any(|r| ignored.contains(r)) {
            return true;
        }
    }
    false
}

async fn send_entry(app: &App, m: &LogMessage) -> Result<()> {
    if actor_ignored(app, m).await {
        return Ok(());
    }
    let mentions = AllowedMentions::default();
    let rows = link_row(m.link.as_ref());
    let meta = Meta {
        entry: None,
        vars: m.vars.clone(),
    };
    let id = send_with(
        app,
        m.guild,
        m.channel_id,
        (&log_key(m.kind), &meta),
        "",
        &m.embed,
        &rows,
        &mentions,
        &[],
        m.file.is_none(),
    )
    .await?;
    if let (Some((name, text)), Some(id)) = (&m.file, id) {
        let file = Attachment::from_bytes(name.clone(), text.as_bytes().to_vec(), 0);
        reply_file(app, m.channel_id, id, file).await?;
    }
    Ok(())
}

/// Discord shows attachments above the embed, so the file is its own message below it, replying to it.
async fn reply_file(
    app: &App,
    channel: Id<ChannelMarker>,
    to: Id<MessageMarker>,
    file: Attachment,
) -> Result<Id<MessageMarker>> {
    Ok(app
        .http
        .create_message(channel)
        .reply(to)
        .fail_if_not_exists(false)
        .allowed_mentions(Some(&AllowedMentions::default()))
        .attachments(&[file])
        .await?
        .model()
        .await?
        .id)
}

/// A ticket log in a private channel, with an optional file below it. It ends with the date and
/// time it happened.
pub(crate) async fn send_private(
    app: &App,
    gid: Id<GuildMarker>,
    channel: Id<ChannelMarker>,
    log: Log,
    file: Option<Attachment>,
) -> Result<(Id<MessageMarker>, Option<Id<MessageMarker>>)> {
    let log = log.time();
    let id = send_with(
        app,
        gid,
        channel,
        ("log.ticket", &Meta::of(&log)),
        "",
        &log.build(),
        &[],
        &AllowedMentions::default(),
        &[],
        false,
    )
    .await?
    .context("no message")?;
    let file = match file {
        Some(f) => Some(reply_file(app, channel, id, f).await?),
        None => None,
    };
    Ok((id, file))
}

/// Every log sent here ends with the date and time it happened.
pub async fn send_log(app: &App, guild: u64, kind: LogKind, embed: Log) -> Result<()> {
    log_files(app, guild, kind, embed, (&[], &[], &[]), true)
        .await
        .map(drop)
}

/// Like [`send_log`], for a log that is the last step of a job. In a job an outage is an error, so the
/// job posts it again, also after a restart.
pub async fn send_job_log(app: &App, guild: u64, kind: LogKind, embed: Log) -> Result<()> {
    let gather = pace::work().is_none();
    log_files(app, guild, kind, embed, (&[], &[], &[]), gather)
        .await
        .map(drop)
}

/// Like [`send_log`] with text files (name, text) below the embed, as a bulk delete log has, and
/// button rows under it.
pub async fn send_log_files(
    app: &App,
    guild: u64,
    kind: LogKind,
    embed: Log,
    files: &[(String, String)],
    attach: &[Attachment],
    rows: &[Component],
) -> Result<Option<(Id<ChannelMarker>, Id<MessageMarker>)>> {
    log_files(app, guild, kind, embed, (files, attach, rows), false).await
}

/// `gather`: the caller does not use the message (see `post_gathered`).
async fn log_files(
    app: &App,
    guild: u64,
    kind: LogKind,
    embed: Log,
    (files, attach, rows): (&[(String, String)], &[Attachment], &[Component]),
    gather: bool,
) -> Result<Option<(Id<ChannelMarker>, Id<MessageMarker>)>> {
    let Some(ch) = app.cfg(guild).await?.logging.target(kind, None) else {
        return Ok(None);
    };
    let mentions = AllowedMentions::default();
    let embed = embed.time();
    let meta = Meta::of(&embed);
    let id = send_with(
        app,
        Id::new(guild),
        ch,
        (&log_key(kind), &meta),
        "",
        &embed.build(),
        rows,
        &mentions,
        attach,
        gather && files.is_empty(),
    )
    .await?;
    let Some(id) = id else { return Ok(None) };
    for (name, text) in files {
        let file = Attachment::from_bytes(name.clone(), text.as_bytes().to_vec(), 0);
        reply_file(app, ch, id, file).await?;
    }
    Ok(Some((ch, id)))
}

/// Like [`send_log`] but pings the given roles (panic mode warns staff roles).
pub async fn send_log_pinging(
    app: &App,
    guild: u64,
    kind: LogKind,
    embed: Log,
    roles: &[Id<RoleMarker>],
) -> Result<()> {
    let Some(ch) = app.cfg(guild).await?.logging.target(kind, None) else {
        return Ok(());
    };
    let pings: String = roles.iter().map(|r| format!("<@&{r}> ")).collect();
    let mentions = AllowedMentions {
        roles: roles.to_vec(),
        ..Default::default()
    };
    let embed = embed.time();
    let meta = Meta::of(&embed);
    send_with(
        app,
        Id::new(guild),
        ch,
        (&log_key(kind), &meta),
        pings.trim_end(),
        &embed.build(),
        &[],
        &mentions,
        &[],
        false,
    )
    .await
    .map(drop)
}

/// Like [`send_log`] with a link button under the embed.
pub async fn send_log_link(
    app: &App,
    guild: u64,
    kind: LogKind,
    embed: Log,
    link: (&str, String),
) -> Result<()> {
    send_log_rows(app, guild, kind, embed, &link_row(Some(&link))).await
}

/// Like [`send_log`] with button rows under the embed.
pub async fn send_log_rows(
    app: &App,
    guild: u64,
    kind: LogKind,
    embed: Log,
    rows: &[Component],
) -> Result<()> {
    send_log_files(app, guild, kind, embed, &[], &[], rows)
        .await
        .map(drop)
}

/// A log of one `event`, routed as the logger's own are (custom type, event route, kind route, general
/// channel) and held back by the ignore lists for `actor`. Nothing when it has no channel.
pub(crate) async fn send_event_log(
    app: &App,
    guild: Id<GuildMarker>,
    kind: LogKind,
    event: brim_logging::LogEvent,
    actor: Id<twilight_model::id::marker::UserMarker>,
    embed: Log,
) -> Result<()> {
    let Some(channel_id) = app
        .cfg(guild.get())
        .await?
        .logging
        .target(kind, Some(event))
    else {
        return Ok(());
    };
    let embed = embed.time();
    let m = LogMessage {
        guild,
        channel_id,
        kind,
        vars: embed.meta().1.to_vec(),
        embed: embed.build(),
        link: None,
        file: None,
        actors: vec![actor],
    };
    send_entry(app, &m).await
}

/// A deleted log channel leaves the config, so its logs reach the main log channel, which says so.
async fn forget_log_channel(app: &App, gid: Id<GuildMarker>, c: &Channel) -> Result<()> {
    if !app.cfg(gid.get()).await?.logging.clone().forget(c.id) {
        return Ok(());
    }
    let saved = crate::settings::save(app, gid, app.me.get(), &["logging"], |doc| {
        let mut log: LogConfig =
            serde_json::from_value(doc["logging"].clone()).map_err(|e| e.to_string())?;
        log.forget(c.id);
        // Merged in, so keys LogConfig does not model survive.
        let new = serde_json::to_value(log).map_err(|e| e.to_string())?;
        if let (Some(old), serde_json::Value::Object(new)) = (doc["logging"].as_object_mut(), new) {
            old.extend(new);
        }
        Ok(())
    })
    .await?;
    saved.map_err(anyhow::Error::msg)?;
    let name = c.name.as_deref().unwrap_or("unknown");
    let embed = Log::new("Log Channel Deleted", RED)
        .line("Channel", &format!("#{name} (`{}`)", c.id))
        .text("Its logs now go to the main log channel. Mod command and voice logs have no main channel, so they stop until you pick a new channel on the dashboard.");
    send_log(app, gid.get(), LogKind::Server, embed).await
}

/// A deleted message may be a giveaway card, a reaction role post or a ticket panel. One read tells
/// whether any is, so a server with none pays one statement per delete.
async fn posts_deleted(app: &App, gid: Id<GuildMarker>, ids: &[i64]) -> Result<()> {
    let (giveaway, reaction, panel): (bool, bool, bool) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM giveaways WHERE guild_id = $1 AND message_id = ANY($2) AND status = 'running'),
                EXISTS (SELECT 1 FROM reaction_posts WHERE guild_id = $1 AND message_id = ANY($2)),
                EXISTS (SELECT 1 FROM ticket_panel_posts WHERE guild_id = $1 AND message_id = ANY($2)
                        AND posted_by = $3)",
    )
    .bind(gid.get() as i64)
    .bind(ids)
    .bind(app.me.get() as i64)
    .fetch_one(&app.pool)
    .await?;
    if giveaway {
        crate::giveaways::on_message_delete(app, gid, ids).await?;
    }
    if reaction {
        crate::reaction_roles::on_message_delete(app, gid, ids).await?;
    }
    if panel {
        crate::tickets::public::on_delete(app, gid, ids).await?;
    }
    Ok(())
}

/// Sends held delete logs once their wait is over. `handle` only flushes when an event arrives,
/// so a quiet guild would otherwise never log its deletes.
pub async fn flush_logs(app: Arc<App>, mut pause: crate::stop::Pause) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
    // A taken batch is sent before the stop; what is left goes out in `shutdown`.
    while pause.wait(tick.tick()).await.is_some() {
        let due = app.logger.lock().unwrap().flush(Instant::now());
        send_due(&app, due).await;
    }
}

/// Sends logs that are due. One channel's logs go in order; channels go side by side, so one slow
/// channel does not hold the logs of every other server.
pub(crate) async fn send_due(app: &App, due: Vec<brim_logging::LogMessage>) {
    let mut by_channel: std::collections::HashMap<_, Vec<_>> = Default::default();
    for m in due {
        by_channel.entry(m.channel_id).or_default().push(m);
    }
    use futures_util::StreamExt;
    futures_util::stream::iter(by_channel.into_values())
        .map(|channel| async move {
            for m in channel {
                if let Err(e) = send_entry(app, &m).await {
                    tracing::warn!(?e, channel = %m.channel_id, "log send failed");
                }
            }
        })
        .buffer_unordered(8)
        .collect::<()>()
        .await;
}

/// What the raw gateway frame carries that twilight's model drops.
#[derive(Default)]
pub struct Extra {
    /// Discord's "likely spammer" user flag of the member who joined or wrote the message.
    pub spammer: bool,
    /// The server before this change of a role ([`crate::live::observe`]).
    pub(crate) was: Option<Arc<crate::hierarchy::GuildInfo>>,
}

/// Runs `f` in its own task that [`shutdown`] waits for, as for the event that started it. For
/// work that is handed off and must not be lost; a loop or a queue worker starts under
/// [`crate::stop`].
pub(crate) fn spawn_waited<F>(f: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    let done = InFlight::new();
    tokio::spawn(async move {
        let _done = done;
        f.await
    });
}

/// A handler or log task that shutdown waits for. Counted down on drop, so one that panics does
/// not stay "in flight" for good.
struct InFlight;

impl InFlight {
    fn new() -> Self {
        metrics::IN_FLIGHT.fetch_add(1, Relaxed);
        InFlight
    }
}

impl Drop for InFlight {
    fn drop(&mut self) {
        metrics::IN_FLIGHT.fetch_sub(1, Relaxed);
    }
}

pub async fn handle(app: Arc<App>, ev: Event, extra: Extra) {
    metrics::EVENTS.fetch_add(1, Relaxed);
    let _done = InFlight::new();
    // Every log line from the handler carries the server id, so a failed Discord call can be traced to it.
    let span = tracing::info_span!("event", guild = ev.guild_id().map(|g| g.get()));
    // Boxed: it is large, and each layer around it would hold a copy.
    let work = Box::pin(async {
        // Who an answer to this event goes to.
        let who = match &ev {
            Event::MessageCreate(m) => Some(&m.author),
            Event::InteractionCreate(i) => i.author(),
            _ => None,
        };
        match who {
            Some(u) => {
                let who = (u.id, Some(u.name.clone()));
                crate::reply::WHO.scope(who, run(&app, &ev, extra)).await
            }
            None => run(&app, &ev, extra).await,
        }
    });
    if let Err(e) = with_turn(tracing::Instrument::instrument(work, span)).await {
        tracing::warn!(?e, kind = ?ev.kind(), guild = ev.guild_id().map(|g| g.get()), "event handler failed");
        metrics::EVENT_ERRORS.fetch_add(1, Relaxed);
    }
}

/// Before the last step: lets running handlers finish (strikes and locks are written as they
/// happen, so nothing else is pending), and sends the held logs. The caller closes the pool, after it gives the claimed jobs back.
pub async fn shutdown(app: &App) {
    for _ in 0..50 {
        if metrics::IN_FLIGHT.load(Relaxed) == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    let held = app
        .logger
        .lock()
        .unwrap()
        .flush(Instant::now() + std::time::Duration::from_secs(3600));
    for m in held {
        if let Err(e) = send_entry(app, &m).await {
            tracing::warn!(?e, "log send failed during shutdown");
        }
    }
    crate::late_logs::last_try(app).await;
    crate::audit_catchup::flush_audit(app).await;
}

/// Events of one server that run past their first await at once (K4). Without a cap a wave of
/// 2,000 joins queued 2,000 tasks on the 10 database connections, and a panic start or nuke
/// revert waited about 0.5 s for one (2.8 s at most); with 16 per server it waits about 5 ms
/// (13 ms at most) and the wave ends about 20 % sooner. Per server, so a raided server that waits
/// on its own Discord limits never holds another server's events. Audit entries (anti-nuke) and
/// interactions (a 3 s answer deadline) take no turn. Anything an event waits for from another
/// event is noted before the turn (`note_parent`, `note_category`). Numbers in
/// `scale_tests::urgent_claims_during_a_join_wave`.
const SERVER_TURNS: usize = 16;

static TURNS: std::sync::Mutex<
    Option<std::collections::HashMap<u64, Arc<tokio::sync::Semaphore>>>,
> = std::sync::Mutex::new(None);

tokio::task_local! {
    /// The turn that the running work holds.
    static HELD: std::sync::Mutex<Option<tokio::sync::OwnedSemaphorePermit>>;
}

/// Runs `f`, work that can [`hold`] a turn until it ends.
pub(crate) async fn with_turn<F: std::future::Future>(f: F) -> F::Output {
    HELD.scope(Default::default(), f).await
}

/// The running work has this turn from now on.
pub(crate) fn hold(turn: Option<tokio::sync::OwnedSemaphorePermit>) {
    let _ = HELD.try_with(|h| *h.lock().unwrap() = turn);
}

/// Runs `f`, a wait on others that needs no database, with no turn, so more events of the server
/// come in meanwhile. The work goes on when it has a turn again.
pub(crate) async fn off_turn<F: std::future::Future>(f: F) -> F::Output {
    let turn = HELD.try_with(|h| h.lock().unwrap().take()).ok().flatten();
    let turns = turn.map(|t| t.semaphore().clone());
    let out = f.await;
    if let Some(turns) = turns {
        hold(turns.acquire_owned().await.ok());
    }
    out
}

/// Waits for a turn of the event's server; None for an event that takes no turn.
async fn turn(ev: &Event) -> Option<tokio::sync::OwnedSemaphorePermit> {
    if matches!(
        ev,
        Event::GuildAuditLogEntryCreate(_) | Event::InteractionCreate(_)
    ) {
        return None;
    }
    turn_in(ev.guild_id()?.get()).await
}

/// Waits for a turn of this server.
pub(crate) async fn turn_in(guild: u64) -> Option<tokio::sync::OwnedSemaphorePermit> {
    let s = {
        let mut m = TURNS.lock().unwrap_or_else(|e| e.into_inner());
        let m = m.get_or_insert_with(std::collections::HashMap::new);
        // Servers with no event waiting or running go first.
        if m.len() > 10_000 {
            m.retain(|_, s| Arc::strong_count(s) > 1);
        }
        m.entry(guild)
            .or_insert_with(|| Arc::new(tokio::sync::Semaphore::new(SERVER_TURNS)))
            .clone()
    };
    s.acquire_owned().await.ok()
}

async fn run(app: &Arc<App>, ev: &Event, extra: Extra) -> Result<()> {
    // Before any await: each event runs in its own task, so an await here would let a later voice
    // update of the same member (or one after a GuildCreate) take the logger lock first.
    match ev {
        Event::GuildCreate(g) => {
            crate::welcome::seed_voice(app, g);
            if let twilight_model::gateway::payload::incoming::GuildCreate::Available(g) = &**g {
                let me = g.members.iter().find(|m| m.user.id == app.me);
                antinuke::seed_rank(g.id, &g.roles, me.map(|m| &m.roles[..]));
                for c in &g.channels {
                    app.note_category(c.id.get(), c.parent_id.map(|p| p.get()), true);
                }
            }
        }
        // Before any await too: the delete of a channel just moved must see the move, and the
        // audit entry of a create or delete waits for the category noted here (`parent_of`).
        Event::ChannelCreate(c) => {
            app.note_parent(&c.0);
            app.note_category(c.id.get(), c.parent_id.map(|p| p.get()), true)
        }
        Event::ChannelUpdate(c) => {
            app.note_category(c.id.get(), c.parent_id.map(|p| p.get()), false)
        }
        Event::MessageDelete(m) => crate::qr::deleted((m.id.get(), 0)),
        Event::MessageDeleteBulk(m) => m
            .ids
            .iter()
            .for_each(|id| crate::qr::deleted((id.get(), 0))),
        Event::ChannelDelete(c) => {
            app.note_parent(&c.0);
            crate::qr::deleted((0, c.id.get()))
        }
        Event::ThreadDelete(t) => crate::qr::deleted((0, t.id.get())),
        Event::MemberUpdate(m) => {
            let (g, u) = (m.guild_id.get(), m.user.id.get());
            app.forget_level(g, u);
            // A raid trigger fetches this member again: they may have left since.
            for raids in [&app.raids, &app.missed_raids] {
                if let Some(d) = raids.lock().unwrap().get_mut(&g) {
                    d.changed(u);
                }
            }
        }
        Event::MemberRemove(m) => {
            app.forget_level(m.guild_id.get(), m.user.id.get());
            // A rejoin is a new membership: it must not skip the verification gate.
            crate::verify::given::forget_member(m.guild_id, m.user.id);
        }
        _ => {}
    }
    // A voice member's channel before this event, read as the update is recorded.
    let voice = match ev {
        Event::VoiceStateUpdate(v) => v.0.guild_id.map(|g| {
            let old = app
                .logger
                .lock()
                .unwrap()
                .voice_update(g, v.0.user_id, v.0.channel_id);
            (v.0.user_id, (old, v.0.channel_id))
        }),
        _ => None,
    };
    let voice_old = voice.and_then(|v| v.1 .0);
    hold(turn(ev).await);
    if let Some(guild) = guild_of(ev) {
        // A failed config read skips only the logs, never the protection below.
        match app.cfg(guild).await {
            Ok(cfg) => {
                let thread = ignored_thread(app, Id::new(guild), &cfg.logging, ev).await;
                let log_cfg = match thread {
                    Some(t) => {
                        let mut c = cfg.logging.clone();
                        c.ignored_channels.insert(t);
                        Cow::Owned(c)
                    }
                    None => Cow::Borrowed(&cfg.logging),
                };
                // Messages that Brim deleted together show as deletes, not as a purge.
                let own = match ev {
                    Event::MessageDeleteBulk(m) if app.deletes.ours(&m.ids) => Some(m),
                    _ => None,
                };
                let mut msgs = {
                    let mut logger = app.logger.lock().unwrap();
                    match voice {
                        _ if own.is_some() => own.map_or(vec![], |m| {
                            let now = Instant::now();
                            let (guild, ids) = (Id::new(guild), &m.ids);
                            logger.own_deletes(guild, &log_cfg, m.channel_id, ids, now)
                        }),
                        Some((user, moved)) => logger.handle_voice(
                            Id::new(guild),
                            &cfg.logging,
                            user,
                            moved,
                            Instant::now(),
                        ),
                        None => logger.handle(Id::new(guild), &log_cfg, ev, Instant::now()),
                    }
                };
                // Brim's own temporary voice channels: no create or delete log.
                let own_channel = match ev {
                    Event::ChannelCreate(c) => Some(c.id),
                    Event::ChannelDelete(c) => Some(c.id),
                    _ => None,
                };
                if own_channel.is_some_and(|c| crate::temp_voice::is_own(c.get())) {
                    msgs.clear();
                }
                if let (Event::MessageDeleteBulk(m), None) = (ev, own) {
                    let mod_log = cfg.logging.target(LogKind::ModCommand, None);
                    let ids: Vec<u64> = m.ids.iter().map(|i| i.get()).collect();
                    crate::purge::on_bulk(&ids, &mut msgs, mod_log);
                }
                // Log posts wait on the log channel's rate limit, so they must not hold back
                // raid detection, anti-nuke or automod.
                // One task per event, as the events themselves: no order between events either
                // way. One sender for every server would make one raid's log channel delay the
                // logs of all servers.
                if !msgs.is_empty() {
                    let app = app.clone();
                    let send = async move {
                        for m in msgs {
                            if let Err(e) = send_entry(&app, &m).await {
                                tracing::warn!(?e, channel = %m.channel_id, "log send failed");
                            }
                        }
                    };
                    spawn_waited(tracing::Instrument::in_current_span(send));
                }
            }
            Err(e) => tracing::warn!(?e, "config read failed, the logs of this event are skipped"),
        }
    }
    // Someone whose data was deleted is back: what blocks them gets their ID again before any
    // check reads it (`persondata::return_person`).
    let back = match ev {
        Event::MemberAdd(m) => Some(m.user.id),
        Event::BanAdd(b) => Some(b.user.id),
        Event::BanRemove(b) => Some(b.user.id),
        Event::InteractionCreate(i) => i.author_id(),
        _ => None,
    };
    if let Some(u) = back {
        if let Err(e) = brim_core::persondata::return_person(&app.pool, u.get() as i64).await {
            tracing::warn!(
                ?e,
                "giving a returning person their kept entries back failed"
            );
        }
    }
    match ev {
        // Webhook and app posts count as bots but still reach automod (never commands).
        Event::MessageCreate(m)
            if !m.author.bot || m.webhook_id.is_some() || m.interaction_metadata.is_some() =>
        {
            if crate::catch::on_message(app, m).await? {
                return Ok(());
            }
            if let (false, None) = (m.author.bot, m.guild_id) {
                // A member who answers a form in DMs: the DM is the answer, not a ticket.
                if crate::forms_dm::on_dm(app, m).await? {
                    return Ok(());
                }
                return tickets::on_dm(app, m).await;
            }
            // Auto Mod runs next to the command, not after it: a command's lookups and replies
            // must not hold back Auto Mod's judgement of the same message.
            let mut cmd_run = None;
            if let (false, Some(gid)) = (m.author.bot, m.guild_id) {
                // A failed reply or lookup here must not skip automod below.
                let cmd = async move {
                    let cfg = app.cfg(gid.get()).await?;
                    let rest = m.content.strip_prefix(&cfg.misc.prefix);
                    let rest = rest.filter(|r| !r.is_empty());
                    // The server's own settings for the command: a server alias becomes its
                    // command, and a command that is off, narrowed or cooling down stops here.
                    let gate = crate::cmdcfg::prefix(app, m, gid, &cfg, rest).await?;
                    let Some((rest, settings)) = gate else {
                        return Ok(());
                    };
                    let rest = rest.as_deref();
                    // Reply helpers find the command's frame by this word (Bot messages page).
                    let word = rest.and_then(|r| r.split_whitespace().next()).unwrap_or("");
                    let run = async {
                        if tickets::on_message(app, m, gid, rest).await? {
                            // Relayed or a ticket command; automod still sees it below.
                        } else if let Some(rest) = rest {
                            // An ignored command still goes through automod below.
                            if !commands::ignored(app, m, gid, rest).await?
                                && !crate::general::try_run(app, m, rest).await?
                                && !crate::settings::try_run(app, m, rest).await?
                            {
                                if let Some(parsed) = prefix::parse(rest) {
                                    commands::run(app, m, parsed).await?;
                                }
                            }
                        }
                        anyhow::Ok(())
                    };
                    let framed = crate::reply::WORD.scope((word.to_lowercase(), gid), run);
                    let r = crate::cmdcfg::RUN.scope(settings, framed).await;
                    crate::cmdcfg::done(app, m, settings).await;
                    r
                };
                cmd_run = Some(cmd);
            }
            let cmd = async {
                if let Some(cmd) = cmd_run {
                    if let Err(e) = cmd.await {
                        tracing::warn!(?e, "ticket relay or command failed; automod still runs");
                    }
                }
            };
            // Boxed: both run at once, so their states would add up in this frame.
            let ((), automod) = tokio::join!(
                Box::pin(cmd),
                Box::pin(automod::on_message(app, m, extra.spammer))
            );
            automod?;
            // After automod: a message it removed, or a member it punished, gets no answer.
            if let Some(gid) = m.guild_id {
                if let Err(e) = crate::msgrules::on_message(app, m, gid).await {
                    tracing::warn!(?e, "message rules: counting or a trigger failed");
                }
            }
        }
        // Another bot's post: the scam and bad-site checks, then it only moves stickies down
        // ("Also after other bots").
        Event::MessageCreate(m) if m.guild_id.is_some() => {
            // A failed check does not stop the sticky move after it.
            if let Err(e) = automod::on_bot_message(app, m).await {
                tracing::warn!(?e, "auto mod: another bot's post was not checked");
            }
            if let Err(e) = crate::msgrules::on_message(app, m, m.guild_id.unwrap()).await {
                tracing::warn!(?e, "message rules: a sticky wait failed");
            }
        }
        // A webhook or app can change its text or files without edited_timestamp (a deferred fill,
        // a button update): new text or files are filtered (unseen files scanned and QR-read),
        // the same ones never twice.
        Event::MessageUpdate(m) if app_post(app, &m.0) => {
            if automod::new_text(&m.0) {
                automod::on_edit(app, &m.0).await?;
            } else if !m.embeds.is_empty() {
                scan_preview(app, &m.0).await?;
            }
        }
        // Another bot edits its post: new text gets the scam and bad-site checks again, so a
        // harmless post cannot turn into a scam link later.
        Event::MessageUpdate(m)
            if m.author.bot && m.author.id != app.me && m.guild_id.is_some() =>
        {
            if automod::new_text(&m.0) {
                automod::on_bot_message(app, &m.0).await?;
            }
        }
        // Discord also sends updates for link previews; only real edits are checked again.
        Event::MessageUpdate(m) if m.edited_timestamp.is_some() && !m.author.bot => {
            automod::on_edit(app, &m.0).await?;
        }
        // A link preview or GIF arrived after the post: only the image scan looks at it.
        Event::MessageUpdate(m)
            if m.edited_timestamp.is_none() && !m.embeds.is_empty() && !m.author.bot =>
        {
            scan_preview(app, &m.0).await?;
        }
        Event::RoleCreate(r) => app.invalidate_guild(r.guild_id),
        Event::RoleUpdate(r) => {
            let was = extra.was.or_else(|| app.last_read(r.guild_id));
            let old = was.as_ref().and_then(|i| i.role_perms.get(&r.role.id));
            let same = old == Some(&r.role.permissions.bits());
            antinuke::role_moved(app, r.guild_id, was);
            app.invalidate_object(r.guild_id, r.role.id.get());
            app.log_public
                .lock()
                .unwrap()
                .retain(|(g, _), _| *g != r.guild_id);
            verify::panel::role_changed(app, r.guild_id, r.role.id, same).await?;
        }
        Event::RoleDelete(r) => {
            crate::channel_push::deleted(r.guild_id.get(), r.role_id.get());
            app.invalidate_guild(r.guild_id);
            verify::panel::changed(app, r.guild_id).await?;
        }
        Event::ChannelCreate(c) => {
            c.guild_id.into_iter().for_each(|g| app.invalidate_guild(g));
            if let Err(e) = crate::setup::enforce_quarantine(app, c, true).await {
                tracing::warn!(?e, channel = %c.id, "quarantine overwrite failed");
            }
        }
        Event::ChannelUpdate(c) => {
            if let Some(g) = c.guild_id {
                app.log_public.lock().unwrap().remove(&(g, c.id));
            }
            c.guild_id
                .into_iter()
                .for_each(|g| app.invalidate_object(g, c.id.get()));
            if let Err(e) = crate::setup::enforce_quarantine(app, c, false).await {
                tracing::warn!(?e, channel = %c.id, "quarantine overwrite failed");
            }
            if let Err(e) = verify::panel::channel_changed(app, c).await {
                tracing::warn!(?e, channel = %c.id, "looking who sees the Verify button failed");
            }
            // A slowmode staff change in Discord's own UI while an auto slowmode starts wins.
            if let Some(g) = c.guild_id {
                if let Err(e) = crate::slowmode::channel_updated(app, g.get(), c.id.get()).await {
                    tracing::warn!(?e, channel = %c.id, "checking the auto slowmode failed");
                }
            }
            if let Err(e) = crate::protected::on_channel_update(app, c).await {
                tracing::warn!(?e, channel = %c.id, "locking a log channel failed");
            }
            // A failed move must not skip the temporary channel check below.
            if let Err(e) = crate::catch::keep_top(app, c).await {
                tracing::warn!(?e, channel = %c.id, "keeping the golden channel on top failed");
            }
            if let Err(e) = crate::temp_voice_panel::on_channel_update(app, c).await {
                tracing::warn!(?e, channel = %c.id, "checking a temporary channel's members failed");
            }
        }
        Event::MessageDelete(m) => {
            if let Some(g) = m.guild_id {
                if let Err(e) = verify::panel::on_delete(app, g, m.channel_id, &[m.id]).await {
                    tracing::warn!(?e, "posting a deleted Verify button again failed");
                }
                posts_deleted(app, g, &[m.id.get() as i64]).await?;
            }
        }
        Event::MessageDeleteBulk(m) => {
            if let Some(g) = m.guild_id {
                if let Err(e) = verify::panel::on_delete(app, g, m.channel_id, &m.ids).await {
                    tracing::warn!(?e, "posting a deleted Verify button again failed");
                }
                let ids: Vec<i64> = m.ids.iter().map(|i| i.get() as i64).collect();
                posts_deleted(app, g, &ids).await?;
            }
        }
        Event::ChannelDelete(c) => {
            if let Some(g) = c.guild_id {
                crate::channel_push::deleted(g.get(), c.id.get());
            }
            if let Err(e) = crate::temp_voice::on_delete(app, c.id).await {
                tracing::warn!(?e, channel = %c.id, "forgetting a deleted temporary channel failed");
            }
            // A server channel always has its server; the rows below all belong to one.
            if let Some(g) = c.guild_id {
                let (guild, channel) = (g.get() as i64, c.id.get() as i64);
                if let Err(e) = crate::lockdown::channel_deleted(app, g, c.id.get()).await {
                    tracing::warn!(?e, "ending a deleted channel's lock failed");
                }
                if let Err(e) =
                    brim_core::reaction_roles::forget_channel_picks(&app.pool, guild, channel).await
                {
                    tracing::warn!(?e, "forgetting a deleted channel's reaction picks failed");
                }
                if let Err(e) = crate::msghooks::channel_deleted(app, g, c.id.get()).await {
                    tracing::warn!(?e, "forgetting a deleted channel's message webhook failed");
                }
                if let Err(e) = crate::feeds::channel_deleted(app, c.id.get()).await {
                    tracing::warn!(?e, "marking a deleted channel's feeds failed");
                }
                if let Err(e) =
                    crate::msgrules::channel_deleted(app, g, c.id.get(), c.name.as_deref()).await
                {
                    tracing::warn!(?e, "pausing a deleted channel's message schedules failed");
                }
                if let Err(e) = crate::giveaways::on_channel_delete(app, g, c.id.get()).await {
                    tracing::warn!(?e, "marking a deleted channel's giveaways failed");
                }
                // Logged, not `?`: the log and verification channel remakes below must still run.
                if let Err(e) = tickets::on_channel_delete(app, g, c.id).await {
                    tracing::warn!(?e, "closing a deleted ticket channel's ticket failed");
                }
            }
            if let Err(e) = verify::deleted::on_channel_delete(app, c).await {
                tracing::warn!(?e, "remaking the verification channel failed");
            }
            if let Some(g) = c.guild_id {
                app.invalidate_guild(g);
                let remade = crate::protected::log_channel_deleted(app, &c.0)
                    .await
                    .unwrap_or_else(|e| {
                        tracing::warn!(?e, "remaking a log channel failed");
                        None
                    });
                if remade.as_ref().is_none_or(|r| r.id.is_none()) {
                    // Logged, not `?`: the report below must still run.
                    if let Err(e) = forget_log_channel(app, g, &c.0).await {
                        tracing::warn!(?e, "forgetting a deleted log channel failed");
                    }
                }
                // Last: it waits for the audit entry that names who deleted it.
                if let Some(r) = remade {
                    if let Err(e) =
                        crate::protected::report(app, &c.0, "log channel", &r, true).await
                    {
                        tracing::warn!(?e, "logging who deleted a log channel failed");
                    }
                }
                // Nobody deletes the public ticket channel while it is on (owner decision 11-15).
                if tickets::public::is_public(app, g, c.id).await {
                    let what = "public ticket channel";
                    let r =
                        crate::protected::remake(g, what, tickets::public::ensure(app, g)).await;
                    if let Err(e) = crate::protected::report(app, &c.0, what, &r, false).await {
                        tracing::warn!(?e, "logging who deleted the public ticket channel failed");
                    }
                }
            }
        }
        Event::GuildUpdate(g) => {
            app.invalidate_guild(g.id);
            crate::welcome::save_icon(app, g.id, g.icon.as_ref());
            crate::owner::owner_seen(app, g.id, g.owner_id).await?;
            if let Err(e) = app.sync_unpermittable(g.id).await {
                tracing::warn!(?e, "reading the roles Discord hands out failed");
            }
        }
        Event::GuildCreate(g) => {
            crate::welcome::on_guild_create(app, g).await?;
            if let twilight_model::gateway::payload::incoming::GuildCreate::Available(g) = &**g {
                if let Err(e) = crate::staff_hoist::once(app, g.id, &g.roles).await {
                    tracing::warn!(?e, "the one-time staff role pass failed");
                }
                if let Err(e) = crate::temp_voice::restart(app, g.id).await {
                    tracing::warn!(?e, "the temporary voice channel pass failed");
                }
                if let Err(e) = verify::panel::at_start(app, g.id).await {
                    tracing::warn!(?e, "looking for the Verify button failed");
                }
            }
        }
        Event::AutoModerationRuleCreate(r) => {
            crate::native::rule_changed(r.0.guild_id.get(), r.0.id.get());
            crate::native::rule_seen(&r.0);
        }
        Event::AutoModerationRuleUpdate(r) => {
            crate::native::rule_changed(r.0.guild_id.get(), r.0.id.get());
            crate::native::rule_seen(&r.0);
            crate::automod::on_rule_change(app, &r.0, false).await
        }
        Event::AutoModerationRuleDelete(r) => {
            crate::automod::on_rule_change(app, &r.0, true).await;
            crate::native::rule_deleted(app, &r.0).await?
        }
        Event::GuildDelete(g) => crate::welcome::on_guild_delete(app, g).await?,
        Event::Ready(r) => crate::welcome::on_ready(app, r).await?,
        Event::MemberUpdate(m) if m.user.id == app.me => {
            app.invalidate_guild(m.guild_id);
            verify::panel::changed(app, m.guild_id).await?;
        }
        Event::MemberUpdate(m) => {
            if let Err(e) = antinuke::enforce_permits(app, m).await {
                tracing::warn!(?e, "enforcing permits failed");
            }
            if let Err(e) = crate::permit_sync::on_member_update(app, m).await {
                tracing::warn!(?e, "taking unlisted permit roles failed");
            }
            if let Err(e) = crate::timeout_roles::on_member_update(app, m).await {
                tracing::warn!(?e, "removing main roles on timeout failed");
            }
            if let Err(e) = crate::timeout_end::on_member_update(app, m).await {
                tracing::warn!(?e, "queueing the timeout end log failed");
            }
            if let Err(e) = crate::profile_log::on_member_update(app, m).await {
                tracing::warn!(?e, "the avatar and name change log failed");
            }
            if let Err(e) = verify::limit::on_member_update(app, m).await {
                tracing::warn!(?e, "pausing the verification time limit failed");
            }
            if let Err(e) = crate::sticky::on_member_update(app, m).await {
                tracing::warn!(?e, "saving sticky roles failed");
            }
            if let Err(e) = crate::giveaways::on_member_update(app, m).await {
                tracing::warn!(?e, "checking giveaway entries after a role change failed");
            }
            crate::reaction_roles::on_member_roles(
                app, m.guild_id, m.user.id, m.user.bot, &m.roles,
            )
            .await;
            if !crate::joingate::on_member_update(app, m).await? {
                let (user, nick) = (&m.user, m.nick.as_deref());
                let r = crate::dehoist::check(app, m.guild_id, user, nick, &m.roles).await;
                if let Err(e) = r {
                    tracing::warn!(?e, "auto-dehoist failed");
                }
            }
        }
        Event::MemberAdd(m) => {
            crate::permit_sync::forget_left(m.guild_id, m.user.id);
            // The Join Gate and raid detection first: in a raid every call and write before them
            // delays the lock and the punishments. The rest runs after, also when it fails.
            let gate = crate::joingate::on_join(app, m, extra.spammer, None).await;
            let gid = m.guild_id.get() as i64;
            if let Err(e) = brim_core::stats::member_moved(&app.pool, gid, true).await {
                tracing::warn!(?e, "counting a member join failed");
            }
            if let Err(e) = crate::profile_log::on_join(app, m.guild_id, &m.user).await {
                tracing::warn!(?e, "storing a joiner's name and avatar failed");
            }
            crate::reaction_roles::on_member_roles(
                app, m.guild_id, m.user.id, m.user.bot, &m.roles,
            )
            .await;
            gate?
        }
        Event::MemberRemove(m) => {
            let gid = m.guild_id.get() as i64;
            if let Err(e) = brim_core::stats::member_moved(&app.pool, gid, false).await {
                tracing::warn!(?e, "counting a member leave failed");
            }
            if let Err(e) =
                crate::permit_sync::on_leave(app, m.guild_id, m.user.id, m.user.bot).await
            {
                tracing::warn!(?e, "removing a leaver from the permits failed");
            }
            if let Err(e) = crate::profile_log::on_leave(app, m.guild_id, m.user.id).await {
                tracing::warn!(?e, "removing a leaver's stored name and avatar failed");
            }
            if let Err(e) = crate::giveaways::on_member_remove(app, m.guild_id, m.user.id).await {
                tracing::warn!(?e, "removing a leaver's giveaway entries failed");
            }
            if let Err(e) = crate::reaction_roles::on_leave(app, m.guild_id, m.user.id).await {
                tracing::warn!(?e, "removing a leaver's reaction role picks failed");
            }
            // It reads whether they still waited for verification, which `verify::on_leave` ends.
            crate::greetings::on_leave(app, m.guild_id, &m.user).await;
            verify::on_leave(app, m.guild_id.get(), m.user.id.get()).await;
            if let Err(e) = crate::timeout_roles::on_leave(app, m.guild_id, m.user.id).await {
                tracing::warn!(?e, "saving a leaver's main roles failed");
            }
            crate::sticky::on_leave(app, m.guild_id, m.user.id).await?
        }
        Event::BanRemove(b) => {
            let (g, u) = (b.guild_id.get(), b.user.id.get());
            verify::on_unban(app, g, u).await;
            // Whoever did it: what Brim gave up on for this ban is done.
            brim_core::job_words::unbanned(&app.pool, g as i64, u as i64).await?
        }
        Event::BanAdd(b) => {
            verify::on_ban(app, b.guild_id.get(), b.user.id.get()).await;
            crate::invite_cmds::revoke_links(app, b.guild_id, b.user.id).await;
            crate::sticky::on_ban(app, b.guild_id, b.user.id).await?
        }
        Event::InteractionCreate(i) => {
            if !verify::handle(app, &i.0).await?
                && !tickets::handle(app, &i.0).await?
                && !confirm::handle_confirm(app, &i.0).await?
                && !reports::handle(app, &i.0).await?
                && !crate::appeals::handle(app, &i.0).await?
                && !crate::settings::handle(app, &i.0).await?
                && !crate::whitelist::handle(app, &i.0).await?
                && !crate::raiders::handle(app, &i.0).await?
                && !crate::nsfw::handle(app, &i.0).await?
                && !crate::msgmenu::handle(app, &i.0).await?
                && !crate::undo::handle(app, &i.0).await?
                && !crate::giveaways::handle(app, &i.0).await?
                && !crate::forms::handle(app, &i.0).await?
                && !crate::forms_dm::handle(app, &i.0).await?
                && !crate::reaction_roles::handle(app, &i.0).await?
                && !crate::temp_voice_panel::handle(app, &i.0).await?
            {
                slash::handle(app, &i.0).await?
            }
        }
        Event::GuildAuditLogEntryCreate(e) => {
            // Before anything slow: a grant handled in parallel must not use the old gate.
            verify::given::audit_changed(app, &e.0);
            // The catch-up after a reconnect may have handled this entry already.
            let g = e.0.guild_id.map(|g| g.get());
            let inflight = g.and_then(|g| crate::audit_catchup::saw_audit(app, g, e.0.id.get()));
            if g.is_some() && inflight.is_none() {
                return Ok(());
            }
            let r = on_audit_entry(app, &e.0, false).await;
            if let Some(g) = g {
                crate::audit_catchup::handled_audit(app, g, &e.0).await;
            }
            drop(inflight);
            r?
        }
        // Voice raid first: the anti-nuke recheck can wait out its fetch gap.
        Event::VoiceStateUpdate(v) => {
            if let Err(e) = crate::voice_raid::on_voice(app, &v.0, voice_old).await {
                tracing::warn!(?e, "voice raid check failed");
            }
            if let Err(e) = crate::temp_voice::on_voice(app, &v.0, voice_old).await {
                tracing::warn!(?e, "temporary voice channel update failed");
            }
            crate::voice_nuke::on_voice(app, &v.0, voice_old).await
        }
        Event::AutoModerationActionExecution(e) => crate::native::on_native_hit(app, e).await?,
        Event::ReactionAdd(r) => {
            if let Err(e) = crate::giveaways::on_reaction(app, r).await {
                tracing::warn!(?e, "a giveaway reaction entry failed");
            }
            if let Err(e) = crate::reaction_roles::on_reaction_add(app, r).await {
                tracing::warn!(?e, "a reaction role pick failed");
            }
            crate::activity::on_reaction(app, r).await?
        }
        Event::ReactionRemove(r) => {
            if let Err(e) = crate::giveaways::on_reaction_remove(app, r).await {
                tracing::warn!(?e, "taking a giveaway entry back failed");
            }
            if let Err(e) = crate::reaction_roles::on_reaction_remove(app, r).await {
                tracing::warn!(?e, "taking a reaction role back failed");
            }
        }
        Event::ThreadCreate(t) => crate::activity::on_thread(app, &t.0).await?,
        Event::ThreadUpdate(t) => crate::activity::on_thread_update(app, &t.0).await?,
        Event::ThreadListSync(s) => s
            .threads
            .iter()
            .filter_map(|t| Some((t.id, t.parent_id?)))
            .for_each(|(t, p)| app.note_thread(t, p)),
        _ => {}
    }
    Ok(())
}

/// A webhook's or another app's message (not Brim's own).
fn app_post(app: &App, m: &twilight_model::channel::Message) -> bool {
    m.author.id != app.me && automod::app_message(m)
}

/// Only the image scan reads a preview update.
async fn scan_preview(app: &App, m: &twilight_model::channel::Message) -> Result<()> {
    if let Some(gid) = m.guild_id {
        let am = &app.cfg(gid.get()).await?.automod;
        if am.enabled && am.filters.nsfw_images.enabled {
            app.nsfw.enqueue(m, !automod::files_can_be_new(m), false);
        }
    }
    Ok(())
}

/// Every handler of one audit log entry: live (`replayed` false) and the entries the catch-up
/// read after Brim was away (B8). The caller holds the entry's claim (`audit_catchup::saw_audit`), so
/// each runs once per entry. Anti-nuke first: the verification check can wait for the gateway
/// delete. Only the first error is returned; the other handlers still run.
pub(crate) async fn on_audit_entry(
    app: &App,
    e: &twilight_model::guild::audit_log::AuditLogEntry,
    replayed: bool,
) -> Result<()> {
    let nuke = if replayed {
        antinuke::on_replayed(app, e).await
    } else {
        antinuke::on_audit(app, e).await
    };
    let rule = crate::native::on_rule_audit(app, e).await;
    let allow = crate::raiders::on_unban(app, e).await;
    if let Err(err) = verify::deleted::on_audit(app, e).await {
        tracing::warn!(?err, "verification channel delete check failed");
    }
    if let Err(err) = crate::protected::on_audit(app, e).await {
        tracing::warn!(?err, "reporting deleted log messages failed");
    }
    if let Err(err) = verify::given::on_audit(app, e).await {
        tracing::warn!(
            ?err,
            "taking back a verification role from another bot failed"
        );
    }
    if let Err(err) = crate::msghooks::on_audit(app, e).await {
        tracing::warn!(?err, "recording a deleted Custom messages webhook failed");
    }
    crate::greetings::on_audit(app, e);
    // Stats are a side effect: their failure never stops protection.
    if let Err(err) = crate::modstats::on_audit(app, e).await {
        tracing::warn!(?err, "recording a mod action failed");
    }
    nuke.and(allow).and(rule)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A waiter that stops after its turn came hands the turn on; the channel does not stay busy.
    #[tokio::test]
    async fn a_stopped_waiter_does_not_block_the_log_channel() {
        let posts = LogPosts::default();
        let ch = Id::new(5);
        let embed = || Log::new("Test", 0).build();
        let (tx1, rx1) = tokio::sync::oneshot::channel();
        let (tx2, mut rx2) = tokio::sync::oneshot::channel();
        posts.lock().unwrap().insert(
            ch,
            std::collections::VecDeque::from([(embed(), tx1), (embed(), tx2)]),
        );
        // The first waiter gets its turn, then stops before it posts.
        hand_on(&posts, ch);
        let mut rx1 = rx1;
        rx1.close();
        assert!(matches!(rx1.try_recv(), Ok(Turn::Post)));
        hand_on(&posts, ch);
        assert!(matches!(rx2.try_recv(), Ok(Turn::Post)));
        // Nobody waits: the channel is free.
        hand_on(&posts, ch);
        assert!(posts.lock().unwrap().get(&ch).is_none());
    }

    /// The ignore lists check every actor (author and deleter); a failed read and a security log are sent.
    #[tokio::test]
    async fn ignore_lists_hide_only_ignorable_logs_of_any_ignored_actor() {
        let Some(t) = crate::test_support::T::new(640).await else {
            return;
        };
        let g = t.g(0);
        let cfg = serde_json::json!({"logging": {"ignored_roles": ["77"], "ignored_users": ["8"]}});
        t.server_config(0, t.owner(), cfg).await;
        t.set(|m| {
            m.members.insert((g.get(), 5), vec![77]);
            m.members.insert((g.get(), 6), vec![78]);
        });
        let log = |kind, actor: u64| LogMessage {
            guild: g,
            channel_id: Id::new(1),
            kind,
            embed: Log::new("Role Update", 0).build(),
            link: None,
            file: None,
            actors: vec![Id::new(actor)],
            vars: vec![],
        };
        assert!(actor_ignored(&t.app, &log(LogKind::Role, 5)).await);
        assert!(!actor_ignored(&t.app, &log(LogKind::Role, 6)).await);
        assert!(!actor_ignored(&t.app, &log(LogKind::AntiNuke, 5)).await);
        // A delete by an ignored moderator (second actor) is hidden too.
        let mut deleted = log(LogKind::Message, 6);
        deleted.actors.push(Id::new(8));
        assert!(actor_ignored(&t.app, &deleted).await);
        t.app.log_roles.lock().unwrap().clear();
        t.set(|m| m.fail_member = true);
        assert!(
            !actor_ignored(&t.app, &log(LogKind::Role, 5)).await,
            "fail open"
        );
        t.cleanup().await;
    }

    /// A thread or forum post of an ignored channel is ignored too; other channels are not.
    #[tokio::test]
    async fn threads_of_an_ignored_channel_are_ignored() {
        let Some(t) = crate::test_support::T::new(641).await else {
            return;
        };
        let g = t.g(0);
        t.server_config(0, t.owner(), serde_json::json!({})).await;
        t.app.note_thread(Id::new(40), Id::new(7));
        t.app.note_thread(Id::new(41), Id::new(8));
        let delete = |ch: u64| {
            Event::MessageDelete(
                serde_json::from_value(serde_json::json!({
                    "id": "900", "channel_id": ch.to_string(), "guild_id": g.to_string()
                }))
                .unwrap(),
            )
        };
        let cfg = LogConfig {
            ignored_channels: [Id::new(7)].into(),
            ..Default::default()
        };
        assert_eq!(
            ignored_thread(&t.app, g, &cfg, &delete(40)).await,
            Some(Id::new(40))
        );
        assert_eq!(
            ignored_thread(&t.app, g, &cfg, &delete(41)).await,
            None,
            "another parent"
        );
        assert_eq!(
            ignored_thread(&t.app, g, &cfg, &delete(7)).await,
            None,
            "already listed"
        );
        let none = LogConfig::default();
        assert_eq!(ignored_thread(&t.app, g, &none, &delete(40)).await, None);
        t.cleanup().await;
    }

    /// Every log frame on the Bot Messages page names a real log type, and a saved frame keeps
    /// the log's own parts unless it sets them.
    #[test]
    fn log_frames_lay_over_the_built_log() {
        for (kind, _) in brim_logging::botmsg::LOGS {
            if *kind != "ticket" {
                let k: LogKind = serde_json::from_value(serde_json::json!(kind)).unwrap();
                assert_eq!(log_key(k), format!("log.{kind}"));
            }
        }
        let built = Log::new("Message Deleted", 5)
            .line("Channel", "#a")
            .field("F", "v")
            .footer("code")
            .build();
        let stored = serde_json::json!({"embeds": [{"title": "🗑️ {title}", "description": "{text}\nSee the rules."}]});
        let e = frame_over("log.message", &stored, &built);
        assert_eq!(e.title.as_deref(), Some("🗑️ Message Deleted"));
        assert!(e
            .description
            .as_deref()
            .unwrap()
            .ends_with("#a\nSee the rules."));
        assert_eq!((e.color, e.fields.len()), (Some(5), 1));
        assert_eq!(e.footer.unwrap().text, "code");
        let big = serde_json::json!({"embeds": [{"description": "{text}", "footer": {"text": "x".repeat(2048)}, "fields": [{"name": "n", "value": "y".repeat(1024)}, {"name": "n", "value": "y".repeat(1024)}, {"name": "n", "value": "y".repeat(1024)}, {"name": "n", "value": "y".repeat(1024)}]}]});
        assert_eq!(
            frame_over("log.message", &big, &built),
            built,
            "over 6000 sends as built"
        );
        let long = Log::new("T", 5).text(&"x".repeat(4090)).build();
        let more = serde_json::json!({"embeds": [{"description": "More words here.\n{text}"}]});
        assert_eq!(
            frame_over("log.message", &more, &long),
            long,
            "a cut log sends as built"
        );
        // An edited version without {text} (saved before the save check, or in a second embed)
        // must never drop the log's own lines: the log is sent as built.
        for no_text in [
            serde_json::json!({"embeds": [{"title": "{title}", "description": "Something happened."}]}),
            serde_json::json!({"embeds": [{"description": "Hi"}, {"description": "{text}"}]}),
            serde_json::json!({"embeds": [{"description": "x", "image": {"url": "https://a/{text}"}}]}),
        ] {
            let e = frame_over("log.message", &no_text, &built);
            assert!(
                e.description.as_deref().unwrap().contains("#a"),
                "{no_text}"
            );
        }
        // A type frame lays over the log like its group's frame does.
        let e = frame_over("log.message.message_deleted", &stored, &built);
        assert_eq!(e.title.as_deref(), Some("🗑️ Message Deleted"));
        for k in ["anti_nuke", "panic", "join_raid"] {
            let d = brim_logging::botmsg::find(&format!("log.{k}")).unwrap();
            // Editable, but only with its title and details as plain text (plan section 6).
            assert!(d.security && d.required == ["title", "text"], "{k}");
        }
    }

    /// A log channel id that names another server's channel is refused at send time, even when
    /// that channel is private and was already checked for its own server (security review-17).
    #[tokio::test]
    async fn a_log_never_goes_to_another_servers_channel() {
        let Some(t) = crate::test_support::T::new(992).await else {
            return;
        };
        const CH: u64 = 4242;
        let cfg = serde_json::json!({"logging": {"routes": {"mod_command": CH.to_string()}}});
        t.server_config(0, t.owner(), cfg.clone()).await;
        t.server_config(1, t.owner(), cfg).await;
        let (a, b) = (t.g(0), t.g(1));
        t.set(|m| {
            m.text_channels.insert(CH, (b.get(), false));
        });
        let log = || Log::new("Test", RED).text("x");
        // Its own server first, so the cache holds "private" for the channel.
        send_log(&t.app, b.get(), LogKind::ModCommand, log())
            .await
            .unwrap();
        let e = send_log(&t.app, a.get(), LogKind::ModCommand, log())
            .await
            .unwrap_err();
        assert!(format!("{e:#}").contains("not in this server"), "{e:#}");
        assert_eq!(t.calls(&format!("POST /channels/{CH}/messages")), 1);
        t.cleanup().await;
    }

    /// The edit of a log type wins; a type without one takes its group's edit (an edit from before
    /// the per-type entries); a locked group and a title with no entry stay as built.
    #[tokio::test]
    async fn a_log_type_edit_beats_its_group_edit() {
        let Some(t) = crate::test_support::T::new(993).await else {
            return;
        };
        let g = t.g(0);
        let put = |key: &'static str, title: &'static str| {
            let pool = t.app.pool.clone();
            async move {
                sqlx::query("insert into bot_messages (guild_id, key, message, updated_by) values ($1, $2, $3, 1)")
                    .bind(g.get() as i64)
                    .bind(key)
                    .bind(serde_json::json!({"embeds": [{"title": title, "description": "{text}"}]}))
                    .execute(&pool)
                    .await
                    .unwrap();
            }
        };
        put("log.message", "Group edit").await;
        let built = |t: &str| Log::new(t, 5).line("Channel", "#a").build();
        let title = |e: Embed| e.title.unwrap();
        assert_eq!(
            title(framed(&t.app, g, "log.message", &built("Message Deleted")).await),
            "Group edit"
        );
        put("log.message.message_deleted", "Type edit").await;
        assert_eq!(
            title(framed(&t.app, g, "log.message", &built("Message Deleted")).await),
            "Type edit"
        );
        assert_eq!(
            title(framed(&t.app, g, "log.message", &built("Message Edited")).await),
            "Group edit"
        );
        assert_eq!(
            title(framed(&t.app, g, "log.anti_nuke", &built("Anti Nuke")).await),
            "Anti Nuke"
        );
        // A security log in an ordinary group never takes the group's frame.
        put("log.auto_mod", "Group edit").await;
        assert_eq!(
            title(framed(&t.app, g, "log.auto_mod", &built("NSFW Image Found")).await),
            "Automod: NSFW image found"
        );
        assert_eq!(
            title(framed(&t.app, g, "log.auto_mod", &built("Warn Action")).await),
            "Group edit"
        );
        t.cleanup().await;
    }

    /// A log is sent under its area first ("Voice: Member moved"); a title the server's own edit
    /// wrote stays, and an edit that only frames `{title}` takes the shown one.
    #[tokio::test]
    async fn a_log_title_leads_with_its_area_until_the_server_words_it() {
        let Some(t) = crate::test_support::T::new(994).await else {
            return;
        };
        let g = t.g(0);
        let built = |t: &str| Log::new(t, 5).line("Channel", "#a").build();
        let title = |e: Embed| e.title.unwrap();
        assert_eq!(
            title(framed(&t.app, g, "log.member", &built("Member Move")).await),
            "Voice: Member moved"
        );
        assert_eq!(
            title(framed(&t.app, g, "log.role", &built("Role Create")).await),
            "Role: Created"
        );
        // A frame that keeps `{title}` shows the new title.
        let put = |key: &'static str, title: &'static str| {
            let pool = t.app.pool.clone();
            async move {
                sqlx::query("insert into bot_messages (guild_id, key, message, updated_by) values ($1, $2, $3, 1)")
                    .bind(g.get() as i64)
                    .bind(key)
                    .bind(serde_json::json!({"embeds": [{"title": title, "description": "{text}"}]}))
                    .execute(&pool)
                    .await
                    .unwrap();
            }
        };
        put("log.role.role_create", "{title}").await;
        assert_eq!(
            title(framed(&t.app, g, "log.role", &built("Role Create")).await),
            "Role: Created"
        );
        // The server's own words stay.
        put("log.role.role_delete", "A role is gone").await;
        assert_eq!(
            title(framed(&t.app, g, "log.role", &built("Role Delete")).await),
            "A role is gone"
        );
        t.cleanup().await;
    }
}
