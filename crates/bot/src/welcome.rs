//! The setup message sent once when the bot joins a server, and data deletion after it leaves.
use anyhow::Result;
use serde_json::{json, Value};
use twilight_http::request::{Method, RequestBuilder};
use twilight_model::{
    channel::{
        message::component::{ActionRow, Button, ButtonStyle, Component},
        ChannelType,
    },
    gateway::payload::incoming::{GuildCreate, GuildDelete},
    guild::{audit_log::AuditLogEventType, Guild},
    id::{
        marker::{ChannelMarker, GuildMarker, UserMarker},
        Id,
    },
};

use crate::app::App;
use twilight_model::gateway::ShardId;

/// Only a join in the last two minutes counts, so the GuildCreate burst at startup stays quiet.
pub(crate) const FRESH_SECS: i64 = 120;

/// The dashboard routes by URL hash, so a path like `/guilds/<id>` would 404.
fn wizard_url(base: &str, guild: impl std::fmt::Display) -> String {
    format!("{}/#/{guild}/wizard", base.trim_end_matches('/'))
}

/// The link button to Brim's support server.
pub(crate) fn support() -> Component {
    link(brim_core::SUPPORT_NAME, brim_core::SUPPORT_INVITE.into())
}

pub(crate) fn link(label: &str, url: String) -> Component {
    Component::Button(brim_logging::emoji::LINK.on(Button {
        id: None,
        custom_id: None,
        disabled: false,
        emoji: None,
        label: Some(label.into()),
        style: ButtonStyle::Link,
        url: Some(url),
        sku_id: None,
    }))
}

/// Starts the 30-day countdown when the bot is removed; an outage (`unavailable`) is not a removal.
pub async fn on_guild_delete(app: &App, ev: &GuildDelete) -> Result<()> {
    if ev.unavailable != Some(true) {
        sqlx::query("INSERT INTO guild_left (guild_id) VALUES ($1) ON CONFLICT DO NOTHING")
            .bind(ev.id.get() as i64)
            .execute(&app.pool)
            .await?;
    }
    Ok(())
}

/// Starts the countdown for servers that removed the bot while it was offline. `Ready` lists
/// every server of its shard.
pub async fn on_ready(
    app: &App,
    ev: &twilight_model::gateway::payload::incoming::Ready,
) -> Result<()> {
    tracing::info!(guilds = ev.guilds.len(), "gateway ready");
    let ids: Vec<i64> = ev.guilds.iter().map(|g| g.id.get() as i64).collect();
    // Before the first await: a second `Ready` meanwhile adds to the floor, never replaces it.
    // Only this shard's servers: another shard's `Ready` brings the others.
    let floor: Vec<(u64, u64)> = {
        let mut f = app.audit_floor.lock().unwrap();
        let mine: Vec<u64> = f
            .keys()
            .copied()
            .filter(|g| on_shard(*g, ev.shard))
            .collect();
        mine.into_iter()
            .filter_map(|g| f.remove_entry(&g))
            .collect()
    };
    let (shard, total) = ev.shard.map_or((0, 1), |s| (s.number(), s.total()));
    sqlx::query(
        "INSERT INTO guild_left (guild_id) SELECT guild_id FROM guild_config \
         WHERE guild_id <> ALL($1) AND (guild_id >> 22) % $3 = $2 \
         UNION SELECT guild_id FROM guild_owners WHERE guild_id <> ALL($1) AND (guild_id >> 22) % $3 = $2 \
         ON CONFLICT DO NOTHING",
    )
    .bind(&ids)
    .bind(i64::from(shard))
    .bind(i64::from(total))
    .execute(&app.pool)
    .await?;
    // The guild_owners rows stay, so an owner change while the bot was out is caught at the
    // next GuildCreate.
    // A new session (not a resume) or a restart gets no replay of the audit entries made in the
    // gap: anti-nuke reads them from the audit log. The floor was noted before this task ran.
    let (todo, gone): (Vec<(u64, u64)>, Vec<_>) = floor
        .into_iter()
        .partition(|(g, _)| ids.contains(&(*g as i64)));
    {
        let mut pinned = app.audit_pinned.lock().unwrap();
        for (g, _) in gone {
            pinned.remove(&g);
        }
    }
    crate::audit_catchup::catch_up_retrying(app, todo).await;
    // The reactions made while Brim was away: the catch-up of each server with a reaction menu.
    if let Err(e) = crate::reaction_roles::on_ready(app, ev.shard).await {
        tracing::warn!(?e, "queueing the reaction role catch-up failed");
    }
    Ok(())
}

