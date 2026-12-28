#![cfg_attr(not(test), warn(clippy::print_stdout, clippy::dbg_macro))]

mod activity;
#[cfg(test)]
mod answer_texts_tests;
mod antinuke;
mod app;
mod app_emojis;
mod appeals;
mod audit_catchup;
mod automod;
mod backup;
mod bans;
mod caps;
mod catch;
mod channel_push;
mod cmdcfg;
mod commands;
mod confirm;
#[cfg(test)]
mod d3_texts_tests;
#[cfg(test)]
mod d4_texts_tests;
#[cfg(test)]
mod d5_texts_tests;
#[cfg(test)]
mod d7_texts_tests;
mod data_purge;
mod datareq;
mod deadroles;
mod dehoist;
mod deletes;
mod discord_edit;
mod discord_health;
mod events;
mod exempt_roles;
mod feeds;
mod form_channel;
mod forms;
mod forms_dm;
mod gap;
mod general;
mod give_all;
mod give_role;
mod giveaways;
mod greetings;
mod hierarchy;
mod http_err;
mod info;
mod infobtn;
mod invite_cmds;
mod invites;
#[cfg(test)]
mod job_line_tests;
mod joingate;
mod late_logs;
mod layout_import;
#[cfg(test)]
mod left_tests;
mod live;
#[cfg(test)]
mod load_tests;
mod lockdown;
mod make;
mod member_reads;
mod metrics;
#[cfg(test)]
mod mod_texts_tests;
mod modcmds;
mod modslash;
mod modstats;
mod modview;
mod msgbackup;
mod msghooks;
mod msgmenu;
mod msgrules;
mod msgrun;
mod native;
mod nsfw;
#[cfg(test)]
mod outage_tests;
mod owner;
#[cfg(test)]
mod panel_texts_tests;
mod panic;
mod permit_sync;
mod prefix;
mod presence;
mod previews;
mod profile_log;
mod proof;
mod protected;
mod protecting;
mod purge;
mod qr;
#[cfg(test)]
mod quarantine_tests;
mod raiders;
mod reaction_roles;
mod relink;
mod reply;
mod reports;
#[cfg(test)]
mod resume_tests;
mod retention;
mod revert_rows;
#[cfg(test)]
mod scale_tests;
mod scheduler;
mod settings;
mod setup;
mod slash;
mod slowmode;
#[cfg(test)]
mod speed_tests;
mod staff_hoist;
mod sticky;
mod stop;
mod tags;
mod targets;
mod temp_voice;
mod temp_voice_panel;
#[cfg(test)]
mod test_support;
mod tickets;
mod timeout_end;
mod timeout_roles;
mod undo;
mod users_only;
mod verify;
mod voice_nuke;
mod voice_raid;
mod webhooks;
mod welcome;
mod whitelist;

use anyhow::Result;
use brim_core::{config::Config, db};
use std::sync::Arc;
use twilight_gateway::{
    error::{ReceiveMessageError, ReceiveMessageErrorType},
    Event, EventTypeFlags, Intents, Message, Shard, ShardState,
};
use twilight_model::gateway::event::GatewayEventDeserializer;

/// Loads the ids of the application emojis as they are at start; `app_emojis::sync` brings them up
/// to date after.
async fn load_emojis(http: &twilight_http::Client) -> Result<()> {
    let app = http.current_user_application().await?.model().await?.id;
    let list = http.get_application_emojis(app).await?.model().await?;
    brim_logging::emoji::load(list.items.into_iter().map(|e| (e.name, e.id.get())));
    Ok(())
}

/// The application's owner, the team owner for a team app (as the dashboard's `app_owner`).
async fn bot_owner(
    http: &twilight_http::Client,
) -> Option<twilight_model::id::Id<twilight_model::id::marker::UserMarker>> {
    let found = async { anyhow::Ok(http.current_user_application().await?.model().await?) }.await;
    match found {
        Ok(a) => a.team.map(|t| t.owner_user_id).or(a.owner.map(|o| o.id)),
        Err(e) => {
            tracing::warn!(?e, "bot owner unknown, the Raider List cannot exempt them");
            None
        }
    }
}

