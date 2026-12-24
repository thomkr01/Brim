//! How fast the job workers are: the time from queueing a job to its start, a failed job's retry,
//! servers side by side in the light lane, and a member walk after a failure. Each test prints what
//! it measures (`--nocapture`) and fails past a loose limit.
use std::time::{Duration, Instant};

use serde_json::json;
use sqlx::PgPool;

use crate::{
    load_tests::{wait, RTT_MS, WORKERS},
    scheduler,
    test_support::T,
};
use brim_core::jobs;
use twilight_model::guild::Permissions;

/// Polls until the job row is gone (the job ended) and returns the time it took.
async fn ended(pool: &PgPool, id: i64) -> Duration {
    let start = Instant::now();
    loop {
        let left: i64 = sqlx::query_scalar("SELECT count(*) FROM scheduled_jobs WHERE id = $1")
            .bind(id)
            .fetch_one(pool)
            .await
            .unwrap();
        if left == 0 || start.elapsed() > Duration::from_secs(120) {
            return start.elapsed();
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

/// How many times the job was claimed.
async fn tries(pool: &PgPool, id: i64) -> i32 {
    sqlx::query_scalar("SELECT attempts FROM scheduled_jobs WHERE id = $1")
        .bind(id)
        .fetch_optional(pool)
        .await
        .unwrap()
        .unwrap_or(0)
}

/// A job that does nothing, queued at different moments of the worker's tick: the time until it
/// ends (5 s tick of the light worker before the wake-up signal).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_job_starts_at_once() {
    let _turn = WORKERS.lock().await;
    let Some(t) = T::new(970).await else { return };
    let worker = tokio::spawn(scheduler::run(t.app.clone()));
    let signal = tokio::spawn(scheduler::listen(t.app.pool.clone()));
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut waits = vec![];
    for i in 0..8u64 {
        tokio::time::sleep(Duration::from_millis(600 + 270 * i)).await;
        let id = jobs::enqueue(
            &t.app.pool,
            t.g(0).get() as i64,
            crate::reply::QUARANTINE_DM_COOLDOWN,
            json!({}),
            crate::app::now_secs(),
        )
        .await
        .unwrap();
        waits.push(ended(&t.app.pool, id).await);
    }
    worker.abort();
    signal.abort();
    t.cleanup().await;
    let max = waits.iter().max().unwrap();
    let avg = waits.iter().sum::<Duration>() / waits.len() as u32;
    eprintln!("start: a new light job ended after {avg:?} on average, {max:?} at most (8 jobs)");
    assert!(*max < Duration::from_secs(1), "the slowest took {max:?}");
}

/// A job that fails every time: the time from its first to its second try.
async fn second_try(n: u64, kind: &str, lane: &str) -> Duration {
    let _turn = WORKERS.lock().await;
    let Some(t) = T::new(n).await else {
        return Duration::ZERO;
    };
    // The workers claim every server's jobs. Rows that other tests left behind long ago would take
    // the lane's places and delay this job, so they go first.
    sqlx::query("DELETE FROM scheduled_jobs WHERE run_at < now() - interval '1 minute'")
        .execute(&t.app.pool)
        .await
        .unwrap();
    let workers = [
        tokio::spawn(scheduler::run(t.app.clone())),
        tokio::spawn(scheduler::run_restore(t.app.clone())),
        tokio::spawn(scheduler::run_protect(t.app.clone())),
        tokio::spawn(scheduler::run_urgent(t.app.clone())),
    ];
    let id = jobs::enqueue(
        &t.app.pool,
        t.g(0).get() as i64,
        kind,
        json!({}),
        crate::app::now_secs(),
    )
    .await
    .unwrap();
    let start = Instant::now();
    while tries(&t.app.pool, id).await < 1 && start.elapsed() < Duration::from_secs(30) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let first = Instant::now();
    while tries(&t.app.pool, id).await < 2 && first.elapsed() < Duration::from_secs(100) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let gap = first.elapsed();
    workers.iter().for_each(|w| w.abort());
    t.cleanup().await;
    eprintln!("retry: a failing {lane} job ({kind}) was tried again after {gap:?}");
    gap
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_light_job_is_tried_again_in_seconds() {
    let gap = second_try(971, "old_cases_log", "light").await;
    assert!(gap < Duration::from_secs(15), "{gap:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_heavy_job_is_tried_again_in_seconds() {
    let gap = second_try(972, "staff_role_off", "heavy").await;
    assert!(gap < Duration::from_secs(15), "{gap:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_protection_job_is_tried_again_in_seconds() {
    let gap = second_try(27, "raid_punish", "protection").await;
    assert!(gap < Duration::from_secs(15), "{gap:?}");
}

/// A server's light jobs that Discord answers slowly were claimed first. Its unlock ends before
/// them, and 60 raid punishments of the same server hold up neither it nor each other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn protection_does_not_wait_for_the_servers_other_jobs() {
    let _turn = WORKERS.lock().await;
    let Some(t) = T::on_own_shard(28).await else {
        return;
    };
    let both = Permissions::BAN_MEMBERS | Permissions::MANAGE_GUILD;
    crate::live::seed(&t.app, t.g(0), both);
    t.server_config(0, t.owner(), json!({})).await;
    t.set(|m| {
        m.delay_ms = 50;
        m.slow = vec![("/messages/".into(), 1000)];
    });
    let (g, now) = (t.g(0).get() as i64, crate::app::now_secs());
    for i in 0..10 {
        let job = json!({"channel": 5, "message": 100 + i});
        jobs::enqueue(&t.app.pool, g, "delete_message", job, now - 5)
            .await
            .unwrap();
    }
    let workers = [
        tokio::spawn(scheduler::run(t.app.clone())),
        tokio::spawn(scheduler::run_protect(t.app.clone())),
        tokio::spawn(scheduler::listen(t.app.pool.clone())),
    ];
    wait(|| t.calls("DELETE /channels/") >= 1).await;
    for user in 700..760u64 {
        let job = json!({"user": user, "action": "Ban", "why": "Join Raid"});
        jobs::enqueue(&t.app.pool, g, "raid_punish", job, now - 5)
            .await
            .unwrap();
    }
    let unlock = jobs::enqueue(&t.app.pool, g, "unlock", json!({}), now)
        .await
        .unwrap();
    let took = ended(&t.app.pool, unlock).await;
    assert!(took < Duration::from_secs(4), "{took:?}");
    assert!(t.calls("DELETE /channels/") < 10);
    let start = Instant::now();
    wait(|| (700..760).all(|u| t.banned(0, u).is_some())).await;
    let bans = t.calls(&format!("PUT /guilds/{g}/bans/"));
    eprintln!(
        "unlock after {took:?}; 60 bans after {:?} more, {bans} of them alone",
        start.elapsed()
    );
    assert!(t.calls(&format!("POST /guilds/{g}/bulk-ban")) >= 1);
    assert!(bans < 40, "{bans}");
    workers.iter().for_each(|w| w.abort());
    t.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_failed_urgent_job_is_tried_again_in_seconds() {
    let gap = second_try(973, "nuke_revert", "urgent").await;
    assert!(gap < Duration::from_secs(5), "{gap:?}");
}

/// Server A queues 10 jobs that each wait 3 round trips for Discord; server B queues one just
/// after. Before, one light job ran at a time for all servers, so B waited for A's ten.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_servers_light_jobs_do_not_hold_back_another_server() {
    let _turn = WORKERS.lock().await;
    let Some(t) = T::new(974).await else { return };
    t.set(|m| m.delay_ms = RTT_MS * 3);
    let (a, b) = (t.g(0).get() as i64, t.g(1).get() as i64);
    let now = crate::app::now_secs();
    for i in 0..10 {
        let job = json!({"channel": 5, "message": 100 + i});
        jobs::enqueue(&t.app.pool, a, "delete_message", job, now - 5)
            .await
            .unwrap();
    }
    let worker = tokio::spawn(scheduler::run(t.app.clone()));
    let signal = tokio::spawn(scheduler::listen(t.app.pool.clone()));
    // The first claim has taken A's ten jobs.
    wait(|| t.calls("DELETE /channels/5/messages") > 0).await;
    let queued = Instant::now();
    let id = jobs::enqueue(
        &t.app.pool,
        b,
        "delete_message",
        json!({"channel": 6, "message": 200}),
        crate::app::now_secs(),
    )
    .await
    .unwrap();
    let b_took = ended(&t.app.pool, id).await;
    let a_calls = t.calls("DELETE /channels/5/messages") - 1;
    wait(|| t.calls("DELETE /channels/") >= 11).await;
    let all = queued.elapsed();
    worker.abort();
    signal.abort();
    t.cleanup().await;
    eprintln!(
        "light lane: B's job ended {b_took:?} after it was queued ({a_calls} of A's 10 done by then); all 11 ended after {all:?}"
    );
    assert!(b_took < Duration::from_secs(3), "{b_took:?}");
}

/// A scan of 40 pages that fails at page 30. Prints how many pages Brim asked for in all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_member_scan_goes_on_where_it_failed() {
    let _turn = WORKERS.lock().await;
    let Some(t) = T::new(975).await else { return };
    const PAGES: u64 = 40;
    const FAILS_AT: usize = 30;
    t.server_config(
        0,
        t.owner(),
        json!({"raider_list": {"enabled": true, "scan_members": true}}),
    )
    .await;
    t.set(|m| {
        m.fail_member_page = FAILS_AT;
        for u in 0..PAGES * 2 {
            m.members.insert((t.g(0).get(), t.base + 100 + u), vec![]);
        }
    });
    let id = jobs::enqueue(
        &t.app.pool,
        t.g(0).get() as i64,
        "raider_scan",
        json!({}),
        crate::app::now_secs(),
    )
    .await
    .unwrap();
    let worker = tokio::spawn(scheduler::run_restore(t.app.clone()));
    let start = Instant::now();
    let mut nudged = false;
    loop {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if tries(&t.app.pool, id).await == 0 {
            break;
        }
        // The old code waits for the 15 minute lease: end it by hand to count the pages it asks for.
        if !nudged
            && start.elapsed() > Duration::from_secs(20)
            && t.calls("GET /guilds") >= FAILS_AT
        {
            nudged = true;
            sqlx::query("UPDATE scheduled_jobs SET locked_until = now() WHERE id = $1")
                .bind(id)
                .execute(&t.app.pool)
                .await
                .unwrap();
        }
        if start.elapsed() > Duration::from_secs(60) {
            break;
        }
    }
    let pages = t.calls("GET /guilds");
    worker.abort();
    t.cleanup().await;
    eprintln!(
        "walk: {PAGES} pages, failure at page {FAILS_AT}: {pages} page requests in all, ended after {:?} (lease ended by hand: {nudged})",
        start.elapsed()
    );
    assert!(pages <= PAGES as usize + 2, "{pages} page requests");
}

/// Drawing captchas on the async threads stalls everything else on them; off them it does not.
/// One thread, a task that wakes every millisecond, 40 captchas: the longest wait of that task.
#[tokio::test(flavor = "current_thread")]
async fn drawing_a_captcha_does_not_stall_the_async_threads() {
    use brim_automod::join::CaptchaCfg;
    let cfg = CaptchaCfg::default();
    async fn stall(draw: impl AsyncFn()) -> Duration {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let ticker = tokio::spawn({
            let stop = stop.clone();
            async move {
                let mut worst = Duration::ZERO;
                while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                    let at = Instant::now();
                    tokio::time::sleep(Duration::from_millis(1)).await;
                    worst = worst.max(at.elapsed());
                }
                worst
            }
        });
        tokio::task::yield_now().await;
        for _ in 0..40 {
            draw().await;
            tokio::task::yield_now().await;
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        ticker.await.unwrap()
    }
    let inline = stall(async || drop(crate::verify::new_captcha(&cfg))).await;
    let off = stall(async || drop(crate::verify::draw_captcha(&cfg).await)).await;
    eprintln!("captcha: the longest stall of other work was {inline:?} drawing on the async thread, {off:?} drawing off it (40 captchas)");
    assert!(off * 3 < inline, "{off:?} against {inline:?}");
}

/// One test of the cap on side tasks: ten servers each queue a catch-up (a side task); the
/// most that run at once, counted as Discord requests in flight.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn side_tasks_run_at_most_eight_at_once() {
    let _turn = WORKERS.lock().await;
    let Some(t) = T::new(976).await else { return };
    for i in 0..10 {
        t.server_config(i, t.owner(), json!({})).await;
    }
    t.set(|m| {
        m.delay_ms = RTT_MS * 3;
        for i in 0..10 {
            for u in 0..2 {
                m.members.insert((t.g(i).get(), t.base + 100 + u), vec![]);
            }
        }
    });
    let now = crate::app::now_secs();
    for i in 0..10 {
        jobs::enqueue(
            &t.app.pool,
            t.g(i).get() as i64,
            "permit_sync",
            json!({}),
            now,
        )
        .await
        .unwrap();
    }
    let worker = tokio::spawn(scheduler::run_restore(t.app.clone()));
    wait(|| t.calls("GET /guilds") >= 10).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let peak = {
        let mut peak = 0;
        t.set(|m| peak = m.max_inflight);
        peak
    };
    worker.abort();
    t.cleanup().await;
    eprintln!("side: at most {peak} side tasks of 10 servers asked Discord at once");
    assert!(peak <= 8, "{peak}");
}

/// Everything at once, as on a busy bot: 8 servers each have a member scan (heavy), 10 servers each
/// have 10 jobs that call Discord (light), and a small job arrives every 700 ms. Prints how long
/// until all are done, how long the small jobs took to end and the most database connections in
/// use (the pool has 10).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_whole_line_with_many_servers_ends_fast() {
    let _turn = WORKERS.lock().await;
    let Some(t) = T::new(977).await else { return };
    for i in 0..8 {
        t.server_config(
            i,
            t.owner(),
            json!({"raider_list": {"enabled": true, "scan_members": true}}),
        )
        .await;
    }
    t.set(|m| {
        m.delay_ms = RTT_MS;
        for i in 0..8 {
            for u in 0..16 {
                m.members.insert((t.g(i).get(), t.base + 100 + u), vec![]);
            }
        }
    });
    let now = crate::app::now_secs();
    for i in 0..8 {
        jobs::enqueue(
            &t.app.pool,
            t.g(i).get() as i64,
            "raider_scan",
            json!({}),
            now - 5,
        )
        .await
        .unwrap();
    }
    for i in 0..10u64 {
        for j in 0..10u64 {
            let job = json!({"channel": 100 + i * 10 + j, "message": j + 1});
            jobs::enqueue(
                &t.app.pool,
                t.g(i).get() as i64,
                "delete_message",
                job,
                now - 5,
            )
            .await
            .unwrap();
        }
    }
    let peak = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    let sampler = tokio::spawn({
        let (pool, peak) = (t.app.pool.clone(), peak.clone());
        async move {
            loop {
                let busy = pool.size() - pool.num_idle() as u32;
                peak.fetch_max(busy, std::sync::atomic::Ordering::Relaxed);
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }
    });
    let started = Instant::now();
    let workers = [
        tokio::spawn(scheduler::run(t.app.clone())),
        tokio::spawn(scheduler::run_restore(t.app.clone())),
        tokio::spawn(scheduler::run_protect(t.app.clone())),
        tokio::spawn(scheduler::run_urgent(t.app.clone())),
        tokio::spawn(scheduler::listen(t.app.pool.clone())),
    ];
    let mut small = vec![];
    for _ in 0..6 {
        tokio::time::sleep(Duration::from_millis(700)).await;
        let id = jobs::enqueue(
            &t.app.pool,
            t.g(9).get() as i64,
            crate::reply::QUARANTINE_DM_COOLDOWN,
            json!({}),
            crate::app::now_secs(),
        )
        .await
        .unwrap();
        small.push(ended(&t.app.pool, id).await);
    }
    // 100 deletes and 8 scans of 8 pages.
    wait(|| t.calls("DELETE /channels/") >= 100 && t.calls("GET /guilds") >= 8 * 8).await;
    let all = started.elapsed();
    workers.iter().for_each(|w| w.abort());
    sampler.abort();
    let busy = peak.load(std::sync::atomic::Ordering::Relaxed);
    t.cleanup().await;
    let avg = small.iter().sum::<Duration>() / small.len() as u32;
    eprintln!(
        "whole: 100 light jobs and 8 scans ended after {all:?}; 6 small jobs ended after {avg:?} on average, {:?} at most; at most {busy} of 10 database connections in use",
        small.iter().max().unwrap()
    );
    assert!(all < Duration::from_secs(20), "{all:?}");
    assert!(avg < Duration::from_secs(2), "{avg:?}");
}

/// A heavy job claimed by a bot that then stops (an update): how long until the next process may
/// take it. Before, the rest of the lease (15 minutes); now the stopping bot gives it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stopped_bot_gives_its_jobs_back() {
    let _turn = WORKERS.lock().await;
    let Some(t) = T::new(979).await else { return };
    let g = t.g(0).get() as i64;
    let id = jobs::enqueue(&t.app.pool, g, "backup_load", json!({}), 1_000_000_000)
        .await
        .unwrap();
    let got = jobs::claim_due_skipping(&t.app.pool, 1, jobs::Lane::Heavy, &[])
        .await
        .unwrap();
    assert_eq!(got[0].id, id);
    let left = |what: &'static str| {
        let pool = t.app.pool.clone();
        async move {
            let secs: f64 = sqlx::query_scalar(
                "SELECT greatest(extract(epoch FROM locked_until - now()), 0)::float8
                 FROM scheduled_jobs WHERE id = $1",
            )
            .bind(id)
            .fetch_one(&pool)
            .await
            .unwrap();
            eprintln!("restart: {what}: the next process takes the job after {secs:.0} s");
            secs
        }
    };
    left("lease at the claim").await;
    jobs::give_back(&t.app.pool).await.unwrap();
    let after = left("after the stopping bot gave it back").await;
    t.cleanup().await;
    assert!(after < 1.0);
}