/// In the gateway loop, before the `Ready` task is spawned: where each guild's catch-up starts.
/// Taken later, a live entry right after `Ready` could raise it past the gap.
/// A gap not read yet (its catch-up still retrying, or failed) keeps its older start, here and in
/// what `flush_audit` saves (`audit_pinned`), so neither a reconnect nor a restart skips it.
pub fn note_ready(app: &App, shard: Option<ShardId>) {
    let seen = app.last_audit.lock().unwrap().clone();
    let mut pinned = app.audit_pinned.lock().unwrap();
    let mut floor = app.audit_floor.lock().unwrap();
    for (g, last) in seen.into_iter().filter(|(g, _)| on_shard(*g, shard)) {
        let start = pinned.get(&g).map_or(last, |p| (*p).min(last));
        let f = floor.entry(g).or_insert(start);
        *f = (*f).min(start);
        pinned.insert(g, *f);
    }
}

/// Whether Discord sends `guild`'s events to `shard` (none: the only shard).
pub fn on_shard(guild: u64, shard: Option<ShardId>) -> bool {
    shard.is_none_or(|s| (guild >> 22) % u64::from(s.total()) == u64::from(s.number()))
}

/// Members already in voice, so their next move is not logged or counted as a join. Called first
/// in the event's task, before any await, so voice updates handled after it are not wiped.
pub fn seed_voice(app: &App, ev: &GuildCreate) {
    if let GuildCreate::Available(g) = ev {
        let in_voice = g.voice_states.iter();
        let in_voice = in_voice.filter_map(|v| Some((v.user_id, v.channel_id?)));
        let mut logger = app.logger.lock().unwrap();
        logger.seed_voice(g.id, in_voice);
        logger.seed(g);
    }
}

/// Keeps Brim's copy of the server's current icon: Discord's CDN deletes an icon once it
/// changes, so an anti-nuke revert or a backup restore can only put it back from this copy.
pub fn save_icon(app: &App, gid: Id<GuildMarker>, icon: Option<&twilight_model::util::ImageHash>) {
    let Some(h) = icon else { return };
    let (h, db, http) = (h.to_string(), app.pool.clone(), app.api.client().clone());
    // In the background: a slow CDN download must not hold up the GuildCreate or GuildUpdate work.
    crate::stop::spawn(async move {
        if let Err(e) = brim_automod::discord_api::save_icon(&db, &http, gid.get(), &h).await {
            tracing::warn!(?e, guild = gid.get(), "saving the server icon failed");
        }
    });
}

pub async fn on_guild_create(app: &App, ev: &GuildCreate) -> Result<()> {
    // The joins from here on come as their own events, however long the work below takes.
    let seen = crate::app::now_secs();
    let joined_at = match ev {
        GuildCreate::Available(g) => g.joined_at.map(|t| t.as_secs()),
        GuildCreate::Unavailable(_) => None,
    };
    // Logged, not returned: a DB error here must not skip the re-quarantine below.
    if let Err(e) = crate::data_purge::clear_left(app, ev.id().get() as i64, joined_at).await {
        tracing::warn!(?e, "clearing the server's left mark failed");
    }
    let GuildCreate::Available(g) = ev else {
        return Ok(());
    };
    if let Err(e) = crate::owner::owner_seen(app, g.id, g.owner_id).await {
        tracing::warn!(?e, "noting the server owner failed");
    }
    save_icon(app, g.id, g.icon.as_ref());
    if let Some(n) = g.member_count {
        if let Err(e) = brim_core::stats::members_set(&app.pool, g.id.get() as i64, n as i64).await
        {
            tracing::warn!(?e, "storing the member count failed");
        }
    }
    let complete = g.member_count == Some(g.members.len() as u64);
    if let Err(e) =
        crate::joingate::requarantine_missed(app, g.id, &g.members, complete, None).await
    {
        tracing::warn!(
            ?e,
            "quarantining members who rejoined while the bot was down failed"
        );
    }
    crate::joingate::queue_missed_joins(app, g.id, joined_at, seen).await;
    if let Err(e) = crate::protected::lock_all(app, g.id, &g.channels).await {
        tracing::warn!(?e, "locking the log channels failed");
    }
    if let Err(e) = crate::verify::given::catch_up(app, g.id, None).await {
        tracing::warn!(
            ?e,
            "checking verification roles given while the bot was down failed"
        );
    }
    // After the re-quarantine, so its lookups do not hold that up.
    if let Err(e) = crate::users_only::drop_bots(app, g.id, &g.members).await {
        tracing::warn!(?e, "removing bots from the user-only lists failed");
    }
    // After the re-quarantine too; the roles stored at the last start filter until then.
    if let Err(e) = app.sync_unpermittable(g.id).await {
        tracing::warn!(?e, "reading the roles Discord hands out failed");
    }
    if let Err(e) = crate::native::on_guild_create(app, g.id).await {
        tracing::warn!(?e, "reading the Discord AutoMod rules failed");
    }
    // After the owner check (a handover pauses permits first) and the roles Discord hands out. As
    // a job: the scheduler runs it beside the event loop (it pages every member) and retries it.
    let job = brim_core::jobs::enqueue_once(
        &app.pool,
        g.id.get() as i64,
        "permit_sync",
        crate::app::now_secs(),
    );
    if let Err(e) = job.await {
        tracing::warn!(?e, "queueing the permit sync failed");
    }
    greet(app, g).await
}

