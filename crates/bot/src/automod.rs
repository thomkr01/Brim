//! Message heat -> strikes -> timeouts, mention-triggered lockdown.
use anyhow::{Context, Result};
use brim_automod::{
    filters,
    heat::{heat, Breakdown, HeatCfg, MsgFacts, Post, Whitelist, STRIKE_RANK},
    join::account_created_ms,
    lockdown::LockKind,
    store,
    strike::strike,
};
use brim_core::{
    cases::{self, NewCase},
    sections::{AutomodCfg, FilterAction, FilterCfg, FiltersCfg, WhitelistList},
};
use brim_logging::{
    embed::{channel, clip, duration, ORANGE, RED, YES},
    Log, LogKind,
};
use twilight_model::{
    application::interaction::InteractionType,
    channel::Message,
    gateway::payload::incoming::MessageCreate,
    id::{
        marker::{ChannelMarker, GuildMarker, RoleMarker, UserMarker},
        Id,
    },
};

use crate::{
    app::{App, GuildCfg},
    commands::{self, timeout},
    events::send_log,
    lockdown, reply,
};

#[path = "automod_parts.rs"]
mod parts;
use parts::app_text;
pub(crate) use parts::{attachments, files_can_be_new, Seen};

pub(crate) fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// Which pass over a message this is: what runs and whether it may punish.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Pass {
    /// A new message; `spammer`: Discord flags its author as a likely spammer.
    New { spammer: bool },
    /// An edit, or a user-installed app's reply: only the instant filters.
    Edit,
    /// The image scan found an NSFW image: only that part.
    NsfwImage,
    /// The same from the catch-up sweep of older posts: delete and log only (owner decision Q32).
    SweptImage,
    /// Another installed bot's post: only the scam and bad-site checks, delete and log only, no
    /// heat (owner decision Q29).
    OtherBot,
}

pub async fn on_message(app: &App, m: &MessageCreate, spammer: bool) -> Result<()> {
    if app_message(m) {
        new_text(m);
    }
    match as_app_user(m) {
        Some(m) => check(app, &m, Pass::Edit).await,
        None => check(app, m, Pass::New { spammer }).await,
    }
}

/// Another bot's post (not Brim's, not a webhook or app reply): a taken-over bot can post a scam.
pub async fn on_bot_message(app: &App, m: &Message) -> Result<()> {
    if m.author.id == app.me {
        return Ok(());
    }
    check(app, m, Pass::OtherBot).await
}

/// A reply from an app the member installed on their own account says what the member wants it to,
/// so it gets the instant filters (as on an edit) under the member's name. Server-installed bots stay
/// exempt. A reply to a button click is not the clicker's words: it keeps the app as author and its
/// metadata, so the filters only delete it (see [`clicked`]).
pub(crate) fn as_app_user(m: &Message) -> Option<Message> {
    let meta = m.interaction_metadata.as_deref()?;
    let owners = &meta.authorizing_integration_owners;
    if owners.user.is_none() || owners.guild.is_some() {
        return None;
    }
    Some(if clicked(m) {
        Message {
            member: None,
            webhook_id: None,
            ..m.clone()
        }
    } else {
        Message {
            author: meta.user.clone(),
            member: None,
            webhook_id: None,
            interaction_metadata: None,
            ..m.clone()
        }
    })
}

/// Sent or updated because someone clicked a button or menu: whoever clicked did not write it.
pub(crate) fn clicked(m: &Message) -> bool {
    m.interaction_metadata
        .as_ref()
        .is_some_and(|i| i.kind == InteractionType::MessageComponent)
}

/// Sent by a webhook or an app (the caller leaves out Brim's own).
pub(crate) fn app_message(m: &Message) -> bool {
    m.webhook_id.is_some() || m.application_id.is_some() || m.interaction_metadata.is_some()
}

/// Remembers the text a webhook or app message was filtered on (content and embed text); true when
/// it is new for that message, so an update that changes nothing is not filtered twice.
pub(crate) fn new_text(m: &Message) -> bool {
    use std::hash::BuildHasher;
    static READ: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, u64>>> =
        std::sync::LazyLock::new(Default::default);
    // Random keys per process: a fixed-key hash can be collided offline to pass a bad edit.
    static KEYS: std::sync::LazyLock<std::collections::hash_map::RandomState> =
        std::sync::LazyLock::new(Default::default);
    // A file added with the same text (an image-only fill) counts too: its scan and QR must run.
    let files: Vec<u64> = attachments(m).map(|a| a.id.get()).collect();
    let h = KEYS.hash_one((filter_text(m), app_text(m), files));
    let mut read = READ.lock().unwrap();
    // Past the cap the older half is forgotten; such a message's next update is filtered once more.
    if read.len() >= 20_000 {
        let cut = crate::caps::newer_half(read.keys().copied());
        read.retain(|id, _| *id >= cut);
    }
    read.insert(m.id.get(), h) != Some(h)
}

/// An edit can sneak in a link or word after the message passed, so only those filters run again.
pub async fn on_edit(app: &App, m: &Message) -> Result<()> {
    check(app, as_app_user(m).as_ref().unwrap_or(m), Pass::Edit).await
}

/// The image scan found an NSFW image in `m`: it runs through the filters like an edit that adds only
/// that, so whitelists, the filter's action or the strike system, the delete and the log all apply.
/// `swept`: found by the catch-up sweep, so the post may be up to a day old: deleted and logged,
/// nobody punished (owner decision Q32).
pub async fn on_nsfw_image(app: &App, m: &Message, swept: bool) -> Result<()> {
    let pass = if swept {
        Pass::SweptImage
    } else {
        Pass::NsfwImage
    };
    check(app, m, pass).await
}

/// Heat parts that punish on their own, whatever the heat weights say; the only ones an edit can
/// add. The automod permit and the spam whitelist do not exempt from them (owner decision Q30:
/// immunity covers heat only).
const INSTANT: [&str; 6] = [
    "invites",
    "malicious",
    "nsfw",
    "nsfw_image",
    "links_blacklist",
    "blacklisted_words",
];

async fn check(app: &App, m: &Message, pass: Pass) -> Result<()> {
    let (mut slow, mut lock) = (None, None);
    let r = check_message(app, m, pass, (&mut slow, &mut lock)).await;
    // After the punishment: a slowmode start or a lockdown (many Discord calls) must not hold it back.
    if let (Some(gid), Some(kind)) = (m.guild_id, lock) {
        mention_lock(app, gid, m.author.id, kind).await;
    }
    if let (Some(gid), Some(cfg)) = (m.guild_id, slow) {
        crate::slowmode::start(app, gid, m.channel_id, &cfg).await;
    }
    r
}

/// The mention spam lockdown.
async fn mention_lock(app: &App, gid: Id<GuildMarker>, user: Id<UserMarker>, kind: LockKind) {
    let why = Some((user.get().to_string(), "Mention spam".into()));
    let cause = "automod".into();
    auto_lock(app, gid, AutoLock { kind, cause, why }).await;
}

/// A lock that a rule makes by itself, not staff.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct AutoLock {
    #[serde(rename = "lock")]
    pub kind: LockKind,
    /// The cause in the stats.
    pub cause: String,
    /// The member's id and the reason, for the log. None: no log of its own.
    pub why: Option<(String, String)>,
}

/// The job that makes an [`AutoLock`] when Discord did not answer at the first try.
pub(crate) const LOCK_JOB: &str = "auto_lock";
/// When it runs first.
const LOCK_AGAIN: i64 = 10;

/// Locks the server now, or leaves it to [`LOCK_JOB`]. A failure is only logged.
pub(crate) async fn auto_lock(app: &App, gid: Id<GuildMarker>, lock: AutoLock) {
    let Err(e) = auto_lock_now(app, gid, &lock, None).await else {
        return;
    };
    tracing::warn!(?e, "an automatic lockdown failed, its job tries again");
    // One job per lock: each message of the spam asks for it again.
    let queued = sqlx::query(
        "INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at)
         SELECT $1, $2, $3, now() + make_interval(secs => $4)
         WHERE NOT EXISTS (SELECT 1 FROM scheduled_jobs
                           WHERE guild_id = $1 AND kind = $2 AND payload->'lock' = $3->'lock')",
    )
    .bind(gid.get() as i64)
    .bind(LOCK_JOB)
    .bind(sqlx::types::Json(&lock))
    .bind(LOCK_AGAIN as f64)
    .execute(&app.pool)
    .await;
    if let Err(e) = queued {
        tracing::warn!(?e, "queueing the next try of an automatic lockdown failed");
    }
}

/// Runs [`LOCK_JOB`]. The scheduler tries it again when Discord still does not answer.
pub(crate) async fn auto_lock_job(
    app: &App,
    gid: Id<GuildMarker>,
    job: &brim_core::jobs::Job,
) -> Result<()> {
    let lock: AutoLock =
        serde_json::from_value(job.payload.clone()).context("bad auto_lock payload")?;
    auto_lock_now(app, gid, &lock, Some(job.id)).await
}

async fn auto_lock_now(
    app: &App,
    gid: Id<GuildMarker>,
    lock: &AutoLock,
    job: Option<i64>,
) -> Result<()> {
    let cause = match lock.cause.as_str() {
        "discord_automod" => "discord_automod",
        _ => "automod",
    };
    let who = match job {
        Some(id) => lockdown::For::Job(id, cause),
        None => lockdown::For::Asked(cause),
    };
    if !lockdown::lock_job(app, gid, lock.kind.clone(), None, who).await? {
        return Ok(());
    }
    if let Some((member, reason)) = &lock.why {
        let whole = !lockdown::is_cut(app, gid, &lock.kind)
            .await
            .unwrap_or(false);
        let log = locked_log(member.parse().unwrap_or_default(), reason, whole);
        if let Err(e) = send_log(app, gid.get(), LogKind::Panic, log).await {
            tracing::warn!(?e, "lockdown log failed");
        }
    }
    Ok(())
}

/// Staff unlocked `which` (or everything): a lock of that part that a rule or a raid still waits to
/// make is not made.
pub(crate) async fn forget_waiting_locks(
    app: &App,
    gid: Id<GuildMarker>,
    which: Option<&LockKind>,
) -> Result<()> {
    let waits: Vec<(i64, serde_json::Value)> = sqlx::query_as(
        "SELECT id, payload->'lock' FROM scheduled_jobs WHERE guild_id = $1 AND kind = ANY($2)",
    )
    .bind(gid.get() as i64)
    .bind([LOCK_JOB, crate::joingate::RAID_LOCK])
    .fetch_all(&app.pool)
    .await?;
    let ended = |lock: serde_json::Value| {
        let kind = serde_json::from_value::<LockKind>(lock);
        which.is_none_or(|w| kind.is_ok_and(|k| k.overlaps(w)))
    };
    let ids: Vec<i64> = waits
        .into_iter()
        .filter_map(|(id, lock)| ended(lock).then_some(id))
        .collect();
    if !ids.is_empty() {
        sqlx::query("DELETE FROM scheduled_jobs WHERE id = ANY($1)")
            .bind(ids)
            .execute(&app.pool)
            .await?;
    }
    Ok(())
}

