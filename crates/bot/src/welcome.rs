//! Thank-you message posted once when the bot joins a server, and data deletion after it leaves.
use anyhow::Result;
use twilight_model::{
    channel::{
        message::component::{ActionRow, Button, ButtonStyle, Component},
        ChannelType,
    },
    gateway::payload::incoming::{GuildCreate, GuildDelete},
    guild::audit_log::AuditLogEventType,
    id::{
        marker::{GuildMarker, UserMarker},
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
    tokio::spawn(async move {
        if let Err(e) = brim_automod::discord_api::save_icon(&db, &http, gid.get(), &h).await {
            tracing::warn!(?e, guild = gid.get(), "saving the server icon failed");
        }
    });
}

pub async fn on_guild_create(app: &App, ev: &GuildCreate) -> Result<()> {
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
    crate::joingate::queue_missed_joins(app, g.id).await;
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
    let fresh = g
        .joined_at
        .is_some_and(|t| t.as_secs() > crate::app::now_secs() - FRESH_SECS);
    if !fresh {
        return Ok(());
    }
    let (new,): (bool,) = sqlx::query_as(
        "WITH i AS (INSERT INTO welcomed_guilds (guild_id) VALUES ($1)
                    ON CONFLICT DO NOTHING RETURNING 1)
         SELECT EXISTS (SELECT 1 FROM i)",
    )
    .bind(g.id.get() as i64)
    .fetch_one(&app.pool)
    .await?;
    let channel = g.system_channel_id.or_else(|| {
        g.channels
            .iter()
            .find(|c| c.kind == ChannelType::GuildText)
            .map(|c| c.id)
    });
    if !new {
        return Ok(());
    }

    let dashboard = std::env::var("DASHBOARD_URL")
        .ok()
        .filter(|u| !u.is_empty());
    let mut links = vec![];
    if let Some(url) = &dashboard {
        links.push(link("Setup wizard", wizard_url(url, g.id)));
    }
    links.push(support());
    let wizard = match &dashboard {
        Some(url) => format!(
            "You can set the bot up in the [dashboard]({}).",
            wizard_url(url, g.id)
        ),
        None => "Ask the bot owner for the dashboard link to set it up.".into(),
    };
    let vars = [("guild.name", g.name.as_str()), ("setup", wizard.as_str())];
    let embeds = [crate::reply::bot_embed_for(app, g.id, "welcome.added", &vars).await];
    // Discord rejects an empty action row.
    let rows: Vec<Component> = if links.is_empty() {
        vec![]
    } else {
        vec![Component::ActionRow(ActionRow {
            id: None,
            components: links,
        })]
    };
    // Tell whoever added the bot, and fall back to the server when their DMs are closed.
    if let Some(adder) = bot_adder(app, g.id, app.me).await {
        let dm = async {
            let ch = app
                .http
                .create_private_channel(adder)
                .await?
                .model()
                .await?;
            app.http
                .create_message(ch.id)
                .embeds(&embeds)
                .components(&rows)
                .await?;
            anyhow::Ok(())
        };
        if dm.await.is_ok() {
            return Ok(());
        }
    }
    let Some(channel) = channel else {
        return Ok(());
    };
    app.http
        .create_message(channel)
        .embeds(&embeds)
        .components(&rows)
        .await?;
    Ok(())
}

/// Who added `bot`, from the audit log; None when there is no entry or the lookup fails.
pub async fn bot_adder(
    app: &App,
    gid: Id<GuildMarker>,
    bot: Id<UserMarker>,
) -> Option<Id<UserMarker>> {
    find_bot_adder(app, gid, bot).await.ok().flatten()
}

/// [`bot_adder`] for the unauthorized-bot filter: a failed lookup or a missing entry (the
/// audit log can lag the join) is tried once more after 1.5 s; Err when that fails too, and the
/// caller blocks the bot.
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
    #[test]
    fn wizard_link_uses_hash_route() {
        assert_eq!(
            super::wizard_url("https://d.example/", 5),
            "https://d.example/#/5/wizard"
        );
    }
}
