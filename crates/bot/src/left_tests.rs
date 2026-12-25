//! What Brim does for a server it has left: nothing. And what it does when it comes back.
use crate::test_support::{ME, T};
use serde_json::json;
use std::collections::HashMap;

/// Two servers with the same work that is due: Brim has left 0 and is in 1. Every round that goes
/// over all servers works for 1 and leaves 0 alone.
#[tokio::test]
async fn no_round_works_for_a_left_server() {
    let Some(t) = T::in_own_database("left_rounds").await else {
        return;
    };
    let db = &t.app.pool;
    for i in 0..2 {
        let on = json!({"tickets": {"enabled": true, "auto_close_hours": 1}});
        t.server_config(i, t.owner(), on).await;
        let g = t.g(i).get();
        t.set(|m| {
            m.roles.insert(g, vec![(g, false, 0, 0)]);
            m.members.insert((g, ME), vec![]);
        });
    }
    t.app.guilds.lock().unwrap().clear();
    for q in [
        "INSERT INTO guild_left (guild_id) VALUES ($1)",
        // An address Brim refuses to read: the check still counts as done.
        "INSERT INTO feeds (id, guild_id, channel_id, kind, target, created_by, primed)
         SELECT 10 + i, $1 + i, 50 + i, 'rss', 'http://127.0.0.1/' || i, 1, true FROM generate_series(0, 1) i",
        "INSERT INTO feeds (id, guild_id, channel_id, kind, target, created_by, primed, secret)
         SELECT 20 + i, $1 + i, 50 + i, 'gitlab', '', 1, true, 's' FROM generate_series(0, 1) i",
        "INSERT INTO feed_events (feed_id, delivery, event, vars)
         SELECT 20 + i, 'd' || i, 'ping', '{}' FROM generate_series($1 - $1, 1) i",
        "INSERT INTO embeds (id, guild_id, name, updated_by, message)
         SELECT 10 + i, $1 + i, 'm', 1, '{\"content\": \"x\"}' FROM generate_series(0, 1) i",
        "INSERT INTO message_rules (embed_id, guild_id, kind, spec, next_at, created_by, updated_by)
         SELECT 10 + i, $1 + i, 'schedule', '{}', now() - interval '1 minute', 1, 1 FROM generate_series(0, 1) i",
        "INSERT INTO message_sends (embed_id, guild_id, channel_id, posted_id, body, sent_by, detail, delete_at)
         SELECT 10 + i, $1 + i, 60 + i, 70 + i, '{}', 1, '', now() FROM generate_series(0, 1) i",
        "INSERT INTO message_webhooks (channel_id, guild_id, webhook_id, token, last_used)
         SELECT 80 + i, $1 + i, 90 + i, 't', now() - interval '31 days' FROM generate_series(0, 1) i",
        "INSERT INTO giveaway_plans (guild_id, channel_id, name, prize, winners, duration_secs, spec, next_at, enabled, created_by)
         SELECT $1 + i, 110, 'p', 'x', 1, 60, '{}', now() - interval '1 minute', true, 1 FROM generate_series(0, 1) i",
        "INSERT INTO tickets (guild_id, number, channel_id, user_id, last_activity_at)
         SELECT $1 + i, 1, 100 + i, 5, now() - interval '2 hours' FROM generate_series(0, 1) i",
        "INSERT INTO permits (id, guild_id, name) SELECT 10 + i, $1 + i, 'p' FROM generate_series(0, 1) i",
        "INSERT INTO permit_roles (permit_id, guild_id, role_id)
         SELECT 10 + i, $1 + i, 5 FROM generate_series(0, 1) i",
        "INSERT INTO reaction_posts (guild_id, name, menus, channel_id, message_id)
         SELECT $1 + i, 'r', '[{\"style\": \"reaction\"}]', 1, 1 FROM generate_series(0, 1) i",
    ] {
        t.exec(q).await;
    }
    let locks = "INSERT INTO lock_snapshots (guild_id, kind, state, snapshot)
        SELECT $1 + i, s, s, '{\"kind\": \"Server\", \"role_perms\": [], \"channel_denies\": [],
          \"join_lock\": false, \"invites_paused\": false, \"unlocking_at\": 5}'
        FROM generate_series(0, 1) i, unnest(ARRAY['locking', 'unlocking']) s";

    let client = brim_automod::feed::client();
    crate::feeds::round(&t.app, &client, &mut HashMap::new())
        .await
        .unwrap();
    crate::feeds::events_round(&t.app, false, &mut HashMap::new())
        .await
        .unwrap();
    while crate::msgrun::pass(&t.app).await {}
    crate::msghooks::sweep(&t.app).await.unwrap();
    crate::tickets::auto_close_round(&t.app).await.unwrap();
    crate::reaction_roles::on_ready(&t.app, None).await.unwrap();
    crate::deadroles::sweep(&t.app).await.unwrap();

    // Of each part, the servers (0 and 1) that were worked for.
    let mut worked: Vec<(&str, Vec<u64>)> = vec![];
    for (what, q) in [
        (
            "feeds",
            "feeds WHERE last_check IS NOT NULL AND kind = 'rss'",
        ),
        (
            "feed events",
            "feeds f JOIN feed_events e ON f.id = e.feed_id WHERE done",
        ),
        ("schedules", "message_rules WHERE last_run IS NOT NULL"),
        ("deletes", "message_sends WHERE delete_at IS NULL"),
        (
            "giveaway plans",
            "giveaway_plans WHERE next_at IS NULL OR next_at > now()",
        ),
        ("reaction roles", "scheduled_jobs WHERE kind = 'rr_catchup'"),
        (
            "permit roles",
            "permit_roles WHERE missing_since IS NOT NULL",
        ),
    ] {
        let q = sqlx::AssertSqlSafe(format!("SELECT guild_id FROM {q}"));
        let g: Vec<i64> = sqlx::query_scalar(q).fetch_all(db).await.unwrap();
        worked.push((what, g.iter().map(|g| *g as u64 - t.base).collect()));
    }
    let asked = |at: [String; 2]| (0..2).filter(|i| t.calls(&at[*i as usize]) > 0).collect();
    let guild = || [0, 1].map(|i| format!("GET /guilds/{}", t.g(i)));
    let clear = || t.set(|m| m.log.clear());
    worked.push((
        "webhooks",
        asked([0, 1].map(|i| format!("DELETE /webhooks/9{i}"))),
    ));
    worked.push((
        "tickets",
        asked([0, 1].map(|i| format!("GET /channels/10{i}"))),
    ));
    clear();
    t.exec(locks).await;
    crate::lockdown::resume_stopped(&t.app).await.unwrap();
    let went_on = "SELECT guild_id FROM scheduled_jobs WHERE kind = 'unlock'";
    let g: Vec<i64> = sqlx::query_scalar(went_on).fetch_all(db).await.unwrap();
    let g = g.iter().map(|g| *g as u64 - t.base).collect();
    worked.push(("stopped unlocks", g));
    clear();
    t.exec("DELETE FROM lock_snapshots WHERE $1 > 0").await;
    t.exec(locks).await;
    crate::lockdown::resume(&t.app).await.unwrap();
    worked.push(("locks a restart cut off", asked(guild())));
    let wrong: Vec<_> = worked.iter().filter(|(_, g)| *g != [1]).collect();
    assert!(wrong.is_empty(), "want [1] for each: {wrong:?}");
    t.drop_database().await;
}