/// `slow` gets the auto slowmode settings when this message tripped one, `lock` the lock kind
/// when it tripped the mention spam lockdown.
async fn check_message(
    app: &App,
    m: &Message,
    pass: Pass,
    (slow, lock_kind): (
        &mut Option<brim_automod::heat::AutoSlowmodeCfg>,
        &mut Option<LockKind>,
    ),
) -> Result<()> {
    let Some(gid) = m.guild_id else { return Ok(()) };
    let cfg = app.cfg(gid.get()).await?;
    let am = &cfg.automod;
    let nsfw_image = matches!(pass, Pass::NsfwImage | Pass::SweptImage);
    let other_bot = pass == Pass::OtherBot;
    // Heat panic's raiders are held even with automod off, also when a server app posts for them.
    // Not for a button click's message: a held raider clicking a shared panel must not delete it.
    let poster = m
        .interaction_metadata
        .as_ref()
        .filter(|_| !clicked(m))
        .map_or(m.author.id, |i| i.user.id);
    if !other_bot && crate::panic::is_raider(app, gid, poster) {
        crate::deletes::delete(app, gid, m.channel_id, m.id).await;
        let secs = am.strike.strike_timeout_ms / 1000;
        let call = timeout(app, gid, poster, secs, "Automod");
        let kind = brim_automod::join::Action::Timeout(0);
        return crate::discord_health::counted(app, gid.get(), kind, call).await;
    }
    if !am.enabled {
        return Ok(());
    }
    note_test_mode(app, gid, am.test_mode);
    // With Monitor Webhooks off a webhook gets no heat, but the instant filters still run and
    // delete (owner decision Q28).
    let quiet_hook = m.webhook_id.is_some() && !am.monitor_webhooks;
    let edit = !matches!(pass, Pass::New { .. }) || quiet_hook;
    // A feed post or custom message Brim itself sent (by message id, never by webhook: its token can
    // be copied) is skipped like the bot's own posts, also when Discord adds a link preview to it.
    // Its edits are checked like any webhook edit.
    if let Some(hook) = m.webhook_id {
        let sent = matches!(pass, Pass::New { .. })
            || (pass == Pass::Edit && m.edited_timestamp.is_none());
        let (ch, id) = (m.channel_id.get(), m.id.get());
        if sent
            && (crate::feeds::sent_by_us(ch, id).await
                || brim_core::msgsend::msghook::sent_by_us(
                    &app.pool,
                    gid.get(),
                    ch,
                    hook.get(),
                    id,
                )
                .await)
        {
            return Ok(());
        }
    }
    // A user-installed app's reply runs as an edit (instant filters only), but its files are new.
    let new_files = !nsfw_image && files_can_be_new(m);
    if !nsfw_image && !other_bot && am.filters.nsfw_images.enabled {
        app.nsfw.enqueue(m, !new_files, false);
    }
    // Server-installed apps' replies are not spam (user-installed ones were rewritten above); the
    // image scan above only logs theirs. A user-installed app's click reply kept its metadata.
    let click = clicked(m);
    if m.interaction_metadata.is_some() && !(click && as_app_user(m).is_some()) {
        return Ok(());
    }
    let wl = &cfg.whitelist;
    // In a thread or forum post the whitelists of its parent channel apply.
    let (parent, category) = app
        .channel_scope(gid, m.channel_id)
        .await
        .unwrap_or((m.channel_id, None));
    let listed = |l: &WhitelistList| l.covers(m.author.id, parent, category, m.webhook_id);
    let partner = wl.partner_channels.contains(&parent);
    let now = now_ms();
    let text = filter_text(m);
    let content = text.as_str();
    // Embed and button text only reach the link and word filters: their length or caps are no spam.
    let linked = [content, &app_text(m)].join("\n");
    let f = &am.filters;
    let hosts = filters::hosts(&linked);
    // Every filter that reads where a short link points. One that cannot be read holds the
    // message (deleted and logged below), so a spammer gains nothing by making lookups fail.
    let unrolled = if f.nsfw_crawl_shorteners
        || f.invites.enabled
        || f.bad_sites.enabled
        || f.nsfw_links.enabled
        || f.scam_links.enabled
        || f.links.enabled
    {
        app.sites.unroll(&linked).await
    } else {
        Default::default()
    };
    // The text with where its short links point, for the checks that read the whole link.
    let landed = [linked.as_str(), &unrolled.urls.join("\n")].join("\n");
    let mut checked = hosts.clone();
    checked.extend(filters::hosts(&unrolled.urls.join("\n")));
    let bad_site = f.bad_sites.enabled && app.sites.phishing(&checked);
    let (upper_chars, lower_chars) = filters::case_counts(content);
    let images = attachments(m)
        .filter(|a| {
            a.content_type
                .as_deref()
                .is_some_and(|t| t.starts_with("image/"))
        })
        .count();
    // Edits cannot add attachments, so images are only read once. (login or bad site, scam words)
    let (qr_hard, qr_words) =
        if new_files && !other_bot && images > 0 && (f.scam_links.enabled || f.bad_sites.enabled) {
            let qr = crate::qr::texts(app, (m.id.get(), m.channel_id.get()), attachments(m)).await;
            (
                filters::is_discord_login(&qr)
                    || f.bad_sites.enabled && app.sites.phishing(&filters::hosts(&qr)),
                f.scam_links.enabled && filters::is_nitro_steam_scam(&qr),
            )
        } else {
            (false, false)
        };
    let invites = if f.invites.enabled {
        filters::invites(&landed)
    } else {
        vec![]
    };
    // NSFW links are allowed where Discord allows NSFW: in age-restricted channels, as NSFW
    // images are (owner decisions Q28 and Q31).
    let nsfw_link = f.nsfw_links.enabled
        && app.sites.nsfw(&checked)
        && !app
            .guild_info(gid)
            .await
            .is_ok_and(|g| g.nsfw.contains(&parent));
    let mut facts = MsgFacts {
        content,
        emojis: count_emojis(content),
        user_mentions: pinged_users(m),
        everyone_mentions: usize::from(m.mention_everyone),
        role_mentions: m.mention_roles.len(),
        images,
        files: attachments(m).count() - images,
        embeds: m.embeds.len(),
        links: filters::hosts(content).len(),
        stickers: m.sticker_items.len(),
        channel_inactive: !edit
            && app
                .channels
                .lock()
                .unwrap()
                // A thread or forum post counts its parent's activity: a new post in a busy
                // forum is no quiet channel.
                .entry(parent.get())
                .or_default()
                .on_message(now, f.inactive_messages, f.inactive_hours),
        invite_link: !invites.is_empty() && !own_invites(app, gid, &invites).await,
        malicious_link: bad_site
            || qr_hard
            || qr_words
            || f.scam_links.enabled && filters::is_nitro_steam_scam(&landed),
        nsfw_link,
        nsfw_image: nsfw_image && f.nsfw_images.enabled,
        blacklisted_link: f.links.enabled
            && filters::any_on_domains(&checked, &f.blacklisted_domains),
        blacklisted_words: if f.words.filter.enabled {
            // A message that reached the bot was not blocked by Discord's rule (webhooks, apps,
            // forwards, polls, exempt members, a tampered rule): every word counts here.
            word_count(f, &linked)
        } else {
            0
        },
        zalgo: filters::is_zalgo(content),
        upper_chars,
        lower_chars,
        from_webhook: m.webhook_id.is_some(),
        // Hidden factor: no avatar, Discord's spammer flag, younger than the join gate's minimum
        // age, or an appeal accepted in the last 7 days.
        suspicious_account: m.author.avatar.is_none()
            || pass == (Pass::New { spammer: true })
            || now - account_created_ms(m.author.id.get()) < cfg.joingate.min_age_ms()
            || crate::appeals::recently_accepted(gid, m.author.id),
        whitelist: Whitelist {
            spam: partner || listed(&wl.spam),
            mention_spam: listed(&wl.mentions),
            advertising: partner || listed(&wl.invites),
            everyone: partner || listed(&wl.everyone),
        },
    };
    // Read once, from the message's own roles: no member fetch per message in a raid. Unread:
    // the message is still deleted, only the punishment waits.
    let (level, unread) = match author_level(app, gid, m).await {
        Ok(l) => (Some(l), None),
        Err(e) => (None, Some(e)),
    };
    let flagged = |flag: &str| level.as_ref().is_some_and(|l| l.whitelisted(flag));
    if facts.blacklisted_words > 0 && flagged("words") {
        facts.blacklisted_words = 0;
    }
    if facts.blacklisted_link && flagged("links") {
        facts.blacklisted_link = false;
    }
    // Mentions added by an edit ping nobody.
    let pings = if edit {
        0
    } else {
        facts.user_mentions + facts.everyone_mentions + facts.role_mentions
    };
    // Capped per member only where the mentions filter punishes one member's mass mention.
    let punished = am.anti_spam && f.mentions.enabled && !listed(&wl.mentions);
    let lock = &am.auto_lockdown;
    // Whitelisted pings never count towards the mention lockdown.
    let w = facts.whitelist;
    let lock_pings = if edit {
        0
    } else {
        usize::from(!w.mention_spam) * (facts.user_mentions + facts.role_mentions)
            + usize::from(!w.everyone) * facts.everyone_mentions
    };
    let mention_lock = lock.enabled
        && lock.mentions
        && lock_pings > 0
        && !flagged("automod")
        && app
            .mentions
            .lock()
            .unwrap()
            .entry(gid.get())
            .or_default()
            .on_mentions(
                m.author.id.get(),
                punished,
                lock_pings,
                now,
                lock.mention_count,
                lock.mention_window_ms,
            );
    let over_hour_cap = punished && pings > 0 && {
        let mut map = app.pings.lock().unwrap();
        // Past 100k members, drop those with no ping in the hour window (they count 0 anyway);
        // then the server holding the most, never everyone.
        if map.len() > 100_000 {
            map.retain(|_, w| w.last_at().is_some_and(|t| t > now - 3_600_000));
            if map.len() > 100_000 {
                crate::caps::drop_biggest(&mut map, |k| k.0);
            }
        }
        map.entry((gid.get(), m.author.id.get()))
            .or_default()
            .on_mentions(pings, now, f.mention_hour_cap + 1, 3_600_000)
    };
    let key = (gid.get(), m.author.id.get());
    let mut heat_cfg = enabled_weights(am);
    // Staff's @everyone and @here weigh as a normal message (owner decision 2026-11-16); spam still heats.
    if facts.everyone_mentions > 0 && staff_ping(app, gid, m.author.id).await {
        heat_cfg.per_everyone = 0.0;
    }
    // Immune and automod-whitelisted members never join a crowd: their posts are not deleted with
    // it and do not count towards it. A failed lookup counts them in (contain first).
    let pools = !edit
        && heat_cfg.similarity > 0.0
        && !facts.whitelist.spam
        && m.webhook_id.is_none()
        && !flagged("automod");
    let (mut triggered, mut breakdown, crowd) = {
        let mut map = app.heat.lock().unwrap();
        // Past 100k users, users idle for 10 minutes go first; then the server holding the most.
        if map.len() > 100_000 {
            map.retain(|_, (s, _)| s.at_ms > now - 600_000);
            if map.len() > 100_000 {
                crate::caps::drop_biggest(&mut map, |k| k.0);
            }
        }
        let (state, hist) = map.entry(key).or_default();
        // A quiet channel weighs on someone's first message there, not on each of their replies.
        let quiet_ms = i64::from(f.inactive_hours.max(1)) * 3_600_000;
        facts.channel_inactive &= !hist.posted_in(m.channel_id.get(), now - quiet_ms);
        let mut b = heat(&facts, hist, &heat_cfg);
        if over_hour_cap {
            b.parts.push(("mentions", heat_cfg.max));
        }
        // The same text from several members: their heat is pooled (webhooks have their own).
        let crowd = pools
            .then(|| {
                let post = Post {
                    user: m.author.id.get(),
                    name: m.author.name.clone(),
                    channel: m.channel_id.get(),
                    msg: m.id.get(),
                };
                app.crowd
                    .lock()
                    .unwrap()
                    .on_text(gid.get(), post, content, &b, now, &heat_cfg)
            })
            .flatten();
        if crowd.is_some() {
            b.parts.push(("similarity", heat_cfg.max));
        }
        if nsfw_image {
            b.parts.retain(|(n, _)| *n == "nsfw_image");
        } else if other_bot {
            b.parts.retain(|(n, _)| *n == "malicious");
        } else if edit {
            b.parts.retain(|(n, _)| INSTANT.contains(n));
        } else {
            hist.remember(content);
            hist.track(m.channel_id.get(), m.id.get());
        }
        let instant = b.parts.iter().any(|(n, _)| INSTANT.contains(n));
        // Another bot gets no heat. An edit adding nothing must not trip on heat left over from
        // earlier messages. An instant part acts whatever the heat weights say.
        let tripped = !other_bot && state.apply(&b, now, &heat_cfg);
        let triggered = tripped && !(edit && b.parts.is_empty()) || instant;
        (triggered, b, crowd)
    };
    // Threads and spam-whitelisted channels or members never count towards an auto slowmode.
    if !edit && !facts.whitelist.spam && parent == m.channel_id {
        *slow = crate::slowmode::feed(app, am, gid, m, &breakdown, &heat_cfg, now).await;
    }
    if am.test_mode {
        if let Some(s) = slow.take() {
            // The channel's claim is given back: no slowmode started, and a real one must be able to.
            crate::slowmode::unclaim(app, m.channel_id.get());
            if would_once((gid.get(), m.channel_id.get())) {
                let what = format!("Set a slowmode of {}", duration(s.slowmode_secs.into()));
                let w = Would::of(m, &what, "The channel is flooded");
                would(app, gid, w).await;
            }
        }
    }
    if let Some(posts) = &crowd {
        // The others sent the same text, no more: what else the sender's message tripped is the
        // sender's alone, and each of them was judged for their own.
        let own = own_action(&f.similar, am);
        punish_crowd(app, &cfg, gid, m, (posts, own), now).await;
    }
    if !triggered && !mention_lock && unrolled.unread == 0 {
        return Ok(());
    }
    match &level {
        // Owner, Extra Owners and Trusted Admins are exempt from every bot action.
        Some(level) if level.immune() => return Ok(()),
        // The automod permit skips spam heat only (owner decision Q30): a hacked trusted account
        // sends scams, invites and words too. The exempt spam takes no punishment claim (the
        // claim comes below).
        Some(level) if triggered && level.whitelisted("automod") => {
            breakdown.parts.retain(|(n, _)| INSTANT.contains(n));
            triggered = !breakdown.parts.is_empty();
        }
        _ => {}
    }
    // Run by `check` after the punishment, so the lock does not hold it back.
    if mention_lock && am.test_mode {
        if would_once((gid.get(), 0)) {
            would(app, gid, Would::of(m, "Lock the server", "Mention spam")).await;
        }
    } else if mention_lock {
        *lock_kind = Some(cfg.lockdown_prefs.kind());
    }
    if let Some(e) = unread.filter(|_| triggered) {
        remove(app, am, m).await;
        return Err(e.context("the author's level or whitelist is unread: deleted, not punished"));
    }
    // Nobody wrote it whom a strike could reach, or the post may be old: delete and log only.
    let delete_only = click || quiet_hook || matches!(pass, Pass::SweptImage | Pass::OtherBot);
    // A bad site or a login QR code is Raider List evidence; the Nitro/Steam word check is not
    // (owner decision Q27). The message is deleted below, whichever path punishes.
    let evidence = !delete_only && !am.test_mode;
    if triggered && (bad_site || qr_hard) && m.webhook_id.is_none() && evidence {
        crate::raiders::scam_hit(app, gid, m.author.id, m.id).await;
    }
    if !triggered {
        // A short link Brim could not read is held: deleted and logged, nobody punished.
        if unrolled.unread > 0 {
            return delete_and_log(app, am, gid, m, "Short link Brim could not check").await;
        }
        return Ok(());
    }
    // Counted for the Statistics: a message Brim's own link filters stopped.
    if !am.test_mode
        && breakdown
            .parts
            .iter()
            .any(|(n, _)| ["invites", "malicious", "nsfw", "links_blacklist"].contains(n))
    {
        brim_core::stats::spawn(
            &app.pool,
            gid.get() as i64,
            "link_blocked",
            "automod",
            1,
            None,
        );
    }
    let tripped = tripped_filter(&breakdown, f, bad_site);
    let factor = tripped.map_or("Automod", |t| t.1);
    if delete_only {
        return delete_and_log(app, am, gid, m, factor).await;
    }
    if let Some(hook) = m.webhook_id {
        if crate::webhooks::webhook_exempt(app, gid, hook, listed(&wl.spam)).await {
            // The exemption (PluralKit, Tupperbox) is for spam heat: a relayed scam, NSFW post,
            // invite or blacklisted word is still deleted, and logged.
            if breakdown.parts.iter().any(|(n, _)| INSTANT.contains(n)) {
                return delete_and_log(app, am, gid, m, factor).await;
            }
            return Ok(());
        }
    }
    let own = tripped.and_then(|(fc, _)| own_action(fc, am));
    let rank = own.map_or(STRIKE_RANK, |(a, _)| action_rank(a));
    let delete_only = || async {
        // A punishment at least this strong already landed for this burst or this message.
        remove(app, am, m).await;
        Ok(())
    };
    // Claimed before acting, so two passes over one message (a create and its image scan) cannot
    // both punish; given back when the punishment did not land.
    let msg_key = (m.id.get(), m.author.id.get(), am.test_mode);
    let acted = if m.webhook_id.is_some() {
        None
    } else {
        match acted_claim(msg_key, rank) {
            Some(prev) => Some(prev),
            None => return delete_only().await,
        }
    };
    let window = app
        .heat
        .lock()
        .unwrap()
        .entry(key)
        .or_default()
        .0
        .claim_rank(now, rank);
    let Some(window) = window else {
        acted_unclaim(msg_key, rank, acted);
        return delete_only().await;
    };
    if m.webhook_id.is_some() {
        // A webhook is not a member: no strikes, remove its spam (the messages that built the heat
        // too, or the first ones stay) and the freshly made hooks.
        let tracked = app
            .heat
            .lock()
            .unwrap()
            .get_mut(&key)
            .map(|(_, h)| h.take_msgs());
        if am.test_mode {
            let what = "Delete the messages and the webhooks made just before them";
            would(app, gid, Would::of(m, what, factor)).await;
            return Ok(());
        }
        reply::purge_ids(
            app,
            &with_msg(tracked, Some((m.channel_id.get(), m.id.get()))),
        )
        .await;
        return crate::webhooks::delete_new_webhooks(app, gid).await;
    }
    if !am.test_mode {
        crate::panic::note_heat(app, gid, m.author.id).await;
    }
    let r = match own {
        Some((action, secs)) => {
            let who = Offender::of(m);
            filter_action(app, &cfg, gid, who, action, (factor, secs)).await
        }
        None => {
            strike_member(
                app,
                &cfg,
                gid,
                (m.author.id, &m.author.name),
                m.channel_id,
                Some(m),
                tripped
                    .map(|t| t.1)
                    .or(crowd.is_some().then_some("Coordinated spam")),
            )
            .await
        }
    };
    // Not landed (an error before the punishment): free both claims, so a retry can act.
    if r.as_ref()
        .is_err_and(|e| e.downcast_ref::<Punished>().is_none())
    {
        acted_unclaim(msg_key, rank, acted);
        if let Some((s, _)) = app.heat.lock().unwrap().get_mut(&key) {
            s.unclaim((now, rank), window);
        }
    }
    r
}

