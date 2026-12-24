//! A raid is banned in few calls, and everybody gets their own answer.
use super::*;
use crate::test_support::T;
use futures_util::future::join_all;

fn both() -> Permissions {
    Permissions::BAN_MEMBERS | Permissions::MANAGE_GUILD
}

async fn wave(t: &T, users: std::ops::Range<u64>, reason: &str) -> Vec<Result<()>> {
    let gid = t.g(0);
    join_all(users.map(|u| ban(&t.app, gid, Id::new(u), reason))).await
}

fn single(t: &T) -> usize {
    t.calls(&format!("PUT /guilds/{}/bans/", t.g(0)))
}

fn together(t: &T) -> usize {
    t.calls(&format!("POST /guilds/{}/bulk-ban", t.g(0)))
}

/// 300 raiders are banned in at most three calls for many. A lone ban does not wait for others.
#[tokio::test]
async fn a_raid_is_banned_in_few_calls() {
    let Some(t) = T::on_own_shard(22).await else {
        return;
    };
    live::seed(&t.app, t.g(0), both());
    t.set(|m| m.delay_ms = 20);
    let start = Instant::now();
    assert!(wave(&t, 1..2, "alone").await[0].is_ok());
    assert!(start.elapsed() < GATHER);
    assert_eq!((single(&t), together(&t)), (1, 0));
    let done = wave(&t, 1000..1300, "raid").await;
    assert!(done.iter().all(Result::is_ok));
    assert!((1000..1300).all(|u| t.banned(0, u).as_deref() == Some("raid")));
    assert!((1..=3).contains(&together(&t)), "{}", together(&t));
    assert!(single(&t) < 60, "{}", single(&t));
    // Bans with another reason do not go with these.
    let (a, b) = tokio::join!(wave(&t, 2000..2020, "one"), wave(&t, 2020..2040, "two"));
    assert!(a.iter().chain(&b).all(Result::is_ok));
    assert_eq!(t.banned(0, 2010).as_deref(), Some("one"));
    assert_eq!(t.banned(0, 2030).as_deref(), Some("two"));
    assert!(t.app.bans.0.lock().unwrap().get(&t.g(0)).is_none());
    t.cleanup().await;
}

/// Who the call for many did not ban gets a single ban, and that answer counts.
#[tokio::test]
async fn who_was_not_banned_together_goes_alone() {
    let Some(t) = T::on_own_shard(23).await else {
        return;
    };
    live::seed(&t.app, t.g(0), both());
    t.set(|m| m.delay_ms = 20);
    for u in 100..150 {
        t.ban(0, u, "before");
    }
    // Some of them, then all of them.
    for users in [100..200, 100..150] {
        assert!(wave(&t, users, "raid").await.iter().all(Result::is_ok));
    }
    assert!(together(&t) >= 2);
    t.cleanup().await;
}

/// Without Manage Server no call for many is sent. A server that refuses it gets it once.
#[tokio::test]
async fn a_server_that_refuses_it_gets_single_bans() {
    let Some(t) = T::on_own_shard(24).await else {
        return;
    };
    live::seed(&t.app, t.g(0), Permissions::BAN_MEMBERS);
    assert!(wave(&t, 100..120, "raid").await.iter().all(Result::is_ok));
    assert_eq!((single(&t), together(&t)), (20, 0));
    live::seed(&t.app, t.g(0), both());
    t.set(|m| (m.fail_bulk, m.delay_ms) = (403, 50));
    for users in [200..240, 240..280] {
        assert!(wave(&t, users, "raid").await.iter().all(Result::is_ok));
    }
    assert_eq!((single(&t), together(&t)), (100, 1));
    t.cleanup().await;
}

/// Brim may not ban: it stops after a few refusals, also when many bans wait already.
#[tokio::test]
async fn refusals_of_a_wave_stop_early() {
    let Some(t) = T::on_own_shard(30).await else {
        return;
    };
    live::seed(&t.app, t.g(0), both());
    t.set(|m| (m.fail_bulk, m.fail_put, m.delay_ms) = (403, true, 5));
    let done = wave(&t, 100..300, "raid").await;
    assert!(done
        .iter()
        .all(|e| http_err::refused(e.as_ref().unwrap_err())));
    let sent = single(&t) + together(&t);
    assert!(sent <= 1 + discord_health::SERVER_LIMIT as usize, "{sent}");
    t.cleanup().await;
}

/// No answer: nobody counts as banned, and the callers try again later.
#[tokio::test]
async fn no_answer_is_tried_again_later() {
    let Some(t) = T::on_own_shard(25).await else {
        return;
    };
    live::seed(&t.app, t.g(0), both());
    t.set(|m| (m.fail_bulk, m.delay_ms) = (502, 100));
    let done = wave(&t, 100..130, "raid").await;
    let failed: Vec<_> = done.into_iter().filter_map(Result::err).collect();
    assert!(failed.len() > 20, "{}", failed.len());
    assert!(failed.iter().all(|e| !http_err::refused(e)));
    t.cleanup().await;
}

/// A caller that stops with the call for many on its way loses nobody.
#[tokio::test]
async fn a_caller_that_stops_holds_nobody_back() {
    let Some(t) = T::on_own_shard(26).await else {
        return;
    };
    live::seed(&t.app, t.g(0), both());
    t.set(|m| m.delay_ms = 300);
    let (app, gid) = (t.app.clone(), t.g(0));
    let start = |u: u64| {
        let app = app.clone();
        tokio::spawn(async move { ban(&app, gid, Id::new(u), "raid").await })
    };
    let all: Vec<_> = (100..110).map(start).collect();
    while !app.bans.0.lock().unwrap().get(&gid).is_some_and(|l| l.many) {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    // Only one of them holds the call; the others do not know which.
    for a in all.iter().take(9) {
        a.abort();
    }
    let last = all.into_iter().next_back().unwrap();
    let done = tokio::time::timeout(Duration::from_secs(10), last).await;
    assert!(done.unwrap().unwrap().is_ok());
    assert!(t.banned(0, 109).is_some());
    assert!(app.bans.0.lock().unwrap().get(&gid).is_none());
    t.cleanup().await;
}
