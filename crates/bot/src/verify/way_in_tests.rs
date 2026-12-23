//! Members who could not verify, and the grant to the members of before: against the mock Discord
//! and the test database.
use crate::{
    app::now_secs,
    scheduler::Walk,
    test_support::{Live, ME, T},
};
use brim_core::jobs::Job;
use serde_json::{json, Value};
use twilight_model::id::Id;

fn cfg() -> Value {
    json!({"logging": {"fallback": "88"}, "verification": {"enabled": true, "mode": "Captcha",
        "target": "Everyone", "on_fail": "Kick", "roles": ["503"], "channel": "700"}})
}

/// Server `i` with verification on, its button noted as message 5 in channel 700, the role 503 at
/// `rank` (Brim is at 10) and `members` without a role.
async fn server(t: &T, i: u64, rank: i64, members: &[u64]) -> u64 {
    let g = t.g(i).get();
    t.server_config(i, t.owner(), cfg()).await;
    t.set(|m| {
        m.roles.insert(
            g,
            vec![(g, false, 0, 0), (503, false, 0, rank), (520, true, 8, 10)],
        );
        m.members.insert((g, ME), vec![520]);
        m.bots.push(ME);
        for u in members {
            m.members.insert((g, *u), vec![]);
        }
        m.text_channels.insert(700, (g, true));
    });
    t.app.invalidate_guild(t.g(i));
    // The log channel is known to be private.
    t.app
        .log_public
        .lock()
        .unwrap()
        .insert((t.g(i), Id::new(88)), (false, std::time::Instant::now()));
    for sql in [
        "DELETE FROM verify_started WHERE guild_id = $1",
        "DELETE FROM raid_log WHERE guild_id = $1",
        "INSERT INTO config_handled (guild_id, verify_panel, verify_panel_message)
         VALUES ($1, 700, 5) ON CONFLICT (guild_id) DO UPDATE
         SET verify_panel = 700, verify_panel_message = 5, verify_closed = NULL",
    ] {
        run(t, g, sql).await;
    }
    g
}