/// Forgets what Auto Mod counted in a server when its test mode ends (heat, crowds, pings, claims):
/// what was only logged must not add to a real punishment or hold one back.
pub(crate) fn note_test_mode(app: &App, gid: Id<GuildMarker>, on: bool) {
    static ON: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<u64>>> =
        std::sync::LazyLock::new(Default::default);
    let g = gid.get();
    let ended = {
        let mut set = ON.lock().unwrap();
        if on {
            set.insert(g);
            false
        } else {
            set.remove(&g)
        }
    };
    if ended {
        app.heat.lock().unwrap().retain(|k, _| k.0 != g);
        app.pings.lock().unwrap().retain(|k, _| k.0 != g);
        app.mentions.lock().unwrap().remove(&g);
        app.crowd.lock().unwrap().forget(g);
        crate::native::forget_hits(g);
    }
}

/// What Auto Mod would do without its test mode, and why.
pub(crate) struct Would<'a> {
    pub user: u64,
    pub what: &'a str,
    pub reason: &'a str,
    pub channel: u64,
    pub content: &'a str,
}

impl<'a> Would<'a> {
    fn of(m: &'a Message, what: &'a str, reason: &'a str) -> Self {
        Self {
            user: m.author.id.get(),
            what,
            reason,
            channel: m.channel_id.get(),
            content: &m.content,
        }
    }
}

/// Test mode: only the log of what Auto Mod would do.
pub(crate) async fn would(app: &App, gid: Id<GuildMarker>, w: Would<'_>) {
    if let Err(e) = send_log(app, gid.get(), LogKind::AutoMod, test_log(&w)).await {
        tracing::warn!(?e, "automod test mode log failed");
    }
}

pub(crate) fn test_log(w: &Would) -> Log {
    let content = match clip(w.content, 500) {
        c if c.is_empty() => c,
        c => format!("||{c}||"),
    };
    let log = Log::new("Automod (test mode)", ORANGE)
        .entry("log.auto_mod.test_mode")
        .user("Member", w.user)
        .test_mode(w.what)
        .line("Reason", &format!("*{}*", w.reason))
        .line("Channel", &channel(w.channel));
    let log = match content.as_str() {
        "" => log,
        c => log.line("Message", c),
    };
    log.var("member", &brim_logging::embed::user(w.user))
        .var("reason", w.reason)
        .var("channel", &channel(w.channel))
        .var("content", &content)
}