/// Brim comes back to server 0, was marked by mistake for server 1, and 2 had an outage. Only in 0
/// does the old work go, and there what ends a punishment or a lock stays, as does later work.
#[tokio::test]
async fn a_return_drops_what_nobody_expects_any_more() {
    let Some(t) = T::in_own_database("left_return").await else {
        return;
    };
    for i in 0..3 {
        t.server_config(i, t.owner(), json!({})).await;
    }
    for q in [
        "INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at)
         SELECT $1 + i, k, '{\"at\": 1}', now() + at FROM generate_series(0, 2) i,
           unnest(ARRAY['lock', 'unban', 'unlock', 'case_log', 'role_give_all', 'newer_kind']) k,
           unnest(ARRAY[interval '-1 hour', interval '1 hour']) at",
        "INSERT INTO role_give_runs (guild_id, role_id, who, started_by, state)
         SELECT $1 + i, 5, 'all', 1, 'running' FROM generate_series(0, 2) i",
        "INSERT INTO lock_snapshots (guild_id, kind, state, snapshot)
         SELECT $1 + i, 'Server', 'locking', '{}' FROM generate_series(0, 2) i",
        "INSERT INTO feeds (id, guild_id, channel_id, kind, target, created_by, primed, secret, asked)
         SELECT 10 * n + i, $1 + i, 50, 'github', '', 1, true, s, 'test'
         FROM generate_series(0, 2) i, (VALUES (1, NULL), (2, 's')) x(n, s)",
        "INSERT INTO feed_events (feed_id, delivery, event, vars)
         SELECT 20 + i, 'd' || i, 'push', '{}' FROM generate_series($1 - $1, 2) i",
        "INSERT INTO embeds (id, guild_id, name, updated_by, message)
         SELECT 10 + i, $1 + i, 'm', 1, '{}' FROM generate_series(0, 2) i",
        "INSERT INTO message_rules (embed_id, guild_id, kind, spec, due_messages, created_by, updated_by)
         SELECT 10 + i, $1 + i, 'schedule', '{}', true, 1, 1 FROM generate_series(0, 2) i",
    ] {
        t.exec(q).await;
    }
    t.exec("INSERT INTO giveaway_plans (guild_id, channel_id, name, prize, winners, duration_secs, spec, next_at, enabled, created_by)
         SELECT $1 + i, 50, 'p', 'x', 1, 60, '{\"tz\": \"UTC\", \"lines\": [{\"kind\": \"every\", \"minutes\": 60}]}',
           now() - interval '1 day', true, 1 FROM generate_series(0, 2) i").await;
    let out = |i, unavailable| twilight_model::gateway::payload::incoming::GuildDelete {
        id: t.g(i),
        unavailable,
    };
    for (i, unavailable) in [(0, None), (1, None), (2, Some(true))] {
        let e = out(i, unavailable);
        crate::welcome::on_guild_delete(&t.app, &e).await.unwrap();
    }
    let now = crate::app::now_secs();
    for (i, joined_at) in [(0, now + 5), (1, now - 999), (2, now - 999)] {
        let g = t.g(i).get() as i64;
        crate::data_purge::clear_left(&t.app, g, Some(joined_at))
            .await
            .unwrap();
    }
    let db = &t.app.pool;
    let state = async |i: u64| {
        let g = t.g(i).get() as i64;
        let of = async |q: &'static str| {
            let r: String = sqlx::query_scalar(q).bind(g).fetch_one(db).await.unwrap();
            r
        };
        [
            of("SELECT string_agg(kind, ' ' ORDER BY kind) FROM scheduled_jobs WHERE guild_id = $1 AND run_at < now()").await,
            of("SELECT count(*)::text FROM scheduled_jobs WHERE guild_id = $1 AND run_at > now()").await,
            of("SELECT state || coalesce(why, '') FROM role_give_runs WHERE guild_id = $1").await,
            of("SELECT state FROM lock_snapshots WHERE guild_id = $1").await,
            of("SELECT string_agg(primed::text || coalesce(asked, ''), ' ' ORDER BY id) FROM feeds WHERE guild_id = $1").await,
            of("SELECT done::text FROM feed_events e JOIN feeds f ON f.id = e.feed_id WHERE guild_id = $1").await,
            of("SELECT due_messages::text FROM message_rules WHERE guild_id = $1").await,
            of("SELECT (enabled AND next_at > now())::text FROM giveaway_plans WHERE guild_id = $1").await,
        ]
    };
    let gone = "failedBrim had left the server";
    let back = [
        "newer_kind unban unlock",
        "6",
        gone,
        "locked",
        "false true",
        "true",
        "false",
        "true",
    ];
    let all = "case_log lock newer_kind role_give_all unban unlock";
    let same = [
        all,
        "6",
        "running",
        "locking",
        "truetest truetest",
        "false",
        "true",
        "false",
    ];
    assert_eq!(state(0).await, back, "Brim came back");
    assert_eq!(state(1).await, same, "Brim never left");
    assert_eq!(state(2).await, same, "an outage");
    t.drop_database().await;
}

/// Every migration runs in each new database, and the database roles are for all of them.
#[tokio::test]
async fn two_new_databases_at_once() {
    let new = |name| T::in_own_database(name);
    let made = tokio::join!(new("left_a"), new("left_b"), new("left_c"));
    for t in [made.0, made.1, made.2].into_iter().flatten() {
        t.drop_database().await;
    }
}
