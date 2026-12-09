//! Speed measurements of single paths against the mock Discord (it answers after a delay and
//! logs every request): they print DB statements and Discord requests. Run on request:
//! `RUST_MIN_STACK=67108864 cargo test -p brim speed_tests -- --ignored --nocapture --test-threads=1`
//! Needs a Postgres with `pg_stat_statements`.
use std::time::{Duration, Instant};

use crate::{
    events,
    scale_tests::{cfg, post, reset, rt, seed, stmts},
    test_support::T,
};

/// K5: a prefix `ban` by the owner, each time on a new target. Counts what one command costs.
#[test]
#[ignore]
fn one_prefix_ban() {
    rt().block_on(async {
        let Some(t) = T::new(992).await else { return };
        let mut c = cfg();
        c["misc"]["confirm"] = false.into();
        t.server_config(0, t.owner(), c).await;
        seed(&t);
        const N: u64 = 60;
        t.set(|m| {
            m.delay_ms = 20;
            m.text_channels.insert(1000, (t.g(0).get(), true));
            m.members.insert((t.g(0).get(), t.owner()), vec![]);
            for u in 0..N + 1 {
                m.members.insert((t.g(0).get(), t.base + 400_000 + u), vec![]);
            }
        });
        let ban = |u: u64| format!("t!ban {}", t.base + 400_000 + u);
        events::handle(t.app.clone(), post(&t, 1000, 1, t.owner(), &ban(N)), Default::default()).await;
        reset(&t).await;
        let req0 = t.mock.lock().unwrap().log.len();
        let start = Instant::now();
        for i in 0..N {
            // The 3 s limit of a command and the 5 s level cache must not hide the cost.
            t.app.forget_guild_levels(t.g(0).get());
            events::handle(t.app.clone(), post(&t, 1000, 10 + i, t.owner(), &ban(i)), Default::default()).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let took = start.elapsed();
        let log = t.mock.lock().unwrap().log.clone();
        let members = log[req0..].iter().filter(|l| l.contains("/members/") && l.starts_with("GET")).count();
        let bans = log[req0..].iter().filter(|l| l.starts_with("PUT") && l.contains("/bans/")).count();
        let mut by: std::collections::BTreeMap<String, usize> = Default::default();
        for l in log[req0..].iter().filter(|l| l.contains("/members/")) {
            let who = l.split('/').nth(4).unwrap_or("").split_whitespace().next().unwrap_or("");
            let who = if who.parse::<u64>().is_ok_and(|w| w == t.owner()) { "owner" } else { "target" };
            *by.entry(format!("{} {who}", l.split_whitespace().next().unwrap_or(""))).or_default() += 1;
        }
        eprintln!("member requests: {by:?}");
        eprintln!(
            "PREFIX BAN {N}: {took:?}; bans sent {bans}; member reads {members} ({:.2}/ban); all requests {} ({:.2}/ban); DB statements {} ({:.2}/ban)",
            members as f64 / N as f64,
            log.len() - req0,
            (log.len() - req0) as f64 / N as f64,
            stmts(&t).await,
            stmts(&t).await as f64 / N as f64
        );
        t.cleanup().await;
    });
}

/// K10: held delete logs for 4 channels, 6 each, one channel slow (400 ms more per post).
#[test]
#[ignore]
fn due_logs_with_one_slow_channel() {
    rt().block_on(async {
        let Some(t) = T::new(991).await else { return };
        t.server_config(0, t.owner(), cfg()).await;
        seed(&t);
        t.set(|m| {
            m.delay_ms = 30;
            m.slow = vec![("/channels/2009/".into(), 400)];
            for c in [2009u64, 2010, 2011, 2012] {
                m.text_channels.insert(c, (t.g(0).get(), false));
            }
        });
        let due: Vec<brim_logging::LogMessage> = (0..24u64)
            .map(|i| brim_logging::LogMessage {
                guild: t.g(0),
                channel_id: twilight_model::id::Id::new(2009 + i % 4),
                kind: brim_logging::LogKind::Server,
                embed: brim_logging::Log::new("Message Deleted", brim_logging::embed::GREEN)
                    .build(),
                link: None,
                file: None,
                actors: vec![],
                vars: vec![],
            })
            .collect();
        let start = Instant::now();
        events::send_due(&t.app, due).await;
        let posts = t.calls("POST /channels/");
        eprintln!(
            "DUE LOGS 24 posts in 4 channels, one slow: {:?}; posts sent {posts}",
            start.elapsed()
        );
        t.cleanup().await;
    });
}

/// K6: at a server's start every log channel is locked again unless it already is. The server's
/// own copy comes with the start; five log channels, all already right.
#[test]
#[ignore]
fn log_channels_at_start() {
    rt().block_on(async {
        let Some(t) = T::new(990).await else { return };
        let mut c = cfg();
        c["logging"]["fallback"] = "2010".into();
        c["logging"]["routes"] = serde_json::json!({"mod_command": "2009"});
        t.server_config(0, t.owner(), c).await;
        seed(&t);
        let g = t.g(0).get();
        let me = crate::test_support::ME;
        let ids = [2010u64, 2009, 2008, 2002, 2011];
        let mut chans = vec![];
        for id in ids {
            let bare = serde_json::json!({"id": id.to_string(), "type": 0, "guild_id": g.to_string(), "name": "log", "position": 0, "permission_overwrites": []});
            let empty = crate::backup::channel_img(serde_json::from_value(bare).unwrap());
            let ows: Vec<serde_json::Value> = brim_antinuke::security::lock_overwrites(&empty, g, me)
                .iter()
                .map(|o| serde_json::json!({"id": o.target.to_string(), "type": if o.is_role {0} else {1}, "allow": o.allow.to_string(), "deny": o.deny.to_string()}))
                .collect();
            let json = serde_json::json!({"id": id.to_string(), "type": 0, "guild_id": g.to_string(), "name": "log", "position": 0, "permission_overwrites": ows});
            t.set(|m| {
                m.delay_ms = 30;
                m.text_channels.insert(id, (g, false));
                m.overwrites.insert(id, ows.clone());
                m.channel_guild.insert(id, g);
            });
            chans.push(serde_json::from_value::<twilight_model::channel::Channel>(json).unwrap());
        }
        let start = Instant::now();
        crate::protected::lock_all(&t.app, t.g(0), &chans).await.unwrap();
        let reads = t.calls("GET /channels/");
        let puts = t.calls("PUT /channels/");
        eprintln!("LOG CHANNELS AT START 5: {:?}; live channel reads {reads}; overwrite writes {puts}", start.elapsed());
        t.cleanup().await;
    });
}

/// K5: a webhook that trips many messages; each check asks who made it.
#[test]
#[ignore]
fn tripped_webhook_messages() {
    rt().block_on(async {
        let Some(t) = T::new(989).await else { return };
        t.server_config(0, t.owner(), cfg()).await;
        seed(&t);
        t.set(|m| m.delay_ms = 30);
        let hook = twilight_model::id::Id::new(9_001);
        const N: usize = 100;
        let start = Instant::now();
        for _ in 0..N {
            crate::webhooks::webhook_exempt(&t.app, t.g(0), hook, false).await;
        }
        eprintln!(
            "WEBHOOK CHECKS {N}: {:?}; webhook reads {}",
            start.elapsed(),
            t.calls("GET /webhooks/")
        );
        t.cleanup().await;
    });
}

/// K15: 8 servers have auto backups due, one is slow (600 ms more per call). Time until all 8
/// backups are saved (the job line runs them a few at once).
#[test]
#[ignore]
fn auto_backups_with_one_slow_server() {
    rt().block_on(async {
        let Some(t) = T::new(988).await else { return };
        for i in 0..8u64 {
            t.server_config(i, t.owner(), serde_json::json!({"backups": {"auto": true, "enabled": true, "interval_hours": 3}})).await;
        }
        t.set(|m| {
            m.delay_ms = 30;
            m.slow = vec![(format!("/guilds/{}", t.g(0).get()), 600)];
        });
        let start = Instant::now();
        tokio::spawn(crate::backup::auto_backup(t.app.clone()));
        tokio::spawn(crate::scheduler::run_restore(t.app.clone()));
        let count = || async { t.count("SELECT count(*) FROM backups WHERE guild_id BETWEEN $1 AND $1 + 9").await };
        let mut seen: Vec<(i64, u128)> = vec![];
        while start.elapsed() < Duration::from_secs(60) {
            let n = count().await;
            if n as usize > seen.len() {
                seen.push((n, start.elapsed().as_millis()));
            }
            if n >= 8 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        eprintln!("AUTO BACKUPS 8 servers, one slow: all saved after {:?}; saved over time {seen:?}", start.elapsed());
        t.exec("DELETE FROM backups WHERE guild_id BETWEEN $1 AND $1 + 9").await;
        t.exec("DELETE FROM scheduled_jobs WHERE guild_id BETWEEN $1 AND $1 + 9").await;
        t.cleanup().await;
    });
}