/// A lock or slowmode that never starts would trip again on each message: test mode logs it once
/// in 10 minutes per (server, channel; 0 for the server).
fn would_once(key: (u64, u64)) -> bool {
    use std::time::{Duration, Instant};
    static LAST: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<(u64, u64), Instant>>,
    > = std::sync::LazyLock::new(Default::default);
    let mut last = LAST.lock().unwrap();
    last.retain(|_, at| at.elapsed() < Duration::from_secs(600));
    match last.contains_key(&key) {
        true => false,
        false => last.insert(key, Instant::now()).is_none(),
    }
}

/// Deletes the message; test mode leaves it.
async fn remove(app: &App, am: &AutomodCfg, m: &Message) {
    if let Some(gid) = m.guild_id.filter(|_| !am.test_mode) {
        crate::deletes::delete(app, gid, m.channel_id, m.id).await;
    }
}

/// Deletes the message and logs why; nobody is punished.
async fn delete_and_log(
    app: &App,
    am: &AutomodCfg,
    gid: Id<GuildMarker>,
    m: &Message,
    factor: &str,
) -> Result<()> {
    if am.test_mode {
        would(app, gid, Would::of(m, "Delete the message", factor)).await;
        return Ok(());
    }
    remove(app, am, m).await;
    let what = (m.channel_id.get(), m.content.as_str());
    let log = filter_log(
        &m.author.name,
        FilterAction::Delete,
        factor,
        what,
        m.author.id.get(),
    );
    if let Err(e) = send_log(app, gid.get(), LogKind::AutoMod, log).await {
        tracing::warn!(?e, "automod log failed");
    }
    Ok(())
}

/// Members the message pings. A reply pings its author, but that is no mass mention: the replied
/// author counts only when the text also names them.
fn pinged_users(m: &Message) -> usize {
    let replied = m.referenced_message.as_ref().map(|r| r.author.id);
    m.mentions
        .iter()
        .filter(|u| {
            Some(u.id) != replied
                || m.content.contains(&format!("<@{}>", u.id))
                || m.content.contains(&format!("<@!{}>", u.id))
        })
        .count()
}

/// True when every invite in the message leads to this server: its own invites and vanity link
/// may be posted (owner decision Q34). An invite Discord cannot name counts as another server's.
async fn own_invites(app: &App, gid: Id<GuildMarker>, codes: &[Option<String>]) -> bool {
    // shortcut: a message with many invites is spam whatever they lead to.
    if codes.len() > 5 {
        return false;
    }
    for code in codes {
        let Some(code) = code else { return false };
        if invite_guild(app, code).await != Some(gid.get()) {
            return false;
        }
    }
    true
}

/// The server an invite code leads to, kept 10 minutes (a failed read 1 minute), so a spam wave of
/// one invite asks Discord once.
async fn invite_guild(app: &App, code: &str) -> Option<u64> {
    use std::time::{Duration, Instant};
    type Kept = std::sync::Mutex<std::collections::HashMap<String, (Instant, Option<u64>)>>;
    static KEPT: std::sync::LazyLock<Kept> = std::sync::LazyLock::new(Default::default);
    if let Some((at, g)) = KEPT.lock().unwrap().get(code).copied() {
        let keep = Duration::from_secs(if g.is_some() { 600 } else { 60 });
        if at.elapsed() < keep {
            return g;
        }
    }
    let read = async { anyhow::Ok(app.http.invite(code).await?.model().await?) };
    let g = tokio::time::timeout(Duration::from_secs(3), read)
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|i| i.guild)
        .map(|g| g.id.get());
    let mut kept = KEPT.lock().unwrap();
    if kept.len() >= 10_000 {
        kept.clear();
    }
    kept.insert(code.to_string(), (Instant::now(), g));
    g
}

/// Strength of a filter's own action, as [`STRIKE_RANK`] ranks a strike.
fn action_rank(a: FilterAction) -> u8 {
    match a {
        FilterAction::Delete => 0,
        FilterAction::Warn => 1,
        FilterAction::Timeout => 2,
        FilterAction::Kick => 3,
        FilterAction::Ban => 4,
    }
}

/// One warn at a time per (server, member): a warn and its warn actions read the points, so two at
/// once could skip or double a step (Discord AutoMod hits, filter warns).
pub(crate) static WARNS: std::sync::LazyLock<brim_core::keyed::Keyed<(u64, u64)>> =
    std::sync::LazyLock::new(Default::default);

/// The strongest punishment acted on per (message, author): the NSFW scan, a preview update or an
/// edit of the same message acts again only with a stronger one, also past the grace window.
/// The bool is test mode: what it only logged claims nothing for a real punishment.
type Acted = std::sync::Mutex<std::collections::HashMap<(u64, u64, bool), u8>>;
static ACTED: std::sync::LazyLock<Acted> = std::sync::LazyLock::new(Default::default);

/// Claims `rank` for the message; None when one at least as strong was claimed, else Some(the rank
/// it replaced) for [`acted_unclaim`].
fn acted_claim(key: (u64, u64, bool), rank: u8) -> Option<Option<u8>> {
    let mut a = ACTED.lock().unwrap();
    // Past the cap the older half is forgotten (keys start with the message id); a later pass
    // over one of those can punish once more.
    if a.len() >= 100_000 {
        let cut = crate::caps::newer_half(a.keys().map(|k| k.0));
        a.retain(|k, _| k.0 >= cut);
    }
    let prev = a.get(&key).copied();
    if prev.is_some_and(|p| p >= rank) {
        return None;
    }
    a.insert(key, rank);
    Some(prev)
}

/// Gives back this pass's claim of `rank`, unless another pass claimed since.
fn acted_unclaim(key: (u64, u64, bool), rank: u8, prev: Option<Option<u8>>) {
    let Some(prev) = prev else { return };
    let mut a = ACTED.lock().unwrap();
    if a.get(&key) != Some(&rank) {
        return;
    }
    match prev {
        Some(r) => a.insert(key, r),
        None => a.remove(&key),
    };
}

/// A filter's own action and its timeout length, or None when the strikes decide. A Timeout
/// without its own duration uses the Auto Timeouts; with those off, the strike timeout length.
fn own_action(fc: &FilterCfg, am: &AutomodCfg) -> Option<(FilterAction, Option<i64>)> {
    let action = fc.action?;
    let secs = fc.duration_secs.filter(|&s| s > 0);
    match action {
        FilterAction::Timeout if secs.is_none() && am.strike.enabled => None,
        FilterAction::Timeout => Some((action, secs.or(Some(am.strike.strike_timeout_ms / 1000)))),
        _ => Some((action, secs)),
    }
}

/// The author's level from the message's own member roles: a DB read, no member fetch per message
/// (it would queue behind the punishments in a raid). Kept in the level cache, so the crowd's
/// `whitelisted` reads hit it. Without a member (an app user's reply) it is fetched; a webhook is
/// nobody's level.
async fn author_level(
    app: &App,
    gid: Id<GuildMarker>,
    m: &Message,
) -> Result<brim_core::permits::Level> {
    if m.webhook_id.is_some() {
        return Ok(brim_core::permits::Level::None);
    }
    let roles: Option<Vec<i64>> = m
        .member
        .as_ref()
        .map(|mem| mem.roles.iter().map(|r| r.get() as i64).collect());
    let roles = roles.as_deref().map(|r| (r, m.author.bot));
    app.cached_level(gid, m.author.id, roles).await
}

/// Everyone else who sent the crowd's text gets what "Similar message" gives: `own`, its own
/// action, or a strike.
async fn punish_crowd(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    m: &Message,
    (posts, own): (&[Post], Option<(FilterAction, Option<i64>)>),
    now: i64,
) {
    let rank = own.map_or(STRIKE_RANK, |(a, _)| action_rank(a));
    let msgs: Vec<_> = posts
        .iter()
        .filter(|p| p.msg != m.id.get())
        .map(|p| (p.channel, p.msg))
        .collect();
    if !cfg.automod.test_mode {
        reply::purge_ids(app, &msgs).await;
    }
    let mut done = vec![m.author.id.get()];
    let mut others = vec![];
    for p in posts {
        if !done.contains(&p.user) {
            done.push(p.user);
            others.push(p);
        }
    }
    // Side by side: the DM to one member holds back no other member's punishment.
    let punish = others.into_iter().map(|p| async move {
        let user = Id::new(p.user);
        // Not twice for one burst if their own heat tripped too.
        let fresh = app
            .heat
            .lock()
            .unwrap()
            .entry((gid.get(), p.user))
            .or_default()
            .0
            .claim_rank(now, rank)
            .is_some();
        let res = async {
            if !fresh || app.whitelisted(gid, user, "automod").await? {
                return Ok(());
            }
            if !cfg.automod.test_mode {
                crate::panic::note_heat(app, gid, user).await;
            }
            let Some((action, secs)) = own else {
                return strike_member(
                    app,
                    cfg,
                    gid,
                    (user, &p.name),
                    Id::new(p.channel),
                    None,
                    Some("Coordinated spam"),
                )
                .await;
            };
            let who = Offender {
                user,
                name: &p.name,
                bot: false,
                channel: Id::new(p.channel),
                content: &m.content,
                msg: None,
            };
            filter_action(app, cfg, gid, who, action, ("Coordinated spam", secs)).await
        };
        if let Err(e) = res.await {
            tracing::warn!(?e, user = p.user, "punishing a crowd member failed");
        }
    });
    futures_util::future::join_all(punish).await;
    if !cfg.automod.test_mode {
        crate::raiders::spam_crowd(app, gid, &done, m.id).await;
    }
}