/// How many channels [`greet`] tries: each refusal counts towards Discord's limit of bad requests.
const GREET_CHANNELS: usize = 5;

/// How long after a join [`greet`] may still send: a join while the bot was offline counts too.
const GREET_SECS: i64 = 86_400;

/// The job that sends the setup message. Its payload: `owner`, `name` and `channels`, the places
/// when the owner's DMs are closed, best first.
pub(crate) const GREET_JOB: &str = "setup_message";

/// Queues the message with the button to the server's setup page, once for each time Brim is added: not
/// after a restart or an outage, and at most once a day for a server. It goes to the owner, who can
/// always open the setup (the person who added Brim may have no access to the dashboard). When their
/// DMs are closed it goes to the first channel Brim may write in: the channel Discord sends its
/// notices for the server's staff to, the system channel, then the text channels.
async fn greet(app: &App, g: &Guild) -> Result<()> {
    let now = crate::app::now_secs();
    let Some(joined) = g.joined_at.filter(|t| t.as_secs() > now - GREET_SECS) else {
        return Ok(());
    };
    // `sent_at` is never before the join it is for, so the same join never matches twice. The job
    // is written with it: a Discord error or a restart loses neither.
    let mut tx = app.pool.begin().await?;
    let new = sqlx::query(
        "INSERT INTO welcomed_guilds AS w (guild_id, sent_at) VALUES ($1, greatest(now(), to_timestamp($2)))
         ON CONFLICT (guild_id) DO UPDATE SET sent_at = excluded.sent_at
         WHERE w.sent_at < to_timestamp($2) AND w.sent_at < now() - interval '1 day'",
    )
    .bind(g.id.get() as i64)
    .bind(joined.as_secs() as f64)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if new == 0 {
        return Ok(());
    }
    let to = json!({"owner": g.owner_id, "name": g.name, "channels": greet_channels(g)});
    brim_core::jobs::enqueue(&mut *tx, g.id.get() as i64, GREET_JOB, to, now).await?;
    tx.commit().await?;
    Ok(())
}