/// Saves the application's owner, which MCP logins are checked against (migration 4245). An unknown
/// owner (a failed lookup) keeps the row as it is.
async fn save_owner(
    pool: &sqlx::PgPool,
    owner: Option<twilight_model::id::Id<twilight_model::id::marker::UserMarker>>,
) {
    let Some(o) = owner else { return };
    if let Err(e) = sqlx::query(
        "INSERT INTO app_owner (one, user_id) VALUES (true, $1)
         ON CONFLICT (one) DO UPDATE SET user_id = excluded.user_id, at = now()",
    )
    .bind(o.get() as i64)
    .execute(pool)
    .await
    {
        tracing::warn!(?e, "saving the application owner failed");
    }
}

/// How long after the start, and then how often, the bot seals plain webhook tokens.
const SEAL_EVERY: std::time::Duration = std::time::Duration::from_secs(600);

#[tokio::main]
async fn main() -> Result<()> {
    let _log = brim_core::log::init("bot", tracing_subscriber::EnvFilter::from_default_env());
    // `brim migrate`: the one-shot step that runs the migrations and sets the role passwords as the
    // superuser, so the bot itself runs as `brim_bot` (DEPLOY.md "Database roles").
    if std::env::args().nth(1).as_deref() == Some("migrate") {
        db::connect(&std::env::var("DATABASE_URL")?).await?;
        tracing::info!("the database schema and roles are ready");
        return Ok(());
    }

    let cfg = Config::from_env()?;
    let pool = db::connect(&cfg.database_url).await?;
    // `brim unseal-webhooks`: before an older version is installed by hand (DEPLOY.md "Rolling
    // back"), with the bot stopped, so that version can post through the stored webhooks.
    if std::env::args().nth(1).as_deref() == Some("unseal-webhooks") {
        let n =
            brim_core::msgsend::msghook::unseal_all(&pool, cfg.discord_token.as_bytes()).await?;
        tracing::info!(
            n,
            "the webhook tokens are plain; install the older version now"
        );
        return Ok(());
    }
    // One rate limiter for every client: Discord counts the token's requests together.
    let limiter = brim_automod::waits::bot();
    stop::spawn(brim_automod::waits::share(pool.clone(), limiter.clone()));
    let client = || {
        twilight_http::Client::builder()
            .token(cfg.discord_token.clone())
            .ratelimiter(Some(limiter.clone()))
            .build()
    };
    let http = client();
    let me = http.current_user().await?.model().await?.id;
    let version = std::env::var("BRIM_SHA").unwrap_or_else(|_| "dev".into());
    tracing::info!(%version, bot = %me, "starting");
    if let Err(e) = load_emojis(&http).await {
        tracing::warn!(?e, "custom emojis not loaded, using Unicode fallbacks");
    }
    stop::spawn({
        let (http, pool) = (client(), pool.clone());
        async move { app_emojis::sync(&http, &pool).await }
    });
    if let Err(e) = previews::publish(&pool).await {
        tracing::warn!(?e, "saving the dashboard previews failed");
    }
    let bot_owner = bot_owner(&http).await;
    save_owner(&pool, bot_owner).await;
    // Again every hour: a new application owner ends the old owner's MCP logins without a restart.
    {
        let (http, pool) = (client(), pool.clone());
        stop::spawn(async move {
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(3600));
            tick.tick().await;
            loop {
                tick.tick().await;
                save_owner(&pool, crate::bot_owner(&http).await).await;
            }
        });
    }
    let mut app = app::App::new(
        http,
        client(),
        pool,
        brim_automod::discord_api::Api::new(&cfg.discord_token).with_limiter(limiter),
        me,
    );
    app.bot_owner = bot_owner;
    app.seal_key = cfg.discord_token.clone();
    let app = Arc::new(app);
    // Webhook tokens are sealed some minutes after the start, not at once: the updater's automatic
    // rollback to an older version (within about a minute) still finds them plain.
    stop::spawn({
        let app = app.clone();
        async move {
            loop {
                tokio::time::sleep(SEAL_EVERY).await;
                let key = app.seal_key.as_bytes();
                match brim_core::msgsend::msghook::seal_stored(&app.pool, key).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!(n, "sealed the webhook tokens"),
                    Err(e) => {
                        tracing::warn!(?e, "sealing the webhook tokens failed; tried again later")
                    }
                }
            }
        }
    });
    stop::spawn({
        let app = app.clone();
        async move {
            // Without the listener, saved config only applies after a restart, so it never gives up.
            loop {
                if let Err(e) = app.clone().listen_config().await {
                    tracing::error!(?e, "config listener stopped, retrying");
                }
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        }
    });

    if let Err(e) = audit_catchup::load_audit_seen(&app).await {
        tracing::warn!(?e, "loading the last audit entries failed");
    }
    stop::spawn_loop({
        let app = app.clone();
        |pause| audit_catchup::flush_audit_loop(app, pause)
    });
    if let Err(e) = antinuke::seed_windows(&app).await {
        tracing::warn!(
            ?e,
            "restoring the anti-nuke and command limit windows failed"
        );
    }
    if let Err(e) = panic::restore(&app).await {
        tracing::warn!(?e, "restoring panic mode failed");
    }
    if let Err(e) = voice_raid::restore(&app).await {
        tracing::warn!(?e, "restoring voice raids failed");
    }
    if let Err(e) = slowmode::restore(&app).await {
        tracing::warn!(?e, "loading the auto slowmode channels failed");
    }
    stop::spawn({
        let app = app.clone();
        async move {
            if let Err(e) = lockdown::resume(&app).await {
                tracing::warn!(?e, "resuming interrupted locks failed");
            }
            let mut tick = tokio::time::interval(std::time::Duration::from_secs(600));
            loop {
                tick.tick().await;
                if let Err(e) = lockdown::resume_stopped(&app).await {
                    tracing::warn!(?e, "going on with a stopped unlock failed");
                }
            }
        }
    });
    metrics::load_seen(&app.pool).await;
    appeals::load_accepted(&app.pool).await;
    // A new run loads the image model again on first use: an old note is no longer true.
    if let Err(e) =
        brim_core::bot_noted::set(&app.pool, brim_core::bot_noted::NSFW_MODEL, None).await
    {
        tracing::warn!(?e, "clearing the image model note failed");
    }
    channel_push::end_lost(&app).await;
    let moved = async {
        let mut tx = app.pool.begin().await?;
        verify::limit::after_downtime(&mut tx).await?;
        tx.commit().await
    };
    if let Err(e) = moved.await {
        tracing::warn!(
            ?e,
            "moving the verification time limits past the downtime failed"
        );
    }
    stop::spawn(metrics::keep_seen(app.pool.clone()));
    metrics::STARTED.store(app::now_secs() as u64, std::sync::atomic::Ordering::Relaxed);
    stop::spawn(scheduler::listen(app.pool.clone()));
    stop::spawn(scheduler::run(app.clone()));
    stop::spawn(metrics::heartbeat());
    stop::spawn({
        let app = app.clone();
        async move {
            let mut failures = 0;
            loop {
                let loaded = app.sites.refresh().await;
                // The Overview of each server with the filter on says so (W3).
                let empty = app.sites.empty().join(",");
                let noted = (!empty.is_empty()).then_some(empty.as_str());
                if let Err(e) =
                    brim_core::bot_noted::set(&app.pool, brim_core::bot_noted::SITE_LISTS, noted)
                        .await
                {
                    tracing::warn!(?e, "noting the site lists failed");
                }
                let wait = brim_automod::sites::next_refresh(loaded, &mut failures);
                tokio::time::sleep(wait).await;
            }
        }
    });
    stop::spawn(scheduler::run_restore(app.clone()));
    stop::spawn(scheduler::run_protect(app.clone()));
    stop::spawn(scheduler::run_urgent(app.clone()));
    if let Ok(addr) = std::env::var("METRICS_ADDR") {
        stop::spawn({
            let app = app.clone();
            async move {
                if let Err(e) = metrics::serve(app, addr).await {
                    tracing::error!(?e, "metrics server stopped");
                }
            }
        });
    }
    stop::spawn_loop({
        let app = app.clone();
        |pause| events::flush_logs(app, pause)
    });
    stop::spawn_loop({
        let app = app.clone();
        |pause| late_logs::run(app, pause)
    });
    stop::spawn(backup::auto_backup(app.clone()));
    stop::spawn(tickets::auto_close(app.clone()));
    stop::spawn(data_purge::purge_left(app.clone()));
    // CPU the image scan may use: one model run per worker at a time.
    let workers = std::env::var("NSFW_THREADS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1usize)
        .clamp(1, 8);
    for _ in 0..workers {
        stop::spawn(nsfw::run(app.clone()));
    }
    stop::spawn(nsfw::sweep(app.clone()));
    stop::spawn(feeds::run(app.clone()));
    stop::spawn_loop({
        let app = app.clone();
        |pause| msgrun::run(app, pause)
    });

    if let Err(e) = slash::register(&app).await {
        tracing::warn!(?e, "slash command registration failed");
    }

    let intents = Intents::GUILDS
        | Intents::GUILD_MEMBERS
        | Intents::GUILD_MODERATION
        | Intents::AUTO_MODERATION_EXECUTION
        | Intents::AUTO_MODERATION_CONFIGURATION
        | Intents::GUILD_MESSAGES
        | Intents::MESSAGE_CONTENT
        | Intents::GUILD_VOICE_STATES
        | Intents::GUILD_MESSAGE_REACTIONS
        | Intents::GUILD_INVITES
        | Intents::GUILD_SCHEDULED_EVENTS
        | Intents::DIRECT_MESSAGES;
    // Discord asks for one shard per 2,500 servers; a copy in fewer servers gets one.
    let config = twilight_gateway::Config::new(cfg.discord_token, intents);
    let total = match app.http.gateway().authed().await {
        Ok(r) => r.model().await.map_or(1, |i| i.shards.max(1)),
        Err(e) => {
            tracing::warn!(?e, "reading the shard count failed, using one shard");
            1
        }
    };
    let shards: Vec<Shard> = (0..total)
        .map(|i| Shard::with_config(twilight_gateway::ShardId::new(i, total), config.clone()))
        .collect();
    tracing::info!(shards = shards.len(), "connecting");
    stop::spawn({
        let pool = app.pool.clone();
        let senders: Vec<_> = shards.iter().map(Shard::sender).collect();
        async move {
            // Like the config listener: a dashboard change must not wait for the next READY.
            loop {
                if let Err(e) = presence::listen(pool.clone(), &senders).await {
                    if senders.iter().all(|s| s.is_closed()) {
                        break;
                    }
                    tracing::error!(?e, "presence listener stopped, retrying");
                }
                tokio::time::sleep(std::time::Duration::from_secs(5)).await;
            }
        }
    });

    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let mut runs = tokio::task::JoinSet::new();
    for shard in shards {
        runs.spawn(run_shard(app.clone(), shard, stop_rx.clone()));
    }
    // A signal, or a shard that ends (a fatal close such as a bad token), stops them all.
    tokio::select! {
        _ = shutdown_signal() => {}
        _ = runs.join_next() => {}
    }
    // First: the jobs this process holds go back now, and the next process takes them at once.
    // Docker stops the bot after 10 s; the held logs below can take longer (B64).
    brim_core::jobs::stop_claims();
    match brim_core::jobs::give_back(&app.pool).await {
        Ok(n) => tracing::info!(n, "gave the claimed jobs back"),
        Err(e) => tracing::warn!(?e, "giving the claimed jobs back failed"),
    }
    let _ = stop_tx.send(true);
    while runs.join_next().await.is_some() {}
    tracing::info!("shutting down");
    // Every task of this process ends first: none runs on the closed pool, and the logs they
    // queued go out with the held logs below.
    stop::end_all().await;
    events::shutdown(&app).await;
    // After the give back and the held logs: both need the pool.
    app.pool.close().await;
    Ok(())
}

/// One shard's events, in gateway order, until `stop`.
async fn run_shard(
    app: Arc<app::App>,
    mut shard: Shard,
    mut stop: tokio::sync::watch::Receiver<bool>,
) {
    let mut watch = gap::Watch::new(shard.id(), app::now_secs());
    loop {
        let msg = tokio::select! {
            _ = stop.changed() => break,
            m = next_message(&mut shard, &mut watch) => m,
        };
        let Some(msg) = msg else { break };
        if msg.is_err() {
            watch.failed();
        }
        let Some(event) = msg.map_or_else(|e| Some(Err(e)), to_event) else {
            continue;
        };
        match event {
            Ok((event, mut extra)) => {
                if let Some(d) = shard.latency().average() {
                    metrics::LATENCY_MS
                        .store(d.as_millis() as u64, std::sync::atomic::Ordering::Relaxed);
                }
                if let Some(since) = watch.event(&event, app::now_secs()) {
                    let (pool, shard) = (app.pool.clone(), shard.id());
                    let new = matches!(event, Event::Ready(_));
                    stop::spawn(async move {
                        if let Err(e) = verify::limit::stood_still(&pool, since, new, shard).await {
                            tracing::warn!(
                                ?e,
                                "moving the verification time limits past a gap failed"
                            );
                        }
                        gap::over(shard);
                    });
                }
                if let Event::Ready(r) = &event {
                    welcome::note_ready(&app, r.shard);
                    joingate::note_gap(&app, r.shard);
                    let (pool, sender) = (app.pool.clone(), shard.sender());
                    stop::spawn(async move {
                        if let Err(e) = presence::apply(&pool, std::slice::from_ref(&sender)).await
                        {
                            tracing::warn!(?e, "setting the bot presence failed");
                        }
                    });
                }
                match &event {
                    Event::GuildDelete(g) if g.unavailable == Some(true) => {
                        joingate::gap_raid(&app, g.id, automod::now_ms());
                    }
                    Event::GuildCreate(g) => {
                        use twilight_model::gateway::payload::incoming::GuildCreate;
                        let here = matches!(**g, GuildCreate::Available(_));
                        if here && gap::server_back(g.id(), app::now_secs()) {
                            let (pool, gid) = (app.pool.clone(), g.id());
                            stop::spawn(
                                async move { verify::limit::server_back(&pool, gid).await },
                            );
                        }
                    }
                    _ => {}
                }
                // In gateway order, before the event's own task: the tracker needs that order.
                extra.was = live::observe(&app, &event);
                invites::observe(&app, &event);
                tokio::spawn(events::handle(app.clone(), event, extra));
            }
            Err(e) => {
                tracing::warn!(?e, "gateway error");
                if let ReceiveMessageErrorType::Deserializing { event } = e.kind() {
                    live::unread(&app, event);
                }
                metrics::GATEWAY_ERRORS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
        }
    }
}

/// The next websocket message. Read raw (not `next_event`) so `to_event` sees the JSON before twilight parses it.
/// A connection can break with no close message. twilight then connects again and says nothing, so
/// `watch` hears it from the shard's state.
async fn next_message(
    shard: &mut Shard,
    watch: &mut gap::Watch,
) -> Option<Result<Message, ReceiveMessageError>> {
    use futures_util::Stream;
    std::future::poll_fn(|cx| {
        let next = std::pin::Pin::new(&mut *shard).poll_next(cx);
        if next.is_pending() && matches!(shard.state(), ShardState::Disconnected { .. }) {
            watch.failed();
        }
        next
    })
    .await
}

/// What twilight-gateway 0.18 `next_event` does with one message (`stream.rs`), plus the raw spam flag.
/// None: an event type or opcode twilight skips.
fn to_event(msg: Message) -> Option<Result<(Event, events::Extra), ReceiveMessageError>> {
    match msg {
        Message::Close(frame) => Some(Ok((Event::GatewayClose(frame), events::Extra::default()))),
        Message::Text(json) => {
            let extra = events::Extra {
                spammer: spam_flag(&json),
                was: None,
            };
            twilight_gateway::parse(json, EventTypeFlags::all())
                .transpose()
                .map(|r| r.map(|e| (e.into(), extra)))
        }
    }
}

/// Discord's undocumented "likely spammer" user flag (`1 << 20`) of the member on a
/// GUILD_MEMBER_ADD frame, or of the author on a MESSAGE_CREATE frame (Auto Mod's suspicion part).
/// twilight's `UserFlags` drops unknown bits, so it is read from the raw JSON.
fn spam_flag(json: &str) -> bool {
    #[derive(serde::Deserialize)]
    struct Frame {
        d: Data,
    }
    #[derive(serde::Deserialize)]
    struct Data {
        #[serde(alias = "author")]
        user: User,
    }
    #[derive(serde::Deserialize)]
    struct User {
        public_flags: Option<u64>,
    }
    // Cheap checks first: every frame passes here. Only joins, and messages where some user has
    // the flag, get parsed. twilight's own scan, so whitespace or key order Discord might send
    // does not hide a join.
    let kind =
        GatewayEventDeserializer::from_json(json).and_then(|d| d.event_type().map(String::from));
    match kind.as_deref() {
        Some("GUILD_MEMBER_ADD") => {}
        Some("MESSAGE_CREATE") if flag_in_text(json) => {}
        _ => return false,
    }
    serde_json::from_str::<Frame>(json)
        .is_ok_and(|f| f.d.user.public_flags.unwrap_or(0) & brim_automod::join::SPAMMER_FLAG != 0)
}

/// Some `"public_flags":N` in the frame has the spammer bit, read without parsing the frame.
fn flag_in_text(json: &str) -> bool {
    const KEY: &str = "\"public_flags\":";
    json.match_indices(KEY).any(|(i, _)| {
        let n: String = json[i + KEY.len()..]
            .trim_start()
            .chars()
            .take_while(char::is_ascii_digit)
            .collect();
        n.parse::<u64>()
            .is_ok_and(|n| n & brim_automod::join::SPAMMER_FLAG != 0)
    })
}

/// Resolves on Ctrl-C or, on Unix, SIGTERM (what `docker stop` sends).
async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn join(flags: &str) -> String {
        format!(
            r#"{{"op":0,"s":5,"t":"GUILD_MEMBER_ADD","d":{{"guild_id":"1","joined_at":"2026-01-01T00:00:00.000000+00:00","roles":[],"deaf":false,"mute":false,"flags":0,"user":{{"id":"2","username":"a","discriminator":"0","avatar":null{flags}}}}}}}"#
        )
    }

    #[test]
    fn spam_flag_reads_bit_20() {
        assert!(spam_flag(&join(r#","public_flags":1048576"#)));
        assert!(spam_flag(&join(r#","public_flags":1048832"#)));
        assert!(!spam_flag(&join(r#","public_flags":0"#)));
        assert!(!spam_flag(&join(r#","public_flags":256"#)));
        assert!(!spam_flag(&join(r#","public_flags":null"#)));
        assert!(!spam_flag(&join("")));
        let other =
            join(r#","public_flags":1048576"#).replace("GUILD_MEMBER_ADD", "GUILD_MEMBER_UPDATE");
        assert!(!spam_flag(&other));
        let spaced = join(r#","public_flags":1048576"#).replace(r#""t":"#, r#""t": "#);
        assert!(spaced.contains(r#""t": "GUILD_MEMBER_ADD""#));
        assert!(spam_flag(&spaced));
    }

    #[test]
    fn spam_flag_reads_a_message_author() {
        let msg = |author: u64, mention: u64| {
            format!(
                r#"{{"op":0,"s":1,"t":"MESSAGE_CREATE","d":{{"id":"1","author":{{"id":"2","public_flags":{author}}},"mentions":[{{"id":"3","public_flags":{mention}}}]}}}}"#
            )
        };
        assert!(spam_flag(&msg(1048576, 0)));
        assert!(!spam_flag(&msg(0, 0)));
        // A flagged member who is only mentioned is not the author.
        assert!(!spam_flag(&msg(0, 1048576)));
        assert!(!spam_flag(&msg(64, 64)));
    }

    #[test]
    fn join_frame_still_parses_to_member_add() {
        let json = join(r#","public_flags":1048576"#);
        let Some(Ok((Event::MemberAdd(m), extra))) = to_event(Message::Text(json.clone())) else {
            panic!("not a MemberAdd");
        };
        assert!(extra.spammer);
        assert_eq!((m.guild_id.get(), m.user.id.get()), (1, 2));
        let old = twilight_gateway::parse(json, EventTypeFlags::all())
            .unwrap()
            .map(Event::from);
        assert_eq!(old, Some(Event::MemberAdd(m)));
        assert!(matches!(
            to_event(Message::Close(None)),
            Some(Ok((Event::GatewayClose(None), _)))
        ));
    }
}
