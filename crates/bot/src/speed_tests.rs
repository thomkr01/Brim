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