/// Sends the message of [`greet`]. Only a refusal (closed DMs, no right to write) moves on to the next
/// place: after any other error the message may have arrived.
pub(crate) async fn greet_job(app: &App, gid: Id<GuildMarker>, to: &Value) -> Result<()> {
    let owner: Id<UserMarker> = serde_json::from_value(to["owner"].clone())?;
    let channels: Vec<Id<ChannelMarker>> = serde_json::from_value(to["channels"].clone())?;
    let dashboard = std::env::var("DASHBOARD_URL")
        .ok()
        .filter(|u| !u.is_empty());
    let mut links = vec![];
    if let Some(url) = &dashboard {
        links.push(link("Setup wizard", wizard_url(url, gid)));
    }
    links.push(support());
    let wizard = match &dashboard {
        Some(url) => format!(
            "Log in to the [dashboard]({}) to set it up.",
            wizard_url(url, gid)
        ),
        None => "Ask the bot owner for the dashboard link to set it up.".into(),
    };
    // The name stands in code style: a backtick in it would end that and let a link through.
    let name = to["name"].as_str().unwrap_or_default().replace('`', "'");
    let vars = [("guild.name", name.as_str()), ("setup", wizard.as_str())];
    let (text, embeds) = crate::reply::whole(app, gid, "welcome.added", &vars).await;
    let rows = [Component::ActionRow(ActionRow {
        id: None,
        components: links,
    })];
    // A try whose answer was lost may have sent it: for a few minutes Discord answers the same
    // nonce with the message that is there, and makes no second one.
    let body = json!({"content": text, "embeds": embeds, "components": rows,
        "allowed_mentions": {"parse": []}, "enforce_nonce": true, "nonce": gid.to_string()});
    let post = |channel: Id<ChannelMarker>| {
        let path = format!("channels/{channel}/messages");
        let req = RequestBuilder::raw(Method::Post, path).json(&body).build();
        async move {
            app.http.request::<()>(req?).await?;
            anyhow::Ok(())
        }
    };
    let dm = async {
        let ch = app.http.create_private_channel(owner).await?;
        post(ch.model().await?.id).await
    };
    match dm.await {
        Err(e) if crate::http_err::refused(&e) => {}
        r => return r,
    }
    for channel in channels {
        match post(channel).await {
            Err(e) if crate::http_err::refused(&e) => {}
            r => return r,
        }
    }
    tracing::warn!(guild = gid.get(), "the setup message could not be sent");
    Ok(())
}

/// Where [`greet`] posts when the owner's DMs are closed, best first.
fn greet_channels(g: &Guild) -> Vec<Id<ChannelMarker>> {
    let mut text: Vec<_> = g
        .channels
        .iter()
        .filter(|c| c.kind == ChannelType::GuildText)
        .collect();
    text.sort_by_key(|c| (c.position, c.id));
    let mut out: Vec<Id<ChannelMarker>> = vec![];
    for c in g
        .public_updates_channel_id
        .into_iter()
        .chain(g.system_channel_id)
        .chain(text.iter().map(|c| c.id))
    {
        if !out.contains(&c) {
            out.push(c);
        }
    }
    out.truncate(GREET_CHANNELS);
    out
}

/// Who added `bot`, from the audit log, for the unauthorized-bot filter: a failed lookup or a missing
/// entry (the audit log can lag the join) is tried once more after 1.5 s; Err when that fails too, and
/// the caller blocks the bot.
pub async fn bot_adder_retry(
    app: &App,
    gid: Id<GuildMarker>,
    bot: Id<UserMarker>,
) -> Result<Id<UserMarker>> {
    if let Ok(Some(a)) = find_bot_adder(app, gid, bot).await {
        return Ok(a);
    }
    tokio::time::sleep(std::time::Duration::from_millis(1500)).await;
    find_bot_adder(app, gid, bot)
        .await?
        .ok_or_else(|| anyhow::anyhow!("no audit entry names who added the bot"))
}

