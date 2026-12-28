//! Scale measurement: database statements and Discord requests per message and per join on
//! a fully set up server, and the requests of a burst of joins. They print what they measure.
//! Run: RUST_MIN_STACK=67108864 cargo test -p brim scale_tests -- --ignored --nocapture --test-threads=1
use sqlx::Connection;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use twilight_model::gateway::{
    event::Event,
    payload::incoming::{MemberAdd, MessageCreate},
};

use crate::{automod::more_tests::msg, events, load_tests::wait, test_support::T};

/// A server set up as Auto Setup leaves it: every protection on.
pub(crate) fn cfg() -> Value {
    serde_json::from_str(CFG).unwrap()
}

const CFG: &str = r#"{"antinuke":{"auto_quarantine":true,"enabled":true,"monitor_channel_perms":true,"monitor_public_roles":true,"prune":true,"quarantine_hold":true,"quarantine_role":"2003","strict_member_roles":true,"strict_mode":true,"ticket_categories":[],"vanity_guard":true},"appeals":{"channel":"2002","enabled":true},"automod":{"anti_spam":true,"auto_lockdown":{"mention_count":50,"mention_window_ms":3000,"mentions":true},"auto_slowmode":{"enabled":true},"enabled":true,"filters":{"attach_links":{"enabled":true},"attachments":{"enabled":true},"bad_sites":{"action":"timeout","duration_secs":86400,"enabled":true},"chars_lower":{"enabled":true},"chars_upper":{"enabled":true},"embeds":{"enabled":true},"emojis":{"enabled":true},"files":{"enabled":true},"images":{"enabled":true},"inactive_channel":{"enabled":false},"inactive_hours":1,"inactive_messages":10,"invites":{"action":"timeout","duration_secs":60,"enabled":true},"links":{"enabled":false},"mention_everyone":{"enabled":true},"mention_hour_cap":20,"mention_roles":{"enabled":true},"mention_users":{"enabled":true},"mentions":{"enabled":true},"newlines":{"enabled":true},"nsfw_links":{"action":"delete","enabled":true},"regular":{"enabled":false},"scam_links":{"action":"timeout","duration_secs":86400,"enabled":true},"similar":{"enabled":true},"stickers":{"enabled":true},"suspicion":{"enabled":true},"words":{"filter":{"enabled":false}},"zalgo":{"enabled":true}},"mode":"Heat System","monitor_webhooks":true,"strike":{"cap":3,"cap_timeout_ms":660000,"enabled":true,"multiplier_pct":200,"multiply":true,"reoffend_window_ms":3600000,"reset_heat_on_timeout":false,"strike_expiry_ms":3600000,"strike_timeout_ms":60000}},"backups":{"auto":true,"enabled":true,"interval_hours":3},"catch":{"action":"Softban","category":"2006","channel":"2012","dm":true,"enabled":true,"keep_top":true},"giveaways":{"enabled":true},"joingate":{"account_age":{"action":"Kick","enabled":true},"dm_punished":false,"enabled":true,"exclude_trusted_bots":false,"expose_min_age":true,"invite_in_name":{"action":"Timeout","enabled":true},"min_age_override_ms":432000000,"no_avatar":{"action":"Kick","enabled":true},"spammer":{"action":"Kick","enabled":true},"suspicious":{"action":"Kick","enabled":true},"unauthorized_bot":{"action":"Kick","enabled":true},"unverified_bot":{"action":"Kick","enabled":true},"username_filter":{"action":"Ban","enabled":true}},"joinraid":{"action":"Ban","active_ms":1800000,"count":10,"enabled":true,"flag_spammer":true,"id_flag_min":null,"id_granularity":"Adaptive","id_margin_ms":3600000,"lock":"Server","span_ms":10800000,"voice":{"action":"Timeout","active_ms":300000,"count":8,"enabled":true,"span_ms":10000},"warned_roles":["2014"]},"lockdown":{"main_roles":["2007"]},"logging":{"custom":[],"events":{},"fallback":"2010","ignored_channels":[],"routes":{"mod_command":"2009"}},"misc":{"always_dm":true,"auto_warn_actions":true,"compact_replies":true,"confirm":true,"enforce_permits":true,"enforce_quarantine_perms":true,"invite_tracking":true,"invites_public_top":true,"prefix":"t!","remove_main_roles_on_timeout":true,"use_slash":true},"permits":{"custom":[{"limits":{},"members":[],"name":"Admins","perms":["cases","ban","kick","timeout","warn"],"rank":1,"roles":["2001"],"whitelist":["automod"]}],"eo":[],"levels":{"owner":"2004","staff":"2014","trusted_admin":"2005"},"ta":[]},"raider_list":{"action":"ban","categories":["nuke","raid","scam","spam"],"enabled":true,"lift_on_removal":true,"scan_members":true},"tickets":{"enabled":true,"category":"2013","log_channel":"2008"},"verification":{"channel":"2011","enabled":true,"mode":"Captcha","on_fail":"Kick","replace_roles":true,"roles":["2007"],"target":"Everyone","time_limit_ms":300000}}"#;