/// Strike and time out a spammer as the strike settings say, then log it.
async fn strike_member(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    (user, name): (Id<UserMarker>, &str),
    ch: Id<ChannelMarker>,
    // The message that tripped it: deleted with the rest, and kept as the case's verified proof.
    msg: Option<&Message>,
    reason: Option<&str>,
) -> Result<()> {
    let am = &cfg.automod;
    let now = now_ms();
    let key = (gid.get(), user.get());
    let tracked = app
        .heat
        .lock()
        .unwrap()
        .get_mut(&key)
        .map(|(_, h)| h.take_msgs());
    if am.test_mode {
        let punishment = would_strike(app, cfg, gid, user).await?;
        let w = Would {
            user: user.get(),
            what: &format!("{punishment} and delete the messages"),
            reason: reason.unwrap_or("Message spam"),
            channel: ch.get(),
            content: msg.map_or("", |m| &m.content),
        };
        would(app, gid, w).await;
        return Ok(());
    }
    // Automod deletes every message that built the heat, so they go in one bulk delete per channel.
    let mut msgs = with_msg(tracked, msg.map(|m| (ch.get(), m.id.get())));
    let counted = async {
        let mut st = store::load_strikes(&app.pool, gid.get(), user.get()).await?;
        let act = strike(&mut st, &am.strike, now);
        store::save_strikes(&app.pool, gid.get(), user.get(), &st).await?;
        anyhow::Ok(act)
    };
    // A failed strike read or write still deletes the spam; only the punishment is skipped.
    let act = match counted.await {
        Ok(act) => act,
        Err(e) => {
            reply::purge_ids(app, &msgs).await;
            return Err(e);
        }
    };
    if act.reset_heat {
        if let Some((s, _)) = app.heat.lock().unwrap().get_mut(&key) {
            s.value = 0.0;
        }
    }
    let mut deleted = 0;
    if cfg.misc.purge_last_100 || act.purge {
        match reply::purge_user(app, ch, user).await {
            // What it did not reach stays tracked and is deleted below.
            Ok(gone) => {
                deleted = gone.len();
                msgs.retain(|&(c, m)| c != ch.get() || !gone.iter().any(|id| id.get() == m));
            }
            Err(e) => tracing::warn!(?e, "automod purge failed"),
        }
    }
    deleted += reply::purge_ids(app, &msgs).await;
    brim_core::stats::spawn(
        &app.pool,
        gid.get() as i64,
        "purged_messages",
        "automod_heat",
        deleted as i64,
        None,
    );
    let reason = if act.purge {
        "Message spam (strike cap)"
    } else {
        reason.unwrap_or("Message spam")
    };
    // A failed timeout or case must not skip the strike-cap lockdown; a failed timeout is returned last.
    let mut failed = None;
    if am.strike.enabled {
        use crate::discord_health::counted;
        let call = timeout(app, gid, user, act.timeout_ms / 1000, "Automod");
        if let Err(e) = counted(app, gid.get(), brim_automod::join::Action::Timeout(0), call).await
        {
            action_failed(app, gid, user.get(), "Timeout", &e).await;
            failed = Some(e);
        } else {
            let secs = Some(act.timeout_ms / 1000);
            match auto_case(app, gid, user, "timeout", reason, secs, "automod_heat").await {
                Ok(case_no) => {
                    if let Some(m) = msg {
                        crate::proof::verified(app, gid, case_no, &crate::proof::copy_of(m)).await;
                    }
                }
                Err(e) => tracing::warn!(?e, "automod case failed"),
            }
        }
    }
    let worked = failed.is_none();
    let told = async {
        // Only after it worked: a failed timeout must not tell them they were timed out.
        if am.strike.enabled && worked && msg.is_none_or(|m| !m.author.bot) {
            let kind = Told::Timeout(act.timeout_ms / 1000);
            tell(app, cfg, gid, user, kind, reason).await;
        }
    };
    let rest = async {
        // A failed timeout was logged as failed above, not as done.
        if worked {
            let log = heat_log(
                am.strike.enabled,
                name,
                reason,
                (user.get(), ch.get()),
                &act,
            );
            if let Err(e) = send_log(app, gid.get(), LogKind::AutoMod, log).await {
                tracing::warn!(?e, "automod log failed");
            }
        }
        strike_cap_lock(app, cfg, gid, user, act.strike).await;
    };
    // At the same time: neither waits for the other.
    tokio::join!(told, rest);
    // The strike is saved: whatever failed since, this pass punished.
    failed.map_or(Ok(()), |e| Err(punished(e)))
}

/// The punishment that [`tell`] tells a member about.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Told {
    Warn,
    /// For this many seconds.
    Timeout(i64),
    Kick,
    Ban,
}

impl Told {
    /// Whether the member can appeal it. A short timeout ends before anyone reads an appeal.
    fn appeals(self) -> bool {
        match self {
            Told::Ban => true,
            Told::Timeout(secs) => secs > 300,
            Told::Warn | Told::Kick => false,
        }
    }
}

/// How long an automatic punishment waits for its DM. Shorter than [`reply::DM_WAIT`]: a spammer
/// writes on until the kick or ban.
const AUTO_DM_WAIT: std::time::Duration = std::time::Duration::from_secs(2);

/// The DM about an automatic punishment, when the server tells punished members (`always_dm`): the
/// reason when the server shows it, and how to appeal. Before a kick or ban, which end the way to
/// reach the member; after a warn or timeout that worked.
pub(crate) async fn tell(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    done: Told,
    reason: &str,
) {
    use brim_automod::join::Action as Punish;
    // Near Discord's limit of refused calls a DM can wait: a closed DM counts as one.
    if !reply::wants_dm(false, &cfg.misc) || crate::discord_health::busy() {
        return;
    }
    let appeal = crate::appeals::note(&cfg.appeals, &cfg.misc.ban_appeal_message, gid)
        .filter(|_| done.appeals());
    let shown = cfg.misc.show_reason_on_auto;
    let send = async {
        let coming = match done {
            Told::Kick => may_remove(app, gid, user, Punish::Kick).await,
            Told::Ban => may_remove(app, gid, user, Punish::Ban).await,
            _ => true,
        };
        if !coming {
            return false;
        }
        let kind = match done {
            Told::Timeout(_) => {
                let why = if shown {
                    format!(": {reason}")
                } else {
                    String::new()
                };
                let keep = appeal.unwrap_or_default();
                let note = match keep.as_str() {
                    "" => String::new(),
                    n => format!("\n{n}"),
                };
                let vars = [("why", why.as_str()), ("note", note.as_str())];
                // The appeal note goes out also with a server's own text that does not show it.
                let key = "dm.automod_timeout";
                return reply::dm_msg_with(app, Some(gid), user, key, &vars, &keep, &[]).await;
            }
            Told::Warn => "warn",
            Told::Kick => "kick",
            Told::Ban => "ban",
        };
        let notice = reply::Notice {
            kind,
            // Empty leaves the line out.
            reason: Some(if shown { reason } else { "" }),
            duration_s: None,
            moderator: None,
            appeal,
        };
        reply::tell(app, gid, user, notice).await
    };
    // A timeout has landed already, so its DM holds nothing back.
    let wait = match done {
        Told::Timeout(_) => reply::DM_WAIT,
        _ => AUTO_DM_WAIT,
    };
    if tokio::time::timeout(wait, send).await.is_err() {
        tracing::warn!(user = user.get(), "automod DM gave up after {wait:?}");
    }
}

/// Whether a kick or ban of this member can work: no DM may tell of one that Discord refuses. What
/// Brim cannot read counts as yes, because the punishment is tried too.
pub(crate) async fn may_remove(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    action: brim_automod::join::Action,
) -> bool {
    use crate::discord_health::{permitted, refusing};
    if refusing(gid.get(), action) {
        return false;
    }
    let Ok(info) = app.guild_info(gid).await else {
        return true;
    };
    if !permitted(&info, action) {
        return false;
    }
    match crate::http_err::member(&app.http, gid, user).await {
        Ok(Some(m)) => !crate::commands::outranks(&info, user, Some(&m)),
        // Gone already: there is no server they can be removed from.
        Ok(None) => false,
        Err(_) => true,
    }
}

/// Test mode: the punishment of the member's next strike, in words. The strike is not saved; the
/// heat, kept only in memory, is reset as a real strike resets it.
pub(crate) async fn would_strike(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
) -> Result<String> {
    let mut st = store::load_strikes(&app.pool, gid.get(), user.get()).await?;
    let act = strike(&mut st, &cfg.automod.strike, now_ms());
    if act.reset_heat {
        if let Some((s, _)) = app.heat.lock().unwrap().get_mut(&(gid.get(), user.get())) {
            s.value = 0.0;
        }
    }
    Ok(if cfg.automod.strike.enabled {
        let time = duration(act.timeout_ms / 1000);
        format!("Time out the member for {time}")
    } else {
        format!("Give the member strike {}", act.strike)
    })
}

/// Marks an error that came after the punishment landed (or a strike was saved), so a retry must
/// not punish again.
#[derive(Debug)]
pub(crate) struct Punished;

impl std::fmt::Display for Punished {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("after the automod punishment")
    }
}

fn punished(e: anyhow::Error) -> anyhow::Error {
    e.context(Punished)
}

/// The auto lockdown at a strike number, for every path that records a strike.
pub(crate) async fn strike_cap_lock(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    strike: u32,
) {
    let lock = &cfg.automod.auto_lockdown;
    if lock.enabled && lock.strikes.is_some_and(|n| strike >= n) {
        let kind = cfg.lockdown_prefs.kind();
        let why = Some((user.get().to_string(), format!("Reached strike `{strike}`")));
        let cause = "automod".into();
        auto_lock(app, gid, AutoLock { kind, cause, why }).await;
    }
}

/// The panic log of a lockdown automod started. `whole`: Discord did all of it.
pub(crate) fn locked_log(member: u64, reason: &str, whole: bool) -> Log {
    let alert = match whole {
        true => format!("{YES} **The server has been locked down.**"),
        false => "**The server is not fully locked yet, because Discord did not answer.** Members may still write. Brim tries again in a minute.".into(),
    };
    brim_logging::overlay::security_log(
        "Server Locked",
        "log.panic.server_locked",
        &[
            ("alert", &alert),
            ("member", &brim_logging::embed::user(member)),
            ("reason", reason),
        ],
    )
}

/// The tracked heat messages plus the triggering one (an edit is not tracked), as (channel, message).
fn with_msg(tracked: Option<Vec<(u64, u64)>>, here: Option<(u64, u64)>) -> Vec<(u64, u64)> {
    let mut msgs = tracked.unwrap_or_default();
    if let Some(here) = here.filter(|h| !msgs.contains(h)) {
        msgs.push(here);
    }
    msgs
}

/// The text the filters read: the message, what it forwards, and a poll's question and answers.
fn filter_text(m: &Message) -> String {
    let poll = m.poll.iter().flat_map(|p| {
        std::iter::once(&p.question)
            .chain(p.answers.iter().map(|a| &a.poll_media))
            .filter_map(|q| q.text.as_deref())
    });
    std::iter::once(m.content.as_str())
        .chain(
            m.message_snapshots
                .iter()
                .map(|s| s.message.content.as_str()),
        )
        .chain(poll)
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// How many words of the word filter `text` has, cured so lookalike letters and hidden characters
/// do not get a word past. The caller asks whether the filter is on.
pub(crate) fn word_count(f: &FiltersCfg, text: &str) -> usize {
    let forms = filters::word_forms(text);
    filters::word_hits(&forms, &blacklist_words(f)) + f.words.regex.hits(&forms)
}

/// Strict words as written, wildcard words wrapped in `*`, plus the toggled premade lists.
/// Discord's native keyword rules use the same syntax.
pub fn blacklist_words(f: &FiltersCfg) -> Vec<String> {
    let w = &f.words;
    w.strict
        .iter()
        .cloned()
        .chain(w.wildcard.iter().map(|x| format!("*{x}*")))
        .chain(filters::premade_words(
            w.premade_profane,
            w.premade_vulgar,
            w.premade_racist,
        ))
        .collect()
}

/// Whether `user` is staff: Trusted Admin, Extra Owner, the owner, or on a permit at or above the
/// Moderators permit (by rank, the one staff line, not by a permit's name). Their mass pings add
/// no extra heat. A failed lookup counts as no staff.
async fn staff_ping(app: &App, gid: Id<GuildMarker>, user: Id<UserMarker>) -> bool {
    let Ok(info) = app.guild_info(gid).await else {
        return false;
    };
    use brim_core::permits::Level;
    match app.level(gid, info.owner, user).await {
        Ok(Level::TrustedAdmin | Level::ExtraOwner | Level::Owner) => true,
        Ok(Level::Custom { .. }) => {
            brim_core::permits::on_staff_permit(&app.pool, gid.get() as i64, user.get() as i64)
                .await
                .unwrap_or(false)
        }
        _ => false,
    }
}

/// Heat weights with every disabled filter zeroed; anti spam off leaves only the link and word filters.
pub(crate) fn enabled_weights(am: &AutomodCfg) -> HeatCfg {
    let (f, mut h) = (&am.filters, am.heat.clone());
    let spam = am.anti_spam;
    let (pings, attach) = (spam && f.mentions.enabled, spam && f.attachments.enabled);
    for (on, w) in [
        (spam && f.regular.enabled, &mut h.base),
        (spam && f.similar.enabled, &mut h.similarity),
        (spam && f.emojis.enabled, &mut h.per_emoji),
        (spam && f.newlines.enabled, &mut h.per_newline),
        (spam && f.chars_upper.enabled, &mut h.per_upper),
        (spam && f.chars_lower.enabled, &mut h.per_lower),
        (spam && f.chars_lower.enabled, &mut h.per_char),
        (spam && f.zalgo.enabled, &mut h.zalgo),
        (spam && f.suspicion.enabled, &mut h.suspicious_account),
        (spam && f.inactive_channel.enabled, &mut h.inactive_channel),
        (pings && f.mention_users.enabled, &mut h.per_mention),
        (pings && f.mention_roles.enabled, &mut h.per_role_mention),
        (pings && f.mention_everyone.enabled, &mut h.per_everyone),
        (attach && f.embeds.enabled, &mut h.per_embed),
        (attach && f.images.enabled, &mut h.per_image),
        (attach && f.files.enabled, &mut h.per_file),
        (attach && f.attach_links.enabled, &mut h.per_link),
        (attach && f.stickers.enabled, &mut h.per_sticker),
    ] {
        if !on {
            *w = 0.0;
        }
    }
    h
}

/// The part with the biggest heat contribution. On a tie the first wins: the instant filters come
/// first, so a scam link with its own Ban is not taken for the crowd's equal similarity part.
fn top_part(b: &Breakdown) -> Option<&'static str> {
    b.parts
        .iter()
        .max_by(|a, b| a.1.total_cmp(&b.1).then(std::cmp::Ordering::Greater))
        .map(|p| p.0)
}