/// One audit lookup, bounded: it runs on the join path (PITFALLS: a REST call on the join path).
async fn find_bot_adder(
    app: &App,
    gid: Id<GuildMarker>,
    bot: Id<UserMarker>,
) -> Result<Option<Id<UserMarker>>> {
    let read = async {
        let log = app
            .http
            .audit_log(gid)
            .action_type(AuditLogEventType::BotAdd)
            .limit(10)
            .await?
            .model()
            .await?;
        anyhow::Ok(
            log.entries
                .iter()
                .find(|e| e.target_id.is_some_and(|t| t.get() == bot.get()))
                .and_then(|e| e.user_id),
        )
    };
    tokio::time::timeout(std::time::Duration::from_secs(3), read).await?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::T;

    #[test]
    fn wizard_link_uses_hash_route() {
        assert_eq!(
            wizard_url("https://d.example/", 5),
            "https://d.example/#/5/wizard"
        );
    }

    /// Server 0, joined `ago` seconds ago, with text channels 11 and 12 (12 is first in the list) and
    /// a voice channel; 13 is where Discord sends its staff notices, 14 the system channel.
    fn joined(t: &T, ago: i64) -> Guild {
        let at = chrono::DateTime::from_timestamp(crate::app::now_secs() - ago, 0).unwrap();
        let ch = |id: u64, kind: u8, position: i32| json!({"id": id.to_string(), "type": kind, "name": "c", "position": position});
        serde_json::from_value(json!({
            "afk_timeout": 300, "default_message_notifications": 0, "emojis": [],
            "explicit_content_filter": 0, "features": [], "id": t.g(0).to_string(),
            "joined_at": at.to_rfc3339(), "large": false, "mfa_level": 0, "name": "New Server",
            "nsfw_level": 0, "owner_id": t.owner().to_string(), "preferred_locale": "en-US",
            "premium_progress_bar_enabled": false, "roles": [], "stickers": [],
            "system_channel_flags": 0, "verification_level": 0,
            "public_updates_channel_id": "13", "system_channel_id": "14",
            "channels": [ch(10, 2, 0), ch(11, 0, 5), ch(12, 0, 1), ch(14, 0, 9)],
        }))
        .unwrap()
    }

    /// One message per time Brim is added: the owner gets it, a restart or an outage sends nothing,
    /// and a server that removed Brim and adds it again gets a new one.
    #[tokio::test]
    async fn the_setup_message_goes_to_the_owner_once_per_join() {
        let Some(t) = T::new(131).await else { return };
        let clear = "DELETE FROM welcomed_guilds WHERE guild_id BETWEEN $1 AND $1 + 9";
        t.exec(clear).await;
        let sent = || t.calls("POST /channels/77/messages");
        // Runs the jobs of a join, as the job queue does.
        let run = |g: Guild| {
            let t = &t;
            async move {
                greet(&t.app, &g).await.unwrap();
                let jobs = t.take(GREET_JOB).await;
                for (_, p, _) in &jobs {
                    greet_job(&t.app, g.id, p).await.unwrap();
                }
                jobs.len()
            }
        };
        let n = run(joined(&t, 90_000)).await;
        assert_eq!(n, 0, "a server Brim has been in for more than a day");
        let mut g = joined(&t, 3600);
        g.name = "a` [x](https://x.example)".into();
        t.set(|m| m.fail_message_5xx = true);
        greet(&t.app, &g).await.unwrap();
        let job = t.take(GREET_JOB).await.remove(0).1;
        let r = greet_job(&t.app, g.id, &job).await;
        assert!(r.is_err(), "Discord is down, so the job runs again");
        assert_eq!(t.calls("/messages"), sent(), "no channel instead of the DM");
        t.set(|m| {
            m.fail_message_5xx = false;
            m.log.clear();
        });
        greet_job(&t.app, g.id, &job).await.unwrap();
        assert_eq!(
            run(g.clone()).await,
            0,
            "a second GuildCreate of the same join"
        );
        assert_eq!(sent(), 1);
        assert_eq!(t.calls("a' [x]"), 1, "the name stays in its code style");
        // A second try after a lost answer: Discord gives back the message that is there.
        let nonce = format!(r#""enforce_nonce":true,"nonce":"{}""#, g.id);
        assert!(t.calls(&nonce) >= 1, "sent twice when an answer is lost");
        run(joined(&t, -5)).await;
        assert_eq!(sent(), 1, "removed and added again the same day");
        t.exec("UPDATE welcomed_guilds SET sent_at = now() - interval '25 hours' WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        run(g).await;
        assert_eq!(sent(), 2, "added again another day");
        assert_eq!(t.calls("/messages"), 2, "nothing in the server's channels");
        t.exec(clear).await;
        t.cleanup().await;
    }

    /// Closed DMs: the first channel Brim may write in, the staff's own before a public one.
    #[tokio::test]
    async fn closed_dms_send_the_setup_message_to_one_channel() {
        let Some(t) = T::new(132).await else { return };
        let clear = "DELETE FROM welcomed_guilds WHERE guild_id BETWEEN $1 AND $1 + 9";
        t.exec(clear).await;
        let g = joined(&t, 1);
        let ids: Vec<u64> = greet_channels(&g).iter().map(|c| c.get()).collect();
        assert_eq!(ids, [13, 14, 12, 11], "each once, no voice channel");
        t.set(|m| {
            m.dms_closed = true;
            m.fail_channels.extend([13, 14]);
        });
        greet(&t.app, &g).await.unwrap();
        let job = t.take(GREET_JOB).await.remove(0).1;
        greet_job(&t.app, g.id, &job).await.unwrap();
        assert_eq!(t.calls("POST /channels/12/messages"), 1);
        assert_eq!(t.calls("POST /channels/11/messages"), 0);
        t.exec(clear).await;
        t.cleanup().await;
    }
}