/// A job that runs longer than its lease: the claim of the same row by a second worker. The test
/// stands for 58 s of a long job: the lease has 2 s left. Prints whether a second claim runs it twice.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_long_job_is_not_claimed_a_second_time() {
    let _turn = WORKERS.lock().await;
    let Some(t) = T::new(969).await else { return };
    let g = t.g(0).get() as i64;
    let id = jobs::enqueue(&t.app.pool, g, "backup_load", json!({}), 1_000_000_000)
        .await
        .unwrap();
    let got = jobs::claim_due_skipping(&t.app.pool, 1, jobs::Lane::Heavy, &[])
        .await
        .unwrap();
    assert_eq!(got[0].id, id);
    sqlx::query(
        "UPDATE scheduled_jobs SET locked_until = now() + interval '2 seconds' WHERE id = $1",
    )
    .bind(id)
    .execute(&t.app.pool)
    .await
    .unwrap();
    // The worker's tick renews the leases it holds every 20 s.
    jobs::renew(&t.app.pool).await.unwrap();
    tokio::time::sleep(Duration::from_secs(3)).await;
    let again = jobs::claim_due_skipping(&t.app.pool, 1, jobs::Lane::Heavy, &[])
        .await
        .unwrap();
    let twice = again.iter().any(|j| j.id == id);
    t.cleanup().await;
    eprintln!(
        "lease: the job still ran when its lease would have ended; claimed a second time: {twice}"
    );
    assert!(!twice);
}

