//! Members who could not verify, and the grant to the members of before: against the mock Discord
//! and the test database.
use crate::{
    app::now_secs,
    scheduler::Walk,
    test_support::{limit_of, Live, ME, T},
};
use brim_core::jobs::Job;
use serde_json::{json, Value};
use std::time::Duration;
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
            vec![
                (g, false, 66560, 0),
                (503, false, 0, rank),
                (520, true, 8, 10),
            ],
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

fn grant(g: u64) -> Job {
    Job {
        id: 0,
        guild_id: g as i64,
        kind: super::GRANT.into(),
        payload: json!({}),
        attempts: 0,
    }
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
    super::deadline(&t.app, t.g(0), &limit_of(851))
        .await
        .unwrap();
    assert_eq!(kicks(), 0, "removed for a check nobody could take");
    let mut limits = t.take(super::DEADLINE).await;
    limits.sort_by_key(|l| l.1["user"].as_u64());
    assert_eq!(limits.len(), 2, "{limits:?}");
    assert!(limits.iter().all(|l| l.2 > 500), "{limits:?}");
    let said = || t.calls("POST /channels/88/messages");
    assert_eq!(said(), 1);
    assert!(closed(&t, g).await.unwrap().contains("<@&503>"));
    super::deadline(&t.app, t.g(0), &limit_of(851))
        .await
        .unwrap();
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
    super::deadline(&t.app, t.g(0), &limit_of(851))
        .await
        .unwrap();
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
    super::deadline(&t.app, t.g(0), &limit_of(851))
        .await
        .unwrap();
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
    let said = || t.calls("POST /channels/88/messages");
    assert_eq!(said(), 1);
    // The other bot goes on. Ten minutes later the button is posted again, as often as before, and
    // deleted again: staff know it already, and the time limits do not begin again each time.
    let limit = 86_400;
    let set = "UPDATE scheduled_jobs SET run_at = now() + interval '1 hour'
               WHERE guild_id = $1 AND kind = 'verify_deadline'";
    super::deadline(&t.app, t.g(0), &limit_of(851))
        .await
        .unwrap();
    run(&t, g, set).await;
    let left = || async {
        let sql = "SELECT extract(epoch FROM run_at - now())::bigint FROM scheduled_jobs
                   WHERE guild_id = $1 AND kind = 'verify_deadline' ORDER BY 1 LIMIT 1";
        let at: i64 = sqlx::query_scalar(sql)
            .bind(g as i64)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
        at
    };
    run(
        &t,
        g,
        r#"INSERT INTO guild_config (guild_id, version, config)
           SELECT guild_id, 2, jsonb_set(config, '{verification,time_limit_ms}', '86400000')
           FROM guild_config WHERE guild_id = $1"#,
    )
    .await;
    t.app.forget_cfg(g);
    for round in 1..=2 {
        super::panel::age(t.g(0));
        super::no_way_in(&t.app, t.g(0)).await.unwrap();
        // The mock gives each message the same id: this one is there.
        t.set(|m| m.gone_messages.clear());
        // Seen a moment later, before it is deleted again.
        super::no_way_in(&t.app, t.g(0)).await.unwrap();
        assert!(closed(&t, g).await.is_some(), "round {round}");
        for _ in 0..3 {
            delete(noted().await).await.unwrap();
        }
        assert_eq!((said(), kicks()), (1, 0), "round {round}");
        assert!(closed(&t, g).await.is_some(), "round {round}");
        assert!((500..=3600).contains(&left().await), "round {round}");
    }
    // It stops, and the button stays: members can verify, with their whole time.
    super::panel::age(t.g(0));
    super::no_way_in(&t.app, t.g(0)).await.unwrap();
    t.set(|m| m.gone_messages.clear());
    super::panel::age(t.g(0));
    super::no_way_in(&t.app, t.g(0)).await.unwrap();
    assert_eq!(closed(&t, g).await, None);
    assert!(left().await > limit - 60);
    end(&t).await;
}