pub(crate) async fn stmts(t: &T) -> i64 {
    sqlx::query_scalar("SELECT coalesce(sum(calls),0)::bigint FROM pg_stat_statements WHERE query NOT ILIKE '%pg_stat_statements%'")
        .fetch_one(&t.app.pool).await.unwrap()
}

async fn top(t: &T, label: &str) {
    let rows: Vec<(String, i64, f64)> = sqlx::query_as(
        "SELECT left(regexp_replace(query, '\\s+', ' ', 'g'), 140), calls::bigint, total_exec_time FROM pg_stat_statements
         WHERE query NOT ILIKE '%pg_stat_statements%' ORDER BY calls DESC LIMIT 15")
        .fetch_all(&t.app.pool).await.unwrap();
    eprintln!("--- top statements: {label}");
    for (q, c, ms) in rows {
        eprintln!("{c:>7} {ms:>9.1} ms  {q}");
    }
}

pub(crate) async fn reset(t: &T) {
    sqlx::query("SELECT pg_stat_statements_reset()")
        .execute(&t.app.pool)
        .await
        .unwrap();
}

pub(crate) fn post(t: &T, channel: u64, id: u64, user: u64, text: &str) -> Event {
    let m = msg(
        json!({"guild_id": t.g(0).to_string(), "channel_id": channel.to_string(),
        "id": id.to_string(), "content": text,
        "member": {"roles": [], "joined_at": "2026-01-01T00:00:00.000000+00:00", "deaf": false, "mute": false, "flags": 0},
        "author": {"id": user.to_string(), "username": "x", "discriminator": "0", "avatar": "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4"}}),
    );
    Event::MessageCreate(Box::new(MessageCreate {
        channel_type: None,
        message: m,
    }))
}

fn join(t: &T, user: u64) -> Event {
    let m: MemberAdd = serde_json::from_value(json!({
        "guild_id": t.g(0).to_string(), "roles": [], "joined_at": "2026-12-02T20:00:00.000000+00:00",
        "deaf": false, "mute": false, "flags": 0,
        "user": {"id": user.to_string(), "username": format!("member{user}"), "discriminator": "0", "avatar": "a1b2c3d4e5f6a1b2c3d4e5f6a1b2c3d4"}})).unwrap();
    Event::MemberAdd(Box::new(m))
}

/// As a GuildCreate fills it live: the bot knows its channels.
pub(crate) fn seed(t: &T) {
    let info = crate::hierarchy::GuildInfo {
        owner: twilight_model::id::Id::new(t.owner()),
        roles: Default::default(),
        role_perms: Default::default(),
        managed: Default::default(),
        bots: Default::default(),
        unpermittable: Default::default(),
        parents: Default::default(),
        channels: [1000u64, 2011, 2012, 2010, 2009]
            .into_iter()
            .map(twilight_model::id::Id::new)
            .collect(),
        nsfw: Default::default(),
        voice: Default::default(),
        bot_top: 10,
        bot_perms: 1 << 3,
        fetched: Instant::now(),
    };
    t.app
        .guilds
        .lock()
        .unwrap()
        .insert(t.g(0), std::sync::Arc::new(info));
}

pub(crate) fn rt() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .thread_stack_size(32 << 20)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
#[ignore]
fn per_message_and_per_join_cost() {
    rt().block_on(async {
        let Some(t) = T::new(993).await else { return };
        t.server_config(0, t.owner(), cfg()).await;
        const N: u64 = 2000;
        t.set(|m| {
            m.delay_ms = 20;
            m.text_channels.insert(1000, (t.g(0).get(), true));
            for c in [2011u64, 2012, 2010, 2009] { m.text_channels.insert(c, (t.g(0).get(), false)); }
            for u in 0..N { m.members.insert((t.g(0).get(), t.base + 100_000 + u), vec![]); }
        });
        // Warm up: one message and one join fill the caches as a running bot has them.
        events::handle(t.app.clone(), post(&t, 1000, 1, t.base + 99_999, "hello"), Default::default()).await;
        let texts = ["hi all", "how is everyone doing today?", "lol", "anyone up for a game later", "gg"];
        // Messages one after another: steady chat.
        reset(&t).await;
        let req0 = t.mock.lock().unwrap().log.len();
        seed(&t);
        let mut lat = vec![];
        let start = Instant::now();
        for i in 0..N {
            let s = Instant::now();
            events::handle(t.app.clone(), post(&t, 1000, 10 + i, t.base + 100_000 + i % 500, &format!("{} #{i}", texts[i as usize % 5])), Default::default()).await;
            lat.push(s.elapsed());
        }
        let total = start.elapsed();
        lat.sort();
        let reqs = t.mock.lock().unwrap().log.len() - req0;
        let st = stmts(&t).await;
        eprintln!("MESSAGES {N} in a row: {total:?}; per message avg {:?} p50 {:?} p99 {:?}; DB statements {st} ({:.2}/msg); Discord requests {reqs}",
            total / N as u32, lat[N as usize / 2], lat[N as usize * 99 / 100], st as f64 / N as f64);
        top(&t, "messages").await;
        let log = t.mock.lock().unwrap().log.clone();
        let mut kinds: std::collections::BTreeMap<String, usize> = Default::default();
        for l in &log[req0..] { let k: String = l.split_whitespace().take(2).collect::<Vec<_>>().join(" "); *kinds.entry(k.chars().filter(|c| !c.is_ascii_digit()).collect()).or_default() += 1; }
        eprintln!("message requests by kind: {kinds:?}");
        // Normal chat: each member last wrote more than 5 s ago (the level cache is cold).
        reset(&t).await;
        let mut lat = vec![];
        let start = Instant::now();
        for i in 0..N {
            t.app.forget_guild_levels(t.g(0).get());
            let s = Instant::now();
            events::handle(t.app.clone(), post(&t, 1000, 50_000 + i, t.base + 100_000 + i % 500, &format!("{} cold {i}", texts[i as usize % 5])), Default::default()).await;
            lat.push(s.elapsed());
        }
        let total = start.elapsed();
        lat.sort();
        let st = stmts(&t).await;
        eprintln!("COLD CHAT {N}: {total:?}; per message avg {:?} p50 {:?} p99 {:?}; DB statements {st} ({:.2}/msg)",
            total / N as u32, lat[N as usize / 2], lat[N as usize * 99 / 100], st as f64 / N as f64);
        // A burst: N messages at once, as the gateway loop spawns them.
        reset(&t).await;
        seed(&t);
        let start = Instant::now();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        for i in 0..N {
            let (app, d) = (t.app.clone(), done.clone());
            let ev = post(&t, 1000, 100_000 + i, t.base + 100_000 + i, &format!("{} burst {i}", texts[i as usize % 5]));
            tokio::spawn(async move { events::handle(app, ev, Default::default()).await; d.fetch_add(1, std::sync::atomic::Ordering::Relaxed); });
        }
        let d2 = done.clone();
        wait(move || d2.load(std::sync::atomic::Ordering::Relaxed) >= N).await;
        eprintln!("MESSAGE BURST {N} at once: all handled in {:?}; DB statements {}", start.elapsed(), stmts(&t).await);
        top(&t, "burst").await;
        // Joins, one after another (normal members, avatar, old account).
        tokio::time::sleep(Duration::from_secs(1)).await;
        reset(&t).await;
        let req0 = t.mock.lock().unwrap().log.len();
        const J: u64 = 300;
        seed(&t);
        let start = Instant::now();
        for i in 0..J {
            let u = t.base + 200_000 + i;
            t.set(|m| { m.members.insert((t.g(0).get(), u), vec![]); });
            events::handle(t.app.clone(), join(&t, u), Default::default()).await;
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let total = start.elapsed();
        tokio::time::sleep(Duration::from_secs(2)).await;
        let reqs = t.mock.lock().unwrap().log.len() - req0;
        let st = stmts(&t).await;
        eprintln!("JOINS {J}: {total:?}; DB statements {st} ({:.2}/join); Discord requests {reqs} ({:.2}/join)", st as f64 / J as f64, reqs as f64 / J as f64);
        top(&t, "joins").await;
        let log = t.mock.lock().unwrap().log.clone();
        let mut kinds: std::collections::BTreeMap<String, usize> = Default::default();
        for l in &log[req0..] { let k: String = l.split_whitespace().take(2).collect::<Vec<_>>().join(" "); *kinds.entry(k.chars().filter(|c| !c.is_ascii_digit()).collect()).or_default() += 1; }
        eprintln!("join requests by kind: {kinds:?}");
        let mut full: std::collections::BTreeMap<String, usize> = Default::default();
        for l in &log[req0..] { *full.entry(l.split_whitespace().take(2).collect::<Vec<_>>().join(" ")).or_default() += 1; }
        let mut v: Vec<_> = full.into_iter().collect(); v.sort_by_key(|x| std::cmp::Reverse(x.1));
        eprintln!("join requests top: {:?}", &v[..v.len().min(5)]);
        t.cleanup().await;
    });
}

/// A wave of joins with Discord's real limits: 50 requests a second for the bot, 5 posts per 5
/// seconds per channel. How long until every join is in the log channel.
#[test]
#[ignore]
fn join_wave_log() {
    rt().block_on(async {
        let Some(t) = T::with_limiter(994, true).await else { return };
        t.server_config(0, t.owner(), cfg()).await;
        seed(&t);
        const R: u64 = 500;
        t.set(|m| {
            m.delay_ms = 50;
            m.post_limit = Some(Default::default());
            for c in [2011u64, 2012, 2010, 2009] {
                m.text_channels.insert(c, (t.g(0).get(), false));
            }
            for i in 0..R {
                m.members.insert((t.g(0).get(), t.base + 300_000 + i), vec![]);
            }
        });
        reset(&t).await;
        let start = Instant::now();
        for i in 0..R {
            tokio::spawn(events::handle(t.app.clone(), join(&t, t.base + 300_000 + i), Default::default()));
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let arrived = start.elapsed();
        let logged = || {
            let m = t.mock.lock().unwrap();
            m.log.iter().filter(|l| l.starts_with("POST /channels/2010/messages")).map(|l| l.matches(": Joined").count()).sum::<usize>()
        };
        while (logged() as u64) < R && start.elapsed() < Duration::from_secs(900) {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let done = start.elapsed();
        let (n, st) = (logged(), stmts(&t).await);
        {
            let m = t.mock.lock().unwrap();
            let posts = m.log.iter().filter(|l| l.starts_with("POST /channels/2010/messages")).count();
            eprintln!(
                "JOIN WAVE {R} joins in {arrived:?}: all {} in the log after {:?}; {posts} log posts; {} answers 429; {} Discord requests; DB statements {}",
                n, arrived.max(done), m.too_many, m.log.len(), st
            );
        }
        t.cleanup().await;
    });
}

/// Most requests Discord would see in any one second.
fn peak(at: &[Instant]) -> usize {
    let mut at = at.to_vec();
    at.sort();
    (0..at.len())
        .map(|i| {
            at[i..]
                .iter()
                .take_while(|t| t.duration_since(at[i]) < Duration::from_secs(1))
                .count()
        })
        .max()
        .unwrap_or(0)
}

/// Normal work and a restore send at once: Discord allows 50 requests a second for the whole bot.
#[test]
#[ignore]
fn normal_work_and_a_restore_share_discords_limit() {
    rt().block_on(async {
        let Some(t) = T::with_limiter(995, true).await else {
            return;
        };
        const EACH: u64 = 150;
        let start = Instant::now();
        let mut tasks = vec![];
        for i in 0..EACH {
            let app = t.app.clone();
            tasks.push(tokio::spawn(async move {
                let _ = app
                    .http
                    .channel(twilight_model::id::Id::new(5000 + i))
                    .await;
            }));
            let app = t.app.clone();
            tasks.push(tokio::spawn(async move {
                let _ = app
                    .restore_http
                    .roles(twilight_model::id::Id::new(9000 + i))
                    .await;
            }));
        }
        for task in tasks {
            task.await.unwrap();
        }
        let at = t.mock.lock().unwrap().at.clone();
        eprintln!(
            "SHARED LIMIT {} requests in {:?}; most in one second {}",
            at.len(),
            start.elapsed(),
            peak(&at)
        );
    });
}

/// Logs that arrive while a post to their channel is under way go together, up to 10 a post,
/// and every log still gets out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn logs_that_wait_go_together() {
    let Some(t) = T::new(996).await else { return };
    t.server_config(0, t.owner(), json!({"logging": {"fallback": "2010"}}))
        .await;
    seed(&t);
    t.set(|m| {
        m.delay_ms = 50;
        m.text_channels.insert(2010, (t.g(0).get(), false));
    });
    let tasks: Vec<_> = (0..23)
        .map(|i| {
            let app = t.app.clone();
            let g = t.g(0).get();
            tokio::spawn(async move {
                let log = brim_logging::Log::new(&format!("Test {i}"), 0);
                events::send_log(&app, g, brim_logging::LogKind::Member, log).await
            })
        })
        .collect();
    for task in tasks {
        task.await.unwrap().unwrap();
    }
    let posts: Vec<String> = t
        .mock
        .lock()
        .unwrap()
        .log
        .iter()
        .filter(|l| l.starts_with("POST /channels/2010/messages"))
        .cloned()
        .collect();
    let logs: usize = posts.iter().map(|l| l.matches("Test ").count()).sum();
    assert_eq!(logs, 23, "every log is posted once");
    assert!(
        posts.len() >= 3 && posts.len() < 23,
        "{} posts for 23 logs",
        posts.len()
    );
    assert!(posts.iter().all(|l| l.matches("Test ").count() <= 10));
    t.cleanup().await;
}

/// K4: the pool has 10 connections and the gateway starts one task per event with no cap. During
/// a wave of joins that all arrive at once: how long an urgent claim (panic start, nuke revert)
/// waits for a connection, against the same claim on an idle bot, and how many connections the
/// wave holds at most. It prints what it measures.
#[test]
#[ignore]
fn urgent_claims_during_a_join_wave() {
    rt().block_on(async {
        let Some(t) = T::new(900).await else { return };
        t.server_config(0, t.owner(), cfg()).await;
        seed(&t);
        const R: u64 = 2000;
        t.set(|m| {
            m.delay_ms = 50;
            for c in [2011u64, 2012, 2010, 2009] {
                m.text_channels.insert(c, (t.g(0).get(), false));
            }
            for i in 0..R {
                m.members.insert((t.g(0).get(), t.base + 400_000 + i), vec![]);
            }
        });
        let pool = t.app.pool.clone();
        let claim = || {
            let pool = pool.clone();
            async move {
                let s = Instant::now();
                brim_core::jobs::claim_due(&pool, 1, brim_core::jobs::Lane::Urgent)
                    .await
                    .unwrap();
                s.elapsed()
            }
        };
        let stats = |mut v: Vec<Duration>| {
            v.sort();
            (v[v.len() / 2], v[v.len() * 99 / 100], v[v.len() - 1])
        };
        let mut idle = vec![];
        for _ in 0..200 {
            idle.push(claim().await);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let done = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let start = Instant::now();
        for i in 0..R {
            let (app, d) = (t.app.clone(), done.clone());
            let ev = join(&t, t.base + 400_000 + i);
            tokio::spawn(async move {
                events::handle(app, ev, Default::default()).await;
                d.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            });
        }
        let (mut wave, mut held, mut acq, mut own) = (vec![], 0u32, vec![], vec![]);
        // A connection of its own, outside the pool: the database's own speed during the wave.
        let mut solo = sqlx::postgres::PgConnection::connect(&brim_core::db::test_url().unwrap())
            .await
            .unwrap();
        while done.load(std::sync::atomic::Ordering::Relaxed) < R
            && start.elapsed() < Duration::from_secs(300)
        {
            held = held.max(pool.size() - pool.num_idle() as u32);
            let s = Instant::now();
            drop(pool.acquire().await.unwrap());
            acq.push(s.elapsed());
            let s = Instant::now();
            sqlx::query("SELECT 1").execute(&mut solo).await.unwrap();
            own.push(s.elapsed());
            wave.push(claim().await);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let all = start.elapsed();
        let (i50, i99, imax) = stats(idle);
        let (w50, w99, wmax) = stats(wave.clone());
        eprintln!(
            "K4 JOIN WAVE {R} joins at once: handled in {all:?}; at most {held} of 10 connections in use; \
             urgent claim idle p50 {i50:?} p99 {i99:?} max {imax:?}; during the wave ({} samples) p50 {w50:?} p99 {w99:?} max {wmax:?}",
            wave.len()
        );
        let ((a50, _, amax), (o50, _, omax)) = (stats(acq), stats(own));
        eprintln!("K4 parts: pool wait p50 {a50:?} max {amax:?}; one query on its own connection p50 {o50:?} max {omax:?}");
        t.cleanup().await;
    });
}
