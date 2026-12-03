//! Work that goes on from where it was, not from the start: each test counts the Discord requests
//! of a case and prints them with the time (`--nocapture`). Run with
//! `cargo test -p brim resume_tests -- --nocapture --test-threads=1`.
use std::time::Instant;

use serde_json::json;

use crate::{load_tests::RTT_MS, test_support::T};

/// The member list of server 0: `pages` pages of 1,000, each answer after one round trip.
fn members(t: &T, pages: u64) {
    let g = t.g(0).get();
    t.set(|m| {
        m.delay_ms = RTT_MS;
        m.text_channels.insert(55, (g, false));
        for u in 0..pages * 1000 {
            m.members.insert((g, t.base + 100 + u), vec![]);
        }
    });
}

fn pages(t: &T) -> usize {
    t.calls(&format!("GET /guilds/{}/members?", t.g(0)))
}

/// Sticky roles and the name logs each read the whole member list once a day. Case 1: the bot
/// restarts after both reads ended. Case 2: a read fails at page 7 of 10; the hourly round after it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_daily_member_read_goes_on_after_a_restart_or_a_failure() {
    const PAGES: u64 = 10;
    // The sweeps skip servers marked left: a READY test beside it would mark this one.
    let _turn = crate::test_support::GUILD_LEFT.lock().await;
    let Some(t) = T::new(980).await else { return };
    let g = t.g(0).get() as i64;
    t.server_config(
        0,
        t.owner(),
        json!({"misc": {"sticky_roles": true}, "logging": {"fallback": "55"}}),
    )
    .await;
    members(&t, PAGES);
    let round = || async {
        crate::sticky::sweep(&t.app).await.unwrap();
        crate::profile_log::sweep(&t.app, Some(g)).await.unwrap();
    };
    round().await;
    let first = pages(&t);
    // Case 1: a restart, then the first hourly round.
    let start = Instant::now();
    round().await;
    let restart = pages(&t) - first;
    let restart_took = start.elapsed();
    // Case 2: the next day's sticky read fails at page 7; the next hourly round.
    t.exec("UPDATE member_reads SET done_at = now() - interval '25 hours' WHERE guild_id = $1 AND kind = 'sticky'")
        .await;
    t.set(|m| {
        m.member_pages = 0;
        m.fail_member_page = 7;
    });
    let before = pages(&t);
    let start = Instant::now();
    round().await;
    round().await;
    let failed = pages(&t) - before;
    let failed_took = start.elapsed();
    let done = t
        .count("SELECT count(*) FROM member_reads WHERE guild_id = $1 AND done_at > now() - interval '1 minute'")
        .await;
    t.cleanup().await;
    eprintln!(
        "member reads ({PAGES} pages each, {RTT_MS} ms a page): first reads {first} pages; \
         restart: {restart} pages in {restart_took:?}; failure at page 7: {failed} pages until the \
         read was whole ({failed_took:?}), reads ended in the last minute: {done}"
    );
    assert_eq!(restart, 0);
    // 11 requests read 10 full pages (the last answer is empty), plus the failed one.
    assert_eq!(failed, PAGES as usize + 2);
}

/// "Remove role" on a server of 40 pages: the member read fails at page 30. The page requests and
/// the time until the job ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_role_removal_goes_on_where_it_failed() {
    const PAGES: u64 = 40;
    let Some(t) = T::new(982).await else { return };
    let g = t.g(0).get();
    t.server_config(0, t.owner(), json!({"reaction_roles": {"enabled": true}}))
        .await;
    members(&t, PAGES);
    t.set(|m| {
        m.delay_ms = 0;
        for p in 0..PAGES {
            m.members.insert((g, t.base + 100 + p * 1000), vec![60]);
        }
        m.member_pages = 0;
        m.fail_member_page = 30;
    });
    t.exec("INSERT INTO rr_dropped_roles (guild_id, role_id) VALUES ($1, 60)")
        .await;
    let id = brim_core::jobs::enqueue(
        &t.app.pool,
        g as i64,
        "rr_strip",
        json!({"role": 60}),
        crate::app::now_secs(),
    )
    .await
    .unwrap();
    // The job is run here, not by the workers: workers would also take other tests' jobs.
    let run = || async {
        let payload: serde_json::Value =
            sqlx::query_scalar("SELECT payload FROM scheduled_jobs WHERE id = $1")
                .bind(id)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        let job = brim_core::jobs::Job {
            id,
            guild_id: g as i64,
            kind: "rr_strip".into(),
            payload,
            attempts: 0,
        };
        crate::reaction_roles::strip_job(
            &t.app,
            t.g(0),
            &job.payload,
            &crate::scheduler::Walk::of(&job),
        )
        .await
    };
    let start = Instant::now();
    assert!(run().await.is_err(), "the read fails at page 30");
    run().await.unwrap();
    let took = start.elapsed();
    let all = pages(&t);
    let holders = (t.mock.lock().unwrap().members.iter())
        .filter(|(k, r)| k.0 == g && r.contains(&60))
        .count();
    t.exec("DELETE FROM rr_dropped_roles WHERE guild_id = $1")
        .await;
    t.cleanup().await;
    eprintln!(
        "role removal ({PAGES} pages, failure at page 30): {all} page requests, both runs took {took:?}, holders left {holders}"
    );
}

/// After downtime on a server of 100,000 members, 3 members have a quarantine row: one rejoined,
/// one is still in the same membership, one is gone. The requests until the check is done.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_rejoin_check_reads_few_members_by_id() {
    const PAGES: u64 = 100;
    let Some(t) = T::new(981).await else { return };
    let g = t.g(0).get();
    t.server_config(
        0,
        t.owner(),
        json!({"antinuke": {"quarantine_role": "500"}}),
    )
    .await;
    members(&t, PAGES);
    let users = [t.base + 100 + 5, t.base + 100 + 50_000, t.base * 10];
    for u in users {
        sqlx::query(
            "INSERT INTO quarantines (guild_id, user_id, saved_roles, created_at)
             VALUES ($1, $2, '{}', '2019-01-01')",
        )
        .bind(g as i64)
        .bind(u as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
    }
    t.exec(
        "INSERT INTO stat_members (guild_id, n) VALUES ($1, 100000)
         ON CONFLICT (guild_id) DO UPDATE SET n = EXCLUDED.n",
    )
    .await;
    let start = Instant::now();
    crate::joingate::requarantine_missed(&t.app, t.g(0), &[], false, None)
        .await
        .unwrap();
    let took = start.elapsed();
    let all = t.calls(&format!("GET /guilds/{g}/members"));
    t.exec("DELETE FROM stat_members WHERE guild_id = $1").await;
    t.cleanup().await;
    eprintln!("rejoin check (3 rows, {PAGES} pages): {all} member requests in {took:?}");
}

/// A menu answer that shows `{role.member_count}` on a server of 20 pages, where 15,000 members
/// hold the role: the requests and the count.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_role_count_is_one_request() {
    let Some(t) = T::new(177).await else { return };
    let g = t.g(0).get();
    members(&t, 20);
    t.set(|m| {
        for u in 0..15_000 {
            m.members.insert((g, t.base + 100 + u), vec![70]);
        }
    });
    let start = Instant::now();
    let counts = crate::msgmenu::role_counts(&t.app, t.g(0)).await.unwrap();
    let took = start.elapsed();
    let all = t.calls(&format!("GET /guilds/{g}/"));
    t.cleanup().await;
    eprintln!(
        "role count (20 pages): {all} requests in {took:?}, count {:?} of 15000",
        counts.get(&70)
    );
}