async fn run(t: &T, g: u64, sql: &'static str) {
    sqlx::query(sql)
        .bind(g as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
}

async fn closed(t: &T, g: u64) -> Option<String> {
    sqlx::query_scalar("SELECT verify_closed FROM config_handled WHERE guild_id = $1")
        .bind(g as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap()
}

async fn end(t: &T) {
    for sql in [
        "DELETE FROM verify_started WHERE guild_id BETWEEN $1 AND $1 + 9",
        "DELETE FROM raid_log WHERE guild_id BETWEEN $1 AND $1 + 9",
        "DELETE FROM config_handled WHERE guild_id BETWEEN $1 AND $1 + 9",
    ] {
        t.exec(sql).await;
    }
    t.cleanup().await;
}

/// The time limit removes nobody when Brim may give no verification role: it moves on, for every
/// member with a limit, and staff are told once. When the role is right again it counts again.
#[tokio::test]
async fn no_role_to_give_removes_nobody_and_is_told_once() {
    let Some(t) = T::new(925).await else { return };
    let g = server(&t, 0, 20, &[851, 852]).await;
    let kicks = || t.calls(&format!("DELETE /guilds/{g}/members/"));
    // Another member's limit, due in a moment.
    brim_core::jobs::enqueue(
        &t.app.pool,
        g as i64,
        super::DEADLINE,
        json!({"user": 852}),
        now_secs() + 5,
    )
    .await
    .unwrap();
    super::deadline(&t.app, t.g(0), Id::new(851)).await.unwrap();
    assert_eq!(kicks(), 0, "removed for a check nobody could take");
    let mut limits = t.take(super::DEADLINE).await;
    limits.sort_by_key(|l| l.1["user"].as_u64());
    assert_eq!(limits.len(), 2, "{limits:?}");
    assert!(limits.iter().all(|l| l.2 > 500), "{limits:?}");
    let said = || t.calls("POST /channels/88/messages");
    assert_eq!(said(), 1);
    assert!(closed(&t, g).await.unwrap().contains("<@&503>"));
    super::deadline(&t.app, t.g(0), Id::new(851)).await.unwrap();
    assert_eq!((kicks(), said()), (0, 1), "told twice");
    // Staff moved Brim's role up.
    t.set(|m| m.roles.get_mut(&g).unwrap()[1].3 = 1);
    t.app.invalidate_guild(t.g(0));
    let look = t.take(super::LOOK).await;
    assert!(look.len() == 1 && look[0].2 > 500, "{look:?}");
    super::no_way_in(&t.app, t.g(0)).await.unwrap();
    assert_eq!(closed(&t, g).await, None);
    let limits = t.take(super::DEADLINE).await;
    let whole = t
        .app
        .cfg(g)
        .await
        .unwrap()
        .verification
        .verify
        .time_limit_ms
        / 1000;
    assert!(limits.iter().all(|l| l.2 >= whole - 2), "{limits:?}");
    super::deadline(&t.app, t.g(0), Id::new(851)).await.unwrap();
    assert_eq!((kicks(), t.take(super::LOOK).await.len()), (1, 0));
    end(&t).await;
}

/// The Verify button is gone: the time limit removes nobody and posts it again. One that is
/// deleted again and again is not posted for ever, and staff are told.
#[tokio::test]
async fn a_deleted_button_removes_nobody_and_comes_back() {
    let Some(t) = T::new(926).await else { return };
    let g = server(&t, 0, 1, &[851]).await;
    let kicks = || t.calls(&format!("DELETE /guilds/{g}/members/"));
    let posts = || t.calls("POST /channels/700/messages");
    // Deleted while the bot was down: the first limit that runs out finds it.
    t.set(|m| m.gone_messages.push(5));
    super::deadline(&t.app, t.g(0), Id::new(851)).await.unwrap();
    assert_eq!((kicks(), posts()), (0, 1));
    assert_eq!(t.take(super::DEADLINE).await.len(), 1);
    // Deleted while the bot runs: back at once, by the event of the message.
    let noted = || async {
        let id: i64 = sqlx::query_scalar(
            "SELECT verify_panel_message FROM config_handled WHERE guild_id = $1",
        )
        .bind(g as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        id as u64
    };
    let delete = |id: u64| {
        t.set(|m| m.gone_messages.push(id));
        let t = &t;
        async move { super::panel::on_delete(&t.app, t.g(0), Id::new(700), &[Id::new(id)]).await }
    };
    delete(4).await.unwrap();
    assert_eq!(posts(), 1, "another message was deleted");
    delete(noted().await).await.unwrap();
    assert_eq!(posts(), 2);
    assert_eq!(closed(&t, g).await, None);
    for _ in 0..3 {
        delete(noted().await).await.unwrap();
    }
    assert_eq!(posts(), 3, "posted again and again");
    let why = closed(&t, g).await.unwrap();
    assert!(why.contains("deleted several times"), "{why}");
    assert_eq!(t.calls("POST /channels/88/messages"), 1);
    end(&t).await;
}

/// The verification channel was deleted while the bot was down: made again with its button when the
/// bot starts, or at the first time limit, and nobody is removed.
#[tokio::test]
async fn a_channel_deleted_while_down_is_made_again() {
    let Some(t) = T::new(927).await else { return };
    for (i, start) in [(0, true), (1, false)] {
        let g = server(&t, i, 1, &[851]).await;
        // A whole server, where channel 700 is no more.
        t.set(|m| {
            m.text_channels.clear();
            let mut l = Live::new(g, t.owner(), 8);
            l.role(503, json!({"name": "Member", "position": 1}));
            l.role(
                520,
                json!({"permissions": "8", "managed": true, "position": 10}),
            );
            m.live.insert(g, l);
            m.gone_channels = vec![700];
        });
        t.app.invalidate_guild(t.g(i));
        match start {
            true => super::panel::at_start(&t.app, t.g(i)).await.unwrap(),
            false => super::deadline(&t.app, t.g(i), Id::new(851)).await.unwrap(),
        }
        assert_eq!(t.calls(&format!("POST /guilds/{g}/channels")), 1);
        assert_eq!(t.calls(&format!("DELETE /guilds/{g}/members/")), 0);
        t.app.forget_cfg(g);
        let ch = t.app.cfg(g).await.unwrap().verification.channel.unwrap();
        assert_ne!(ch.get(), 700);
        assert_eq!(t.calls(&format!("POST /channels/{ch}/messages")), 1);
        assert_eq!(closed(&t, g).await, None);
    }
    end(&t).await;
}

/// A long member walk gives its place to work that waits, goes on from its saved place in a few
/// seconds and never counts that as a failed try.
#[tokio::test]
async fn a_long_walk_lets_others_go_first() {
    let Some(t) = T::new(930).await else { return };
    let pool = &t.app.pool;
    let g = t.g(0).get() as i64;
    brim_core::jobs::enqueue(pool, g, "verify_sweep", json!({}), now_secs())
        .await
        .unwrap();
    let row = || async {
        sqlx::query_as::<_, (i64, i32, i64, Value)>(
            "SELECT id, attempts, extract(epoch FROM coalesce(locked_until, now()) - now())::bigint, payload
             FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'verify_sweep'",
        )
        .bind(g)
        .fetch_one(pool)
        .await
        .unwrap()
    };
    let job = Job {
        id: row().await.0,
        guild_id: g,
        kind: "verify_sweep".into(),
        payload: json!({}),
        attempts: 0,
    };
    // As a worker that took it counts the try.
    t.exec("UPDATE scheduled_jobs SET attempts = 1 WHERE guild_id = $1")
        .await;
    // Another server's backup is due and no worker took it. Before two minutes the walk goes on.
    brim_core::jobs::enqueue(pool, g + 1, "backup_load", json!({}), now_secs() - 5)
        .await
        .unwrap();
    let last = Id::new(1000);
    Walk::of(&job).done_to(&t.app, last).await.unwrap();
    let e = Walk::of(&job).overdue().done_to(&t.app, last).await;
    assert!(e.unwrap_err().is::<crate::channel_push::Held>());
    let (_, tries, wait, place) = row().await;
    assert_eq!((tries, &place["after"]), (0, &json!("1000")));
    assert!((2..=6).contains(&wait), "{wait}");
    t.cleanup().await;
}

/// The time the bot was down does not count against a time limit, nor twice when it starts twice,
/// and a limit that stood still for a timeout gets only the time after the timeout.
#[tokio::test]
async fn downtime_does_not_count() {
    let Some(t) = T::new(931).await else { return };
    let g = t.g(0).get() as i64;
    // In a transaction that is not kept: the note of when the bot was seen is one for all tests.
    let mut tx = t.app.pool.begin().await.unwrap();
    sqlx::query(
        "INSERT INTO bot_seen (at) VALUES (now() - interval '1 hour')
         ON CONFLICT (id) DO UPDATE SET at = excluded.at",
    )
    .execute(&mut *tx)
    .await
    .unwrap();
    // (user, seconds to the limit, timeout end): due while it was down, due before that, paused.
    let now = now_secs();
    for (user, at, paused) in [
        (1, now - 1800, None),
        (2, now - 5400, None),
        (3, now + 60, Some(now - 600)),
        (4, now + 900, Some(now + 600)),
    ] {
        sqlx::query(
            "INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at)
             VALUES ($1, 'verify_deadline', $2, to_timestamp($3::float8))",
        )
        .bind(g)
        .bind(json!({"user": user, "paused_until": paused}))
        .bind(at as f64)
        .execute(&mut *tx)
        .await
        .unwrap();
    }
    for _ in 0..2 {
        super::after_downtime(&mut tx).await.unwrap();
        let left: Vec<i64> = sqlx::query_scalar(
            "SELECT extract(epoch FROM run_at - now())::bigint FROM scheduled_jobs
             WHERE guild_id = $1 ORDER BY (payload->>'user')::int",
        )
        .bind(g)
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        for (have, want) in left.iter().zip([1800, -5400, 660, 900]) {
            assert!((have - want).abs() <= 5, "{left:?}");
        }
    }
    tx.rollback().await.unwrap();
    t.cleanup().await;
}