/// The filter behind a heat part, with "Factor" text for it.
fn filter_of<'a>(
    part: &str,
    f: &'a FiltersCfg,
    bad_site: bool,
) -> Option<(&'a FilterCfg, &'static str)> {
    Some(match part {
        "message" => (&f.regular, "Message spam"),
        "similarity" => (&f.similar, "Spamming the same message"),
        "emojis" => (&f.emojis, "Emoji spam"),
        "newlines" => (&f.newlines, "Newline spam"),
        "uppercase" => (&f.chars_upper, "Excessive caps"),
        "lowercase" | "characters" => (&f.chars_lower, "Character spam"),
        "zalgo" => (&f.zalgo, "Broken text (zalgo)"),
        "suspicious_account" => (&f.suspicion, "Suspicious account"),
        "inactive_channel" => (&f.inactive_channel, "Spam in an inactive channel"),
        "blacklisted_words" => (&f.words.filter, "Use of blacklisted words"),
        "invites" => (&f.invites, "Posting an invite link"),
        "malicious" if bad_site => (&f.bad_sites, "Posting a malicious link"),
        "malicious" => (&f.scam_links, "Posting a scam link"),
        "nsfw" => (&f.nsfw_links, "Posting an NSFW link"),
        "nsfw_image" => (&f.nsfw_images, "Posting an NSFW image"),
        "links_blacklist" => (&f.links, "Posting a blacklisted link"),
        "mentions" | "role_mentions" | "everyone" => (&f.mentions, "Mass mentioning"),
        "images" | "files" | "embeds" | "links" | "stickers" => (&f.attachments, "Attachment spam"),
        _ => return None,
    })
}

/// The filter that decides the punishment: with an instant part, the instant filter with the
/// strongest action (the first on a tie), so a scam link with 12 emojis gets the scam filter's
/// action; otherwise the part with the biggest heat contribution.
fn tripped_filter<'a>(
    b: &Breakdown,
    f: &'a FiltersCfg,
    bad_site: bool,
) -> Option<(&'a FilterCfg, &'static str)> {
    let rank = |fc: &FilterCfg| fc.action.map_or(STRIKE_RANK, action_rank);
    let strongest = b
        .parts
        .iter()
        .filter(|(n, _)| INSTANT.contains(n))
        .filter_map(|(n, _)| filter_of(n, f, bad_site))
        .fold(None, |best: Option<(&FilterCfg, &str)>, x| match best {
            Some(b) if rank(b.0) >= rank(x.0) => Some(b),
            _ => Some(x),
        });
    strongest.or_else(|| filter_of(top_part(b)?, f, bad_site))
}

/// The case an automod punishment leaves on the cases page, filed by the bot. `feature` is
/// `automod` for a filter and `automod_heat` for message or activity heat (the statistics tell
/// them apart).
pub(crate) async fn auto_case(
    app: &App,
    gid: Id<GuildMarker>,
    uid: Id<UserMarker>,
    kind: &str,
    reason: &str,
    duration_s: Option<i64>,
    feature: &str,
) -> Result<i32> {
    cases::create(
        &app.pool,
        NewCase {
            guild_id: gid.get() as i64,
            kind,
            user_id: uid.get() as i64,
            mod_id: app.me.get() as i64,
            reason: Some(reason),
            points: 0,
            duration_s,
            inverse: None,
            proof: None,
            feature,
        },
    )
    .await
}

/// The word, link or invite filter that refuses `text` used as a name (a channel's name is no
/// message, so no heat counts), with the reason.
pub(crate) fn name_refused<'a>(
    am: &'a AutomodCfg,
    text: &str,
) -> Option<(&'a FilterCfg, &'static str)> {
    name_hits(am, text).into_iter().next()
}

/// Every filter that refuses `text` as a name, strongest reason first. A caller that knows who
/// wrote it ([`crate::activity`]) skips only the filters that member is exempt from.
pub(crate) fn name_hits<'a>(am: &'a AutomodCfg, text: &str) -> Vec<(&'a FilterCfg, &'static str)> {
    let f = &am.filters;
    let mut hits = vec![];
    if f.words.filter.enabled && word_count(f, text) > 0 {
        hits.push((&f.words.filter, "Use of blacklisted words"));
    }
    if f.links.enabled && filters::any_on_domains(&filters::hosts(text), &f.blacklisted_domains) {
        hits.push((&f.links, "Posting a blacklisted link"));
    }
    if f.invites.enabled && filters::is_invite(text) {
        hits.push((&f.invites, "Posting an invite link"));
    }
    hits
}

/// The member a filter's own action is for.
struct Offender<'a> {
    user: Id<UserMarker>,
    name: &'a str,
    bot: bool,
    channel: Id<ChannelMarker>,
    content: &'a str,
    /// Their message: deleted, and kept as the case's verified proof. None for the others in a
    /// crowd, whose messages the crowd's purge deleted.
    msg: Option<&'a Message>,
}

impl<'a> Offender<'a> {
    fn of(m: &'a Message) -> Self {
        Self {
            user: m.author.id,
            name: &m.author.name,
            bot: m.author.bot,
            channel: m.channel_id,
            content: &m.content,
            msg: Some(m),
        }
    }
}

/// A filter's own action replaces the strike system: no strike is recorded.
async fn filter_action(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    who: Offender<'_>,
    action: FilterAction,
    (factor, duration_secs): (&str, Option<i64>),
) -> Result<()> {
    let uid = who.user;
    if let Some(m) = who.msg {
        remove(app, &cfg.automod, m).await;
    }
    let mut acted = Ok(());
    // A timeout that worked: its DM goes out beside the log.
    let mut landed = None;
    if action != FilterAction::Delete && cfg.automod.strike.reset_heat_on_timeout {
        if let Some((s, _)) = app.heat.lock().unwrap().get_mut(&(gid.get(), uid.get())) {
            s.value = 0.0;
        }
    }
    let secs = duration_secs.unwrap_or(cfg.misc.timeout_secs() as i64);
    if cfg.automod.test_mode {
        let what = match action {
            FilterAction::Delete => "Delete the message".into(),
            FilterAction::Warn => "Warn the member and delete the message".into(),
            FilterAction::Timeout => {
                let time = duration(secs);
                format!("Time out the member for {time} and delete the message")
            }
            FilterAction::Kick => "Kick the member and delete the message".into(),
            FilterAction::Ban => "Ban the member and delete the message".into(),
        };
        let w = Would {
            user: uid.get(),
            what: &what,
            reason: factor,
            channel: who.channel.get(),
            content: who.content,
        };
        would(app, gid, w).await;
        return Ok(());
    }
    match action {
        FilterAction::Delete => {}
        FilterAction::Warn => {
            let lock = WARNS.of((gid.get(), uid.get()));
            let _turn = lock.lock().await;
            let why = format!("automod filter: {factor}");
            let case_no = cases::create(
                &app.pool,
                NewCase {
                    guild_id: gid.get() as i64,
                    kind: "warn",
                    user_id: uid.get() as i64,
                    mod_id: app.me.get() as i64,
                    reason: Some(&why),
                    points: cfg.misc.warn_base_points,
                    duration_s: None,
                    proof: None,
                    inverse: None,
                    feature: "automod",
                },
            )
            .await?;
            if let Some(m) = who.msg {
                crate::proof::verified(app, gid, case_no, &crate::proof::copy_of(m)).await;
            }
            // Before the warn points: they can kick or ban the member.
            if !who.bot {
                tell(app, cfg, gid, uid, Told::Warn, factor).await;
            }
            // The warn landed. The threshold's timeout is the punishment; the strikes only keep
            // count of it.
            let counted = async {
                if warn_actions(app, cfg, gid, uid).await? {
                    let mut st = store::load_strikes(&app.pool, gid.get(), uid.get()).await?;
                    let act = strike(&mut st, &cfg.automod.strike, now_ms());
                    store::save_strikes(&app.pool, gid.get(), uid.get(), &st).await?;
                    strike_cap_lock(app, cfg, gid, uid, act.strike).await;
                }
                anyhow::Ok(())
            };
            // A refused warn-point punishment still leaves the warn and the delete: log them.
            acted = counted.await;
        }
        FilterAction::Timeout | FilterAction::Kick | FilterAction::Ban => {
            let (kind, timed) = match action {
                FilterAction::Timeout => ("timeout", Some(secs)),
                FilterAction::Kick => ("kick", None),
                _ => ("ban", None),
            };
            use crate::discord_health::counted;
            use brim_automod::join::Action as Punish;
            let g = gid.get();
            let told = match action {
                FilterAction::Timeout => Told::Timeout(secs),
                FilterAction::Kick => Told::Kick,
                _ => Told::Ban,
            };
            let first = !matches!(told, Told::Timeout(_));
            if first && !who.bot {
                tell(app, cfg, gid, uid, told, factor).await;
            }
            let done = match action {
                FilterAction::Timeout => {
                    let call = timeout(app, gid, uid, secs, "Automod");
                    counted(app, g, Punish::Timeout(0), call).await
                }
                FilterAction::Kick => {
                    let call = app.http.remove_guild_member(gid, uid);
                    counted(app, g, Punish::Kick, call).await.map(drop)
                }
                _ => {
                    let call = app.http.create_ban(gid, uid);
                    counted(app, g, Punish::Ban, call).await.map(drop)
                }
            };
            if let Err(e) = done {
                action_failed(app, gid, uid.get(), kind, &e).await;
                return Err(e);
            }
            if kind == "ban" {
                crate::scheduler::forget_jobs(app, gid, uid.get(), crate::scheduler::BANNED, None)
                    .await;
            }
            let case = auto_case(app, gid, uid, kind, factor, timed, "automod").await;
            if let (Ok(case_no), Some(m)) = (&case, who.msg) {
                crate::proof::verified(app, gid, *case_no, &crate::proof::copy_of(m)).await;
            }
            if !first && !who.bot {
                landed = Some(told);
            }
            // A failed case must not cost the member the DM or staff the log.
            acted = case.map(drop);
        }
    }
    let log = send_log(
        app,
        gid.get(),
        LogKind::AutoMod,
        filter_log(
            who.name,
            action,
            factor,
            (who.channel.get(), who.content),
            uid.get(),
        ),
    );
    let dm = async {
        if let Some(done) = landed {
            tell(app, cfg, gid, uid, done, factor).await;
        }
    };
    let (logged, ()) = tokio::join!(log, dm);
    logged.and(acted).map_err(punished)
}