/// @everyone does not see the verification channel: new members are not removed for it, and the
/// note goes when it is right again or verification is turned off.
#[tokio::test]
async fn a_channel_new_members_do_not_see_removes_nobody() {
    let Some(t) = T::new(144).await else { return };
    let g = server(&t, 0, 1, &[851]).await;
    let kicks = || t.calls(&format!("DELETE /guilds/{g}/members/"));
    let everyone = |perms: u64| {
        t.set(|m| m.roles.get_mut(&g).unwrap()[0].2 = perms);
        t.app.invalidate_guild(t.g(0));
        super::panel::age(t.g(0));
    };
    everyone(0);
    super::deadline(&t.app, t.g(0), &limit_of(851))
        .await
        .unwrap();
    assert_eq!(kicks(), 0);
    let why = closed(&t, g).await.unwrap();
    assert!(why.contains("@everyone View Channel"), "{why}");
    // What the channel itself says of @everyone counts first.
    let own = |allow: &str, deny: &str| {
        let o = json!({"id": g.to_string(), "type": 0, "allow": allow, "deny": deny});
        t.set(|m| {
            m.text_channels.remove(&700);
            m.channel_guild.insert(700, g);
            m.overwrites.insert(700, vec![o]);
        });
        super::panel::age(t.g(0));
    };
    own("66560", "0");
    super::no_way_in(&t.app, t.g(0)).await.unwrap();
    assert_eq!(closed(&t, g).await, None);
    everyone(66560);
    own("0", "1024");
    super::no_way_in(&t.app, t.g(0)).await.unwrap();
    assert!(closed(&t, g).await.is_some());
    run(
        &t,
        g,
        r#"INSERT INTO guild_config (guild_id, version, config)
           SELECT guild_id, 2, jsonb_set(config, '{verification,enabled}', 'false')
           FROM guild_config WHERE guild_id = $1"#,
    )
    .await;
    t.app.forget_cfg(g);
    super::no_way_in(&t.app, t.g(0)).await.unwrap();
    assert_eq!(closed(&t, g).await, None, "it stays after verification");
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
            false => super::deadline(&t.app, t.g(i), &limit_of(851))
                .await
                .unwrap(),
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

/// A quarantine that begins while a role is on its way did not see it: the role is taken back, in
/// the pass over everyone and for a member who verified.
#[tokio::test]
async fn a_quarantine_during_a_give_takes_the_role_back() {
    let Some(t) = T::new(928).await else { return };
    for (i, pass) in [(0, true), (1, false)] {
        let g = server(&t, i, 1, &[851]).await;
        t.set(|m| m.slow = vec![(format!("/guilds/{g}/members/851/roles/503"), 500)]);
        run(
            &t,
            g,
            "INSERT INTO verify_started (guild_id, on_at) VALUES ($1, now())",
        )
        .await;
        let give = async {
            match pass {
                true => super::grant_all(&t.app, t.g(i), &grant(g)).await.unwrap(),
                false => {
                    let c = t.app.cfg(g).await.unwrap();
                    let e = super::self_grant(&t.app, t.g(i), Id::new(851), &c.verification).await;
                    assert_eq!(e.unwrap_err().to_string(), super::QUARANTINED);
                }
            }
        };
        let hold = async {
            // The slow request, the give itself, is under way.
            let mut busy = 0;
            while busy < 20 {
                tokio::time::sleep(Duration::from_millis(5)).await;
                let now = t.mock.lock().unwrap().inflight > 0;
                busy = if now { busy + 1 } else { 0 };
            }
            run(
                &t,
                g,
                "INSERT INTO quarantines (guild_id, user_id, saved_roles) VALUES ($1, 851, '{}')",
            )
            .await;
        };
        tokio::join!(give, hold);
        let roles = t.mock.lock().unwrap().members[&(g, 851)].clone();
        assert!(roles.is_empty(), "pass {pass}: quarantined with {roles:?}");
    }
    end(&t).await;
}

/// Inside one page of members: verification turned off stops the pass within seconds, and a raid
/// makes it wait with its place saved.
#[tokio::test]
async fn the_pass_stops_inside_a_page() {
    let Some(t) = T::new(929).await else { return };
    let users: Vec<u64> = (851..=862).collect();
    for (i, raid) in [(0, false), (1, true)] {
        let g = server(&t, i, 1, &users).await;
        run(
            &t,
            g,
            "INSERT INTO verify_started (guild_id, on_at) VALUES ($1, now())",
        )
        .await;
        t.set(|m| m.slow = vec![("/roles/503".into(), 700)]);
        brim_core::jobs::enqueue_once(&t.app.pool, g as i64, super::GRANT, now_secs())
            .await
            .unwrap();
        let id: i64 = sqlx::query_scalar(
            "UPDATE scheduled_jobs SET locked_until = now() + interval '5 minutes'
             WHERE guild_id = $1 AND kind = 'verify_grant_all' RETURNING id",
        )
        .bind(g as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        let job = Job { id, ..grant(g) };
        let stop = async {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            if raid {
                let now = crate::automod::now_ms();
                let raid =
                    brim_automod::join::RaidDetector::restored(now, now + 600_000, String::new());
                t.app.raids.lock().unwrap().insert(g, raid);
                return;
            }
            run(
                &t,
                g,
                r#"INSERT INTO guild_config (guild_id, version, config)
                   SELECT guild_id, 2, jsonb_set(config, '{verification,enabled}', 'false')
                   FROM guild_config WHERE guild_id = $1"#,
            )
            .await;
            t.app.forget_cfg(g);
        };
        let (done, _) = tokio::join!(super::grant_all(&t.app, t.g(i), &job), stop);
        let got = {
            let m = t.mock.lock().unwrap();
            users
                .iter()
                .filter(|u| !m.members[&(g, **u)].is_empty())
                .count()
        };
        assert!((1..=6).contains(&got), "raid {raid}: {got} of 12");
        let wait: Option<i64> = sqlx::query_scalar(
            "SELECT extract(epoch FROM locked_until - now())::bigint FROM scheduled_jobs WHERE id = $1",
        )
        .bind(id)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        let left = t.take(super::GRANT).await;
        if raid {
            assert!(done.is_err(), "held");
            // The bot itself is looked at too.
            assert_eq!(left[0].1["seen"], json!(got + 1), "the place is saved");
            assert!((30..=60).contains(&wait.unwrap()), "{wait:?}");
        } else {
            done.unwrap();
        }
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
    // A gap of one shard moves the limits of its servers only.
    use twilight_model::gateway::ShardId;
    let mine = (g >> 22) as u32 % 1000;
    for (shard, want) in [((mine + 1) % 1000, 900), (mine, 1200)] {
        // Paused until 300 seconds ago, not connected for 600.
        sqlx::query(
            "UPDATE scheduled_jobs SET run_at = now() + interval '900 seconds',
                    payload = jsonb_build_object('user', 4, 'paused_until', $2::bigint)
             WHERE guild_id = $1 AND payload->>'user' = '4'",
        )
        .bind(g)
        .bind(now - 300)
        .execute(&mut *tx)
        .await
        .unwrap();
        super::move_past(&mut *tx, (now - 600) as f64, ShardId::new(shard, 1000))
            .await
            .unwrap();
        let have: i64 = sqlx::query_scalar(
            "SELECT extract(epoch FROM run_at - now())::bigint FROM scheduled_jobs
             WHERE guild_id = $1 AND payload->>'user' = '4'",
        )
        .bind(g)
        .fetch_one(&mut *tx)
        .await
        .unwrap();
        assert!((have - want).abs() <= 10, "{have}, not {want}");
    }
    tx.rollback().await.unwrap();
    t.cleanup().await;
}

/// One member Discord refuses the role, and one a raid caught a while ago: the pass is done all the
/// same, the time limits of the others start, and these two get none. The refused one is tried
/// again alone, without the member list.
#[tokio::test]
async fn one_refused_member_holds_nobody_back() {
    let Some(t) = T::new(932).await else { return };
    let g = server(&t, 0, 1, &[851, 852, 853]).await;
    run(
        &t,
        g,
        "INSERT INTO raid_log (guild_id, raid_ms, user_id, name) VALUES ($1, 1, 853, 'x')",
    )
    .await;
    run(
        &t,
        g,
        "INSERT INTO verify_started (guild_id, on_at) VALUES ($1, now())",
    )
    .await;
    t.set(|m| m.refuse_member = Some(852));
    super::grant_all(&t.app, t.g(0), &grant(g)).await.unwrap();
    let pass = brim_core::verify_pass::read(&t.app.pool, g as i64, &[503], 0)
        .await
        .unwrap();
    assert_eq!(pass.state, brim_core::verify_pass::State::Done);
    assert_eq!((pass.missed, pass.raiders), (1, 1), "nobody hears of them");
    assert!(t.take(super::GRANT).await.is_empty(), "a read of everyone");
    // 854 came in later and never verified.
    t.set(|m| {
        m.members.insert((g, 854), vec![]);
    });
    super::sweep(&t.app, t.g(0), &Walk::whole()).await.unwrap();
    let limits = t.take(super::DEADLINE).await;
    assert_eq!(limits.len(), 1, "{limits:?}");
    assert_eq!(limits[0].1["user"], 854);
    assert!(t.take(super::GRANT).await.is_empty());
    assert!(t.take("verify_sweep").await.is_empty(), "the sweep waits");
    // Tried alone each hour, until it works.
    let pages = || t.mock.lock().unwrap().member_pages;
    let before = pages();
    let alone = || async {
        let jobs = t.take(super::GIVE).await;
        assert!(jobs.len() == 1 && jobs[0].1["user"] == 852, "{jobs:?}");
        assert!(jobs[0].2 > 3500, "{jobs:?}");
        super::give_one(&t.app, t.g(0), Id::new(852)).await.unwrap();
    };
    alone().await;
    t.set(|m| m.refuse_member = None);
    alone().await;
    assert!(t.take(super::GIVE).await.is_empty());
    assert_eq!(pages(), before, "it read the member list");
    assert_eq!(t.mock.lock().unwrap().members[&(g, 852)], [503]);
    end(&t).await;
}

/// Members can verify again: the first limit that looks starts all of them again, also those the
/// worker took from the queue together with it.
#[tokio::test]
async fn a_limit_taken_with_the_others_starts_again_too() {
    let Some(t) = T::new(933).await else { return };
    let g = server(&t, 0, 1, &[851, 852]).await;
    run(
        &t,
        g,
        "UPDATE config_handled SET verify_closed = 'No button.' WHERE guild_id = $1",
    )
    .await;
    let mut jobs = vec![];
    for user in [851, 852] {
        let job = json!({"user": user});
        let id =
            brim_core::jobs::enqueue(&t.app.pool, g as i64, super::DEADLINE, job, now_secs() - 5)
                .await
                .unwrap();
        jobs.push(Job {
            id,
            ..limit_of(user)
        });
    }
    t.exec("UPDATE scheduled_jobs SET locked_until = now() + interval '1 minute', attempts = 1 WHERE guild_id = $1")
        .await;
    super::deadline(&t.app, t.g(0), &jobs[0]).await.unwrap();
    assert_eq!(closed(&t, g).await, None, "members can verify again");
    let e = super::deadline(&t.app, t.g(0), &jobs[1]).await;
    assert_eq!(t.calls(&format!("DELETE /guilds/{g}/members/")), 0);
    assert!(e.unwrap_err().is::<crate::channel_push::Held>());
    let row: (i32, bool, bool) = sqlx::query_as(
        "SELECT attempts, locked_until IS NULL, run_at > now() + interval '1 minute'
         FROM scheduled_jobs WHERE id = $1",
    )
    .bind(jobs[1].id)
    .fetch_one(&t.app.pool)
    .await
    .unwrap();
    assert_eq!(row, (0, true, true), "given back, no try counted");
    end(&t).await;
}

/// A member in a real quarantine cannot verify, so no time runs for them, also after they left and
/// came back. The whole limit starts after the release.
#[tokio::test]
async fn no_time_runs_in_a_real_quarantine() {
    let Some(t) = T::new(934).await else { return };
    let g = server(&t, 0, 1, &[851]).await;
    let kicks = || t.calls(&format!("DELETE /guilds/{g}/members/"));
    run(
        &t,
        g,
        "INSERT INTO quarantines (guild_id, user_id, saved_roles) VALUES ($1, 851, '{}')",
    )
    .await;
    let look = |from: Vec<(u64, Value, i64)>| Job {
        payload: from[0].1.clone(),
        ..limit_of(851)
    };
    super::deadline(&t.app, t.g(0), &limit_of(851))
        .await
        .unwrap();
    assert_eq!(kicks(), 0, "removed out of a quarantine");
    let waits = t.take(super::DEADLINE).await;
    assert_eq!(waits.len(), 1);
    super::deadline(&t.app, t.g(0), &look(waits)).await.unwrap();
    // They leave and come back, twice.
    for _ in 0..2 {
        super::on_join(&t.app, t.g(0), Id::new(851), false, false, None, None).await;
    }
    let waits = t.take(super::DEADLINE).await;
    assert_eq!(waits.len(), 1, "{waits:?}");
    run(&t, g, "DELETE FROM quarantines WHERE guild_id = $1").await;
    super::deadline(&t.app, t.g(0), &look(waits)).await.unwrap();
    assert_eq!(kicks(), 0, "no time after the release");
    let limit = t.take(super::DEADLINE).await;
    assert!(
        limit.len() == 1 && (110..=120).contains(&limit[0].2),
        "{limit:?}"
    );
    super::deadline(&t.app, t.g(0), &look(limit)).await.unwrap();
    assert_eq!(kicks(), 1);
    end(&t).await;
}

/// Another bot gives each new member a role that shows the channel: members can verify, so nobody
/// is told otherwise, and the limit counts for who holds the role.
#[tokio::test]
async fn a_role_given_at_the_join_can_show_the_channel() {
    let Some(t) = T::new(935).await else { return };
    let g = server(&t, 0, 1, &[851, 852]).await;
    let kicks = |u: u64| t.calls(&format!("DELETE /guilds/{g}/members/{u}"));
    let seen_by = |id: u64, perms: u64| {
        t.set(|m| {
            m.members.insert((g, 851), vec![id]);
            let all = m.roles.get_mut(&g).unwrap();
            all[0].2 = 0;
            all.truncate(3);
            all.push((id, false, perms, 2));
        });
        t.app.invalidate_guild(t.g(0));
        super::panel::age(t.g(0));
    };
    t.set(|m| {
        m.text_channels.remove(&700);
        m.channel_guild.insert(700, g);
        m.overwrites.insert(700, vec![]);
    });
    // A role of staff is none that a new member gets.
    seen_by(504, 8);
    super::deadline(&t.app, t.g(0), &limit_of(852))
        .await
        .unwrap();
    assert!(closed(&t, g).await.unwrap().contains("@everyone"));
    seen_by(504, 66560);
    super::no_way_in(&t.app, t.g(0)).await.unwrap();
    assert_eq!(closed(&t, g).await, None, "called closed");
    t.take(super::DEADLINE).await;
    // This one did not get the role: not removed, and looked at again.
    super::deadline(&t.app, t.g(0), &limit_of(852))
        .await
        .unwrap();
    assert_eq!((kicks(852), t.take(super::DEADLINE).await.len()), (0, 1));
    assert_eq!(closed(&t, g).await, None);
    super::deadline(&t.app, t.g(0), &limit_of(851))
        .await
        .unwrap();
    assert_eq!(kicks(851), 1);
    end(&t).await;
}

/// The time limit was made longer after the join: the limit runs on until the new end, unless the
/// member has a later one already.
#[tokio::test]
async fn a_longer_limit_keeps_the_ones_that_run() {
    let Some(t) = T::new(936).await else { return };
    let g = server(&t, 0, 1, &[851]).await;
    t.set(|m| m.just_joined.push(851));
    super::deadline(&t.app, t.g(0), &limit_of(851))
        .await
        .unwrap();
    let limit = t.take(super::DEADLINE).await;
    assert!(
        limit.len() == 1 && (100..=121).contains(&limit[0].2),
        "{limit:?}"
    );
    // The limit of a new join is there: the one of the join before ends.
    super::on_join(&t.app, t.g(0), Id::new(851), false, false, None, None).await;
    super::deadline(&t.app, t.g(0), &limit_of(851))
        .await
        .unwrap();
    assert_eq!(t.take(super::DEADLINE).await.len(), 1);
    assert_eq!(t.calls(&format!("DELETE /guilds/{g}/members/")), 0);
    end(&t).await;
}