/// Server A and server B each queue their jobs at the same time, A's first (10 jobs, 3 round trips
/// each). Before, one light job ran at a time for all servers, so B's job ended after A's ten.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn light_jobs_queued_together_in_two_servers_run_side_by_side() {
    let _turn = WORKERS.lock().await;
    let Some(t) = T::new(968).await else { return };
    t.set(|m| m.delay_ms = RTT_MS * 3);
    let now = crate::app::now_secs();
    for i in 0..10 {
        let job = json!({"channel": 5, "message": 100 + i});
        jobs::enqueue(
            &t.app.pool,
            t.g(0).get() as i64,
            "delete_message",
            job,
            now - 5,
        )
        .await
        .unwrap();
    }
    let b = jobs::enqueue(
        &t.app.pool,
        t.g(1).get() as i64,
        "delete_message",
        json!({"channel": 6, "message": 200}),
        now - 1,
    )
    .await
    .unwrap();
    let worker = tokio::spawn(scheduler::run(t.app.clone()));
    let b_took = ended(&t.app.pool, b).await;
    worker.abort();
    t.cleanup().await;
    eprintln!(
        "light lane: queued together, B's job ended after {b_took:?} (A has ten jobs of 0.3 s)"
    );
    assert!(b_took < Duration::from_secs(3));
}