/// The automod log for a filter's own action.
pub(crate) fn filter_log(
    name: &str,
    action: FilterAction,
    factor: &str,
    (ch, content): (u64, &str),
    uid: u64,
) -> Log {
    let content = clip(content, 500);
    let slug = match action {
        FilterAction::Delete => "delete",
        FilterAction::Warn => "warn",
        FilterAction::Timeout => "timeout",
        FilterAction::Kick => "kick",
        FilterAction::Ban => "ban",
    };
    Log::new(&action_title(name, action), action_color(action))
        .entry(&format!("log.auto_mod.filter_{slug}"))
        .line("Factor", &format!("*{factor}*"))
        .line("Channel", &channel(ch))
        .line("Message", &format!("||{content}||"))
        .user("Member", uid)
        .var("member.username", name)
        .var("factor", factor)
        .var("channel", &channel(ch))
        .var("content", &content)
        .var("member", &brim_logging::embed::user(uid))
}

/// Automod log title: "*name has been warned!*".
fn action_title(name: &str, action: FilterAction) -> String {
    match action {
        FilterAction::Delete => format!("*{name}'s message has been deleted!*"),
        FilterAction::Warn => format!("*{name} has been warned!*"),
        FilterAction::Timeout => format!("*{name} has been timed out!*"),
        FilterAction::Kick => format!("*{name} has been kicked!*"),
        FilterAction::Ban => format!("*{name} has been banned!*"),
    }
}

/// The automod log for a heat timeout.
pub(crate) fn timeout_log(
    name: &str,
    reason: &str,
    (user, ch): (u64, u64),
    timeout_ms: i64,
    strike: u32,
) -> Log {
    let shown = format!("`{}`", duration(timeout_ms / 1000));
    Log::new(&format!("*{name} has been timed out!*"), ORANGE)
        .entry("log.auto_mod.heat_timeout")
        .line("Reason", &format!("*{reason}*"))
        .user("Member", user)
        .line("Channel", &channel(ch))
        .line("Duration", &shown)
        .line("Strike", &format!("`{strike}`"))
        .var("member.username", name)
        .var("reason", reason)
        .var("member", &brim_logging::embed::user(user))
        .var("channel", &channel(ch))
        .var("duration", &shown)
        .var("strike", &strike.to_string())
}

/// The automod log for a heat strike: a timeout, or with the auto timeouts off only the strike.
fn heat_log(
    timed: bool,
    name: &str,
    reason: &str,
    (user, ch): (u64, u64),
    act: &brim_automod::strike::StrikeAction,
) -> Log {
    if timed {
        return timeout_log(name, reason, (user, ch), act.timeout_ms, act.strike);
    }
    strike_log(name, reason, user, act.strike)
        .line("Channel", &channel(ch))
        .var("channel", &channel(ch))
}

/// A heat strike with the auto timeouts off: no timeout to report.
pub(crate) fn strike_log(name: &str, reason: &str, user: u64, strike: u32) -> Log {
    Log::new(&format!("*{name} got a strike!*"), ORANGE)
        .entry("log.auto_mod.heat_strike")
        .line("Reason", &format!("*{reason}*"))
        .user("Member", user)
        .line("Strike", &format!("`{strike}`"))
        .var("member.username", name)
        .var("reason", reason)
        .var("member", &brim_logging::embed::user(user))
        .var("strike", &strike.to_string())
        .var("channel", "")
}

fn action_color(action: FilterAction) -> u32 {
    match action {
        FilterAction::Kick | FilterAction::Ban => RED,
        _ => ORANGE,
    }
}

/// The words and patterns of Brim's own Discord AutoMod rule. None while the server does not use it
/// or Auto Mod is off, and in test mode (Discord would block the message, and Brim's word filter
/// could not log it): with none the rule is off.
fn rule_lists(am: &AutomodCfg) -> (Vec<String>, Vec<String>) {
    let f = &am.filters;
    if am.test_mode || !am.enabled || !f.words.use_discord_automod {
        return Default::default();
    }
    (blacklist_words(f), f.words.regex.as_slice().to_vec())
}

/// Whether a rule that Brim's sync wrote is left from when the guild used it.
async fn rule_left(app: &App, guild: u64) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM automod_rule_approved WHERE guild_id = $1 AND approved_by = $2)",
    )
    .bind(guild as i64)
    .bind(app.me.get() as i64)
    .fetch_one(&app.pool)
    .await
}

/// Keeps the native Discord AutoMod keyword rule in step with the saved word lists.
/// Runs while the guild uses the rule, and once more after it stopped, to turn the rule off: the
/// approval of Brim's last sync says that the rule can still be on.
/// A failed sync alerts the mod log; the local filter reads every word anyway. `quiet`: a check no
/// save or rule change asked for, whose failure would post again at each start, so only Brim's
/// own log has it.
pub async fn sync_discord_rule(app: &App, guild: u64, quiet: bool) {
    let run = async {
        let cfg = app.cfg(guild).await?;
        let used = cfg.automod.filters.words.use_discord_automod;
        if used || rule_left(app, guild).await? {
            let roles = word_exempt_roles(app, guild).await?;
            // A quiet sync leaves the cut unreported, so the next save still reports it.
            if let Some(cut) = (used && !quiet).then(|| newly_cut(guild, &roles)).flatten() {
                let log = cut_log(&cut);
                if let Err(e) = send_log(app, guild, LogKind::AutoMod, log).await {
                    tracing::warn!(?e, guild, "could not log the cut exemptions");
                }
            }
            let (words, regex) = rule_lists(&cfg.automod);
            let rule = app
                .api
                .sync_keyword_rule(guild, &words, &regex, &roles)
                .await?;
            // The rule as written from Brim's own config and permits: the sync owns every
            // field that decides a hit, so approving what Discord returns is right.
            if let Some(rule) = rule {
                brim_automod::discord_api::approve_rule(
                    &app.pool,
                    guild as i64,
                    &rule,
                    app.me.get() as i64,
                )
                .await?;
            }
            if !used {
                sqlx::query(
                    "DELETE FROM automod_rule_approved WHERE guild_id = $1 AND approved_by = $2",
                )
                .bind(guild as i64)
                .bind(app.me.get() as i64)
                .execute(&app.pool)
                .await?;
            }
        }
        anyhow::Ok(())
    };
    let Err(e) = run.await else { return };
    if let Some(secs) = crate::http_err::wait_secs(&e) {
        // Discord takes it later: no failure to tell anyone of.
        let at = now_ms() / 1000 + i64::from(secs);
        let later = brim_core::jobs::enqueue_once(&app.pool, guild as i64, "keyword_rule_sync", at);
        match later.await {
            Ok(()) => return,
            Err(e) => tracing::warn!(?e, guild, "queueing the keyword rule sync failed"),
        }
    }
    tracing::warn!(?e, guild, "syncing the Discord AutoMod rule failed");
    if quiet {
        return;
    }
    let log = sync_failed_log(&e);
    if let Err(e) = send_log(app, guild, LogKind::AutoMod, log).await {
        tracing::warn!(?e, guild, "could not log the failed Discord AutoMod sync");
    }
}

/// The log of the permit roles the keyword rule leaves out.
pub(crate) fn cut_log(cut: &[String]) -> Log {
    let roles = cut
        .iter()
        .map(|r| format!("<@&{r}>"))
        .collect::<Vec<_>>()
        .join(", ");
    Log::new("Discord AutoMod Exemptions Cut", ORANGE)
        .text(&format!(
            "Discord exempts at most {MAX_EXEMPT_ROLES} roles from a rule, so the keyword rule leaves out the lowest-ranked permit roles exempt from the word filter. Brim's own word filter still exempts them."
        ))
        .line("Left out", &roles)
        .var("roles", &roles)
}

/// The log of a failed sync of the keyword rule.
pub(crate) fn sync_failed_log(e: &anyhow::Error) -> Log {
    let error = crate::http_err::why(e);
    Log::new("Discord AutoMod Sync Failed", RED)
        .line("Error", &error)
        .text("Brim's own word filter still checks every blacklisted word.")
        .var("error", &error)
}

/// Discord's cap on a rule's exempt roles.
const MAX_EXEMPT_ROLES: usize = 20;

/// The roles past [`MAX_EXEMPT_ROLES`] when they differ from the ones last reported for `guild`.
fn newly_cut(guild: u64, roles: &[String]) -> Option<Vec<String>> {
    static LAST: std::sync::LazyLock<
        std::sync::Mutex<std::collections::HashMap<u64, Vec<String>>>,
    > = std::sync::LazyLock::new(Default::default);
    let cut = roles.get(MAX_EXEMPT_ROLES..).unwrap_or_default().to_vec();
    let mut last = LAST.lock().unwrap();
    if last.get(&guild).map_or(cut.is_empty(), |l| *l == cut) {
        return None;
    }
    last.insert(guild, cut.clone());
    (!cut.is_empty()).then_some(cut)
}

/// The roles Discord's keyword rule exempts: those whose permits are exempt from the word filter
/// (`words` or `all`), as Brim's own filter exempts them, and that still exist and may carry a
/// permit, highest permit rank first (Discord takes only [`MAX_EXEMPT_ROLES`]). Owner, EO and TA
/// are users, not roles, so Discord cannot exempt them.
async fn word_exempt_roles(app: &App, guild: u64) -> Result<Vec<String>> {
    let gid = Id::new(guild);
    let info = app.guild_info(gid).await?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT r.role_id FROM permit_roles r JOIN permits p ON p.id = r.permit_id
         WHERE p.guild_id = $1 AND p.whitelist && '{words,all}' AND NOT EXISTS (
           SELECT 1 FROM unpermittable_roles u WHERE u.guild_id = $1 AND u.role_id = r.role_id)
         -- A permit belongs to user ids: one nobody is listed in whitelists nobody.
         AND EXISTS (SELECT 1 FROM permit_members m WHERE m.permit_id = p.id)
         GROUP BY r.role_id ORDER BY max(p.rank) DESC, r.role_id",
    )
    .bind(guild as i64)
    .fetch_all(&app.pool)
    .await?;
    Ok(ids
        .into_iter()
        .filter_map(|r| Id::<RoleMarker>::new_checked(r as u64))
        .filter(|r| info.roles.contains_key(r) && !info.unpermittable.contains(r))
        .map(|r| r.to_string())
        .collect())
}

/// Someone changed or deleted the bot's keyword rule in Discord: it is synced back (at most once a
/// minute per guild, so a rule Discord stores differently cannot loop; a change inside the minute
/// gets one sync at its end). The bot's own update matches the lists and changes nothing.
pub(crate) async fn on_rule_change(
    app: &App,
    rule: &twilight_model::guild::auto_moderation::AutoModerationRule,
    deleted: bool,
) {
    use brim_automod::discord_api::{is_keyword_rule, rule_matches};
    if !is_keyword_rule(&rule.name) {
        return;
    }
    let guild = rule.guild_id.get();
    let Ok(cfg) = app.cfg(guild).await else {
        return;
    };
    let f = &cfg.automod.filters;
    if !f.words.use_discord_automod {
        return;
    }
    let (words, regex) = rule_lists(&cfg.automod);
    // A failed read counts as changed: the sync below reads again and logs a failure.
    let same = match word_exempt_roles(app, guild).await {
        Ok(roles) => {
            serde_json::to_value(rule).is_ok_and(|r| rule_matches(&words, &regex, &roles, &r))
        }
        Err(_) => false,
    };
    if !deleted && same {
        return;
    }
    if let Some(wait_ms) = rule_sync_gate(guild, now_ms(), false) {
        // One sync at the window's end, so the last change in it is not left standing.
        let at = now_ms() / 1000 + (wait_ms + 999) / 1000;
        let queued =
            brim_core::jobs::enqueue_once(&app.pool, guild as i64, "keyword_rule_sync", at).await;
        if let Err(e) = queued {
            tracing::warn!(?e, guild, "queueing the keyword rule sync failed");
        }
        return;
    }
    sync_discord_rule(app, guild, false).await;
}

/// Window between two syncs of the keyword rule after a Discord-side change.
const RULE_SYNC_GAP_MS: i64 = 60_000;

/// None: a sync may run now (recorded). Some(ms): one ran less than [`RULE_SYNC_GAP_MS`] ago,
/// and the window ends in `ms`.
/// `force` records a sync whatever the window (the held sync runs on time even with clock skew).
fn rule_sync_gate(guild: u64, now: i64, force: bool) -> Option<i64> {
    static LAST: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, i64>>> =
        std::sync::LazyLock::new(Default::default);
    let mut last = LAST.lock().unwrap();
    if let Some(&t) = last
        .get(&guild)
        .filter(|&&t| !force && now - t < RULE_SYNC_GAP_MS)
    {
        return Some(t + RULE_SYNC_GAP_MS - now);
    }
    if last.len() > 10_000 {
        last.clear();
    }
    last.insert(guild, now);
    None
}

/// Seconds over which [`queue_rule_syncs`] spreads its syncs, so many servers do not reach
/// Discord's rate limit at once.
const RULE_SYNC_SPREAD_SECS: i64 = 300;

/// Queues one `keyword_rule_sync` job per server that uses the keyword rule, or has one left on from
/// before: a word list or a switch saved while Brim did not listen was never announced. The sync
/// writes only a rule that differs, and is quiet.
pub(crate) async fn queue_rule_syncs(app: &App) -> Result<()> {
    sqlx::query(
        "INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at)
         SELECT c.guild_id, 'keyword_rule_sync', jsonb_build_object('quiet', true),
                now() + make_interval(secs => ((c.guild_id >> 22) % $1)::float8)
         FROM ((SELECT DISTINCT ON (guild_id) guild_id, config FROM guild_config
                ORDER BY guild_id, version DESC)
               -- A server that deleted its data has a rule to turn off and no settings.
               UNION ALL
               SELECT DISTINCT guild_id, '{}'::jsonb FROM automod_rule_approved a
               WHERE approved_by = $2
                 AND NOT EXISTS (SELECT 1 FROM guild_config g WHERE g.guild_id = a.guild_id)) c
         WHERE (c.config #>> '{automod,filters,words,use_discord_automod}' = 'true'
                OR EXISTS (SELECT 1 FROM automod_rule_approved r
                           WHERE r.guild_id = c.guild_id AND r.approved_by = $2))
           AND NOT EXISTS (SELECT 1 FROM guild_left l WHERE l.guild_id = c.guild_id)
           AND NOT EXISTS (SELECT 1 FROM scheduled_jobs j
                           WHERE j.guild_id = c.guild_id AND j.kind = 'keyword_rule_sync'
                             AND (j.waiting OR j.locked_until IS NULL OR j.locked_until < now()))",
    )
    .bind(RULE_SYNC_SPREAD_SECS)
    .bind(app.me.get() as i64)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// Job `keyword_rule_sync`: the sync a change inside the window was held for, or the one of a
/// start ([`queue_rule_syncs`]). It opens a new window.
pub(crate) async fn rule_sync_job(app: &App, guild: u64, payload: &serde_json::Value) {
    rule_sync_gate(guild, now_ms(), true);
    sync_discord_rule(app, guild, payload["quiet"] == true).await;
}

pub(crate) async fn warn_actions(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    uid: Id<UserMarker>,
) -> Result<bool> {
    let added = cfg.misc.warn_base_points;
    let Some((text, timed_out)) =
        commands::apply_warn_actions(app, &cfg.misc, gid, uid, added, None).await?
    else {
        return Ok(false);
    };
    let log = warn_action_log(uid.get(), &text);
    // The caller still records the strike for a timeout when the log fails.
    if let Err(e) = send_log(app, gid.get(), LogKind::AutoMod, log).await {
        tracing::warn!(?e, "warn action log failed");
    }
    Ok(timed_out)
}

pub(crate) fn warn_action_log(uid: u64, result: &str) -> Log {
    Log::new("Warn Action", ORANGE)
        .user("Member", uid)
        .line("Result", result)
        .var("member", &brim_logging::embed::user(uid))
        .var("result", result)
}

/// Custom plus unicode emoji; a ZWJ sequence counts per symbol.
pub(crate) fn count_emojis(s: &str) -> usize {
    let unicode = s
        .chars()
        .filter(|c| matches!(*c as u32, 0x1F300..=0x1FAFF | 0x2600..=0x27BF | 0x2B50 | 0x2B55 | 0x231A..=0x231B | 0x23E9..=0x23F3))
        .count();
    unicode + s.matches("<:").count() + s.matches("<a:").count()
}

/// Names with fancy Unicode, lookalikes and leetspeak folded to plain letters, for the username filter.
pub(crate) async fn action_failed(
    app: &App,
    gid: Id<GuildMarker>,
    user: u64,
    action: &str,
    e: &anyhow::Error,
) {
    let log = action_failed_log(user, action, e);
    if let Err(e) = send_log(app, gid.get(), LogKind::AutoMod, log).await {
        tracing::warn!(?e, "could not log the failed automod action");
    }
}

pub(crate) fn action_failed_log(user: u64, action: &str, e: &anyhow::Error) -> Log {
    let error = crate::http_err::why(e);
    Log::new("Automod Action Failed", RED)
        .user("Member", user)
        .line("Action", &format!("`{action}`"))
        .line("Error", &error)
        .var("member", &brim_logging::embed::user(user))
        .var("kind", action)
        .var("error", &error)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_sync_gate_holds_a_change_for_the_window_end() {
        let g = 9_100_000_001;
        assert_eq!(rule_sync_gate(g, 1_000, false), None);
        assert_eq!(rule_sync_gate(g, 21_000, false), Some(40_000));
        assert_eq!(rule_sync_gate(g, 61_000, true), None, "the held sync runs");
        assert_eq!(
            rule_sync_gate(g, 62_000, false),
            Some(59_000),
            "and opens a new window"
        );
        assert_eq!(rule_sync_gate(g, 121_000, false), None);
    }

    #[test]
    fn exemptions_past_the_cap_are_reported_once() {
        let g = 9_100_000_002;
        let roles = |n: usize| (0..n).map(|i| i.to_string()).collect::<Vec<_>>();
        assert_eq!(newly_cut(g, &roles(20)), None);
        assert_eq!(
            newly_cut(g, &roles(22)),
            Some(vec!["20".into(), "21".into()])
        );
        assert_eq!(newly_cut(g, &roles(22)), None, "once");
        assert_eq!(newly_cut(g, &roles(20)), None);
        assert_eq!(newly_cut(g, &roles(21)), Some(vec!["20".into()]));
    }

    #[test]
    fn with_msg_adds_the_trigger_once() {
        assert_eq!(with_msg(Some(vec![(1, 2)]), Some((1, 2))), [(1, 2)]);
        assert_eq!(with_msg(Some(vec![(1, 2)]), Some((1, 3))), [(1, 2), (1, 3)]);
        assert_eq!(with_msg(None, None), []);
    }

    #[test]
    fn disabled_filters_lose_their_weight() {
        let mut am = AutomodCfg::default();
        am.filters.emojis.enabled = true;
        am.filters.invites.enabled = true;
        am.filters.zalgo.enabled = false;
        am.filters.regular.enabled = false;
        am.filters.mentions.enabled = false;
        let h = enabled_weights(&am);
        assert_eq!((h.zalgo, h.base, h.per_everyone), (0.0, 0.0, 0.0));
        assert_eq!(h.per_emoji, HeatCfg::default().per_emoji);
        am.anti_spam = false;
        let h = enabled_weights(&am);
        assert_eq!((h.per_emoji, h.invite), (0.0, HeatCfg::default().invite));
    }

    #[test]
    fn emojis_count_unicode_and_custom() {
        assert_eq!(count_emojis("hi 😀🔥 <:a:1> <a:b:2> ok"), 4);
        assert_eq!(count_emojis("plain text"), 0);
    }

    #[test]
    fn biggest_part_picks_the_filter() {
        let mut f = FiltersCfg::default();
        f.zalgo.action = Some(FilterAction::Ban);
        f.invites.action = Some(FilterAction::Kick);
        let pick = |parts| {
            tripped_filter(&Breakdown { parts }, &f, false)
                .unwrap()
                .0
                .action
        };
        assert_eq!(
            pick(vec![("message", 18.0), ("zalgo", 40.0)]),
            Some(FilterAction::Ban)
        );
        assert_eq!(
            pick(vec![("message", 18.0), ("invites", 100.0)]),
            Some(FilterAction::Kick)
        );
        // A tie with the crowd's similarity part pushed later: the instant filter wins.
        assert_eq!(
            pick(vec![("invites", 100.0), ("similarity", 100.0)]),
            Some(FilterAction::Kick)
        );
    }
}

#[cfg(test)]
#[path = "automod_tests.rs"]
pub(crate) mod more_tests;
