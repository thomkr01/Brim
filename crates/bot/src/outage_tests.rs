//! An outage or a long wait of Discord in the middle of work: nothing is lost, and nothing is done
//! or said twice.
use crate::{
    app::now_secs,
    quarantine_tests::{listed_permits, roles, server},
    test_support::T,
};
use brim_core::jobs::{self, Job};
use brim_logging::{Log, LogKind};
use serde_json::{json, Value};
use twilight_model::{gateway::event::Event, id::Id};

const Q: u64 = 500;
const ROLE: u64 = 501;
const VERIFIED: u64 = 503;
const OTHER: u64 = 504;
const LOGS: &str = "POST /channels/88/messages";

/// A job that a worker claimed.
async fn claimed(t: &T, kind: &str, payload: Value) -> Job {
    let g = t.g(0).get() as i64;
    let id = jobs::enqueue(&t.app.pool, g, kind, payload.clone(), now_secs()).await;
    Job {
        id: id.unwrap(),
        guild_id: g,
        kind: kind.into(),
        payload,
        attempts: 1,
    }
}

/// The job with the place that its last try saved.
async fn next_try(t: &T, mut job: Job) -> Job {
    job.payload = sqlx::query_scalar("SELECT payload FROM scheduled_jobs WHERE id = $1")
        .bind(job.id)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
    job
}

fn role_call(t: &T, method: &str, user: u64, role: u64) -> String {
    format!("{method} /guilds/{}/members/{user}/roles/{role}", t.g(0))
}

/// A new version of the settings.
async fn save(t: &T, config: Value) {
    sqlx::query("INSERT INTO guild_config (guild_id, version, config) VALUES ($1, 2, $2)")
        .bind(t.g(0).get() as i64)
        .bind(config)
        .execute(&t.app.pool)
        .await
        .unwrap();
    t.app.forget_cfg(t.g(0).get());
}

async fn migrated(t: &T) {
    t.exec("INSERT INTO permit_members_migrated (guild_id) VALUES ($1)")
        .await;
}

#[tokio::test]
async fn logs_wait_for_the_end_of_an_outage() {
    let Some(t) = T::new(20).await else { return };
    server(&t, 0, json!({})).await;
    let g = t.g(0).get();
    let log = |name: &str| {
        let log = Log::new("Test", 0).line("Name", name);
        crate::events::send_log(&t.app, g, LogKind::AntiNuke, log)
    };
    t.set(|m| m.fail_message_5xx = true);
    for name in ["one", "two", "three"] {
        log(name).await.unwrap();
    }
    assert_eq!(t.calls(LOGS), 1, "the others wait behind the first one");
    t.set(|m| m.fail_message_5xx = false);
    crate::late_logs::last_try(&t.app).await;
    let sent: Vec<Value> = {
        let m = t.mock.lock().unwrap();
        let bodies = m.log.iter().filter_map(|l| l.strip_prefix(LOGS));
        bodies.map(|b| serde_json::from_str(b).unwrap()).collect()
    };
    let embeds = |i: usize| sent[i]["embeds"].as_array().unwrap().len();
    assert_eq!((sent.len(), embeds(1), embeds(2)), (3, 1, 2));
    // Discord may have taken the first one and lost the answer.
    assert!(sent[0]["nonce"].is_string());
    assert_eq!(sent[0]["nonce"], sent[1]["nonce"]);
    assert_ne!(sent[1]["nonce"], sent[2]["nonce"]);
    assert!(!t.app.late_logs.waiting(Id::new(88)));
    log("four").await.unwrap();
    assert_eq!(t.calls(LOGS), 4, "at once again");
    t.cleanup().await;
}

#[tokio::test]
async fn a_new_member_is_quarantined_after_an_outage() {
    let Some(t) = T::new(21).await else { return };
    let cfg = json!({"antinuke": {"quarantine_role": Q.to_string()},
        "verification": {"enabled": true, "mode": "Web", "target": "Everyone",
            "on_fail": "Nothing", "roles": [VERIFIED.to_string()], "channel": "700",
            "quarantine_on_join": true}});
    server(&t, 0, cfg).await;
    let u = t.base * 10 + 1;
    t.set(|m| {
        m.members.insert((t.g(0).get(), u), vec![]);
        m.fail_at = Some(format!("PATCH /guilds/{}/members/{u}", t.g(0)));
    });
    crate::verify::on_join(&t.app, t.g(0), Id::new(u), false, false, None, None).await;
    assert_eq!(roles(&t, 0, u), Some(vec![]));
    let queued = t.take(crate::verify::HOLD).await;
    assert_eq!(queued.len(), 1);
    t.set(|m| m.fail_at = None);
    assert_eq!(queued[0].1["user"], u);
    let from = now_secs();
    let hold = |user: u64, from: i64| crate::verify::hold(&t.app, t.g(0), Id::new(user), from);
    hold(u, from).await.unwrap();
    assert_eq!(roles(&t, 0, u), Some(vec![Q]));
    // Who left, verified or joined again meanwhile stays as they are.
    let (left, verified, again) = (u + 1, u + 2, u + 3);
    t.set(|m| {
        m.members.insert((t.g(0).get(), verified), vec![VERIFIED]);
        m.members.insert((t.g(0).get(), again), vec![]);
        m.joined.insert((t.g(0).get(), again), from + 60);
    });
    for user in [left, verified, again] {
        hold(user, from).await.unwrap();
    }
    assert_eq!(roles(&t, 0, left), None);
    assert_eq!(roles(&t, 0, verified), Some(vec![VERIFIED]));
    assert_eq!(roles(&t, 0, again), Some(vec![]));
    // A release by staff ends the job, also when the member is in no quarantine yet.
    claimed(
        &t,
        crate::verify::HOLD,
        json!({"user": again, "from": from}),
    )
    .await;
    let release = brim_antinuke::Inverse::Unquarantine { user: again };
    crate::antinuke::run_inverse(&t.app, t.g(0), &release)
        .await
        .unwrap();
    assert!(t.take(crate::verify::HOLD).await.is_empty());
    // Turned off meanwhile.
    let off = json!({"verification": {"enabled": false}});
    save(&t, off).await;
    t.set(|m| m.joined.clear());
    hold(again, from).await.unwrap();
    assert_eq!(roles(&t, 0, again), Some(vec![]));
    t.cleanup().await;
}

#[tokio::test]
async fn the_permit_sync_goes_on_over_an_outage_and_fails_at_the_end() {
    let Some(t) = T::new(22).await else { return };
    server(&t, 0, json!({})).await;
    let (_, links) = listed_permits(&t, 0).await;
    migrated(&t).await;
    let users = [1, 2, 3].map(|n| t.base * 10 + n);
    for u in users {
        t.set(|m| drop(m.members.insert((t.g(0).get(), u), vec![])));
        sqlx::query(
            "INSERT INTO permit_members (permit_id, guild_id, user_id) VALUES ($1, $2, $3)",
        )
        .bind(links)
        .bind(t.g(0).get() as i64)
        .bind(u as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
    }
    let has = || users.map(|u| roles(&t, 0, u) == Some(vec![VERIFIED]));
    t.set(|m| m.fail_at = Some(role_call(&t, "PUT", users[0], VERIFIED)));
    assert!(crate::permit_sync::sync(&t.app, t.g(0)).await.is_err());
    assert_eq!(has(), [false, true, true]);
    t.set(|m| {
        m.fail_at = None;
        m.held = Some((role_call(&t, "PUT", users[0], VERIFIED), 100));
    });
    let e = crate::permit_sync::sync(&t.app, t.g(0)).await.unwrap_err();
    assert!(crate::http_err::wait_secs(&e).is_some(), "{e:?}");
    t.set(|m| m.held = None);
    crate::permit_sync::sync(&t.app, t.g(0)).await.unwrap();
    assert_eq!(has(), [true; 3]);
    t.cleanup().await;
}

#[tokio::test]
async fn the_dangerous_role_sweep_counts_each_member_once() {
    let Some(t) = T::new(23).await else { return };
    server(&t, 0, json!({"misc": {"enforce_permits": true}})).await;
    migrated(&t).await;
    let users = [1, 2, 3].map(|n| t.base * 10 + n);
    t.set(|m| {
        let g = t.g(0).get();
        m.roles.get_mut(&g).unwrap().push((511, false, 8, 7));
        for u in users {
            m.members.insert((g, u), vec![511]);
        }
        m.fail_at = Some(role_call(&t, "DELETE", users[1], 511));
    });
    let job = claimed(&t, crate::antinuke::ENFORCE_SWEEP, json!({})).await;
    let sweep = |job: &Job| {
        let walk = crate::scheduler::Walk::of(job);
        let (app, g) = (t.app.clone(), t.g(0));
        async move { crate::antinuke::enforce_sweep(&app, g, &walk).await }
    };
    assert!(sweep(&job).await.is_err());
    let left = || users.map(|u| roles(&t, 0, u).unwrap().len());
    assert_eq!((left(), t.calls(LOGS)), ([0, 1, 0], 0));
    t.set(|m| m.fail_at = None);
    sweep(&next_try(&t, job).await).await.unwrap();
    assert_eq!((left(), t.calls(LOGS)), ([0; 3], 1));
    let m = t.mock.lock().unwrap().log.join("\n");
    assert!(m.contains("3 members"), "{}", m.lines().last().unwrap());
    t.cleanup().await;
}

#[tokio::test]
async fn a_member_with_a_part_of_the_verified_roles_gets_the_rest() {
    let Some(t) = T::new(24).await else { return };
    let cfg = json!({"verification": {"enabled": true, "mode": "Captcha", "target": "Everyone",
        "roles": [VERIFIED.to_string(), OTHER.to_string()], "channel": "700"}});
    server(&t, 0, cfg).await;
    let users = [1, 2].map(|n| t.base * 10 + n);
    t.set(|m| {
        for u in users {
            m.members.insert((t.g(0).get(), u), vec![]);
        }
    });
    crate::verify::on_saved(&t.app, t.g(0)).await.unwrap();
    t.take(crate::verify::GRANT).await;
    t.set(|m| m.fail_at = Some(role_call(&t, "PUT", users[0], OTHER)));
    let job = claimed(&t, crate::verify::GRANT, json!({})).await;
    let first = crate::verify::grant_all(&t.app, t.g(0), &job).await;
    assert!(first.is_err());
    assert_eq!(roles(&t, 0, users[0]), Some(vec![VERIFIED]));
    // The first role of the next member is given, but the answer is lost.
    t.set(|m| {
        m.fail_at = None;
        m.lose_at = Some(role_call(&t, "PUT", users[1], VERIFIED));
    });
    let job = next_try(&t, job).await;
    let second = crate::verify::grant_all(&t.app, t.g(0), &job).await;
    assert!(second.is_err());
    let job = next_try(&t, job).await;
    crate::verify::grant_all(&t.app, t.g(0), &job)
        .await
        .unwrap();
    for u in users {
        assert_eq!(roles(&t, 0, u), Some(vec![VERIFIED, OTHER]));
    }
    t.cleanup().await;
}

/// Messages sent now, as Discord deletes only those together.
fn sent_now(n: u64) -> Vec<Id<twilight_model::id::marker::MessageMarker>> {
    let ms = now_secs() as u64 * 1000 - 1_420_070_400_000;
    (0..n).map(|i| Id::new((ms << 22) + i)).collect()
}

#[tokio::test]
async fn a_spam_wave_is_deleted_in_few_calls_with_the_same_logs() {
    let Some(t) = T::new(25).await else { return };
    server(&t, 0, json!({})).await;
    crate::invites::set_app(&t.app);
    let (g, channel) = (t.g(0), Id::new(t.base + 70));
    let wave = |ids: &[Id<_>]| {
        let all = ids
            .iter()
            .map(|&m| crate::deletes::delete(&t.app, g, channel, m));
        futures_util::future::join_all(all)
    };
    let ids = sent_now(50);
    // One of them twice: two rules can hit the same message.
    wave(&[&ids[..], &ids[49..]].concat()).await;
    let bulk = format!("POST /channels/{channel}/messages/bulk-delete");
    assert_eq!((t.calls("DELETE /channels/"), t.calls(&bulk)), (1, 1));
    assert!(t.app.deletes.ours(&ids[1..]));
    assert!(!t.app.deletes.ours(&ids), "the first one went alone");
    // One that is gone already and one that is too old for the call for several do not stop the rest.
    t.set(|m| m.log.clear());
    let mut mixed = sent_now(400)[300..305].to_vec();
    mixed.insert(2, Id::new(5));
    wave(&mixed).await;
    assert_eq!((t.calls("DELETE /channels/"), t.calls(&bulk)), (2, 1));
    // Discord does not take them together: one by one, and one of them is gone.
    t.set(|m| {
        m.log.clear();
        m.no_bulk = true;
        m.gone_messages = vec![mixed[4].get()];
    });
    wave(&mixed).await;
    assert_eq!((t.calls("DELETE /channels/"), t.calls(&bulk)), (6, 1));
    assert!(t.take("delete_message").await.is_empty());
    t.set(|m| m.no_bulk = false);
    // An outage: each one becomes a job.
    let ids = &sent_now(200)[100..];
    t.set(|m| m.fail_at = Some(bulk.clone()));
    wave(ids).await;
    assert_eq!(t.take("delete_message").await.len(), 99);
    // Only old ones: no call for several.
    t.set(|m| {
        m.fail_at = None;
        m.log.clear();
    });
    let old: Vec<_> = (1..4).map(Id::new).collect();
    wave(&old).await;
    assert_eq!((t.calls("DELETE /channels/"), t.calls(&bulk)), (3, 0));
    t.cleanup().await;
}

#[tokio::test]
async fn a_bulk_delete_of_brim_is_logged_as_single_deletes() {
    let Some(t) = T::new(26).await else { return };
    let logging = json!({"logging": {"routes": {"message": "88"}}});
    t.server_config(0, t.owner(), logging).await;
    let private = (false, std::time::Instant::now());
    let place = (t.g(0), Id::new(88));
    t.app.log_public.lock().unwrap().insert(place, private);
    crate::invites::set_app(&t.app);
    let (g, channel) = (t.g(0), Id::new(t.base + 70));
    let ids = sent_now(4);
    let all = ids
        .iter()
        .map(|&m| crate::deletes::delete(&t.app, g, channel, m));
    futures_util::future::join_all(all).await;
    let shown = || {
        let m = t.mock.lock().unwrap();
        let posts = m.log.iter().filter(|l| l.starts_with(LOGS));
        let text = posts.cloned().collect::<String>();
        // Each delete says when its message was sent, a bulk delete how many there were.
        (
            text.matches("**Sent:**").count(),
            text.matches("**Count:**").count(),
        )
    };
    let event = |ids: &[Id<_>]| {
        Event::MessageDeleteBulk(
            twilight_model::gateway::payload::incoming::MessageDeleteBulk {
                channel_id: channel,
                guild_id: Some(g),
                ids: ids.to_vec(),
            },
        )
    };
    for (deleted, want) in [(&ids[1..], (3, 0)), (&ids[..], (3, 1))] {
        // In a task of its own, as in the bot: its frames are large.
        let handle = crate::events::handle(t.app.clone(), event(deleted), Default::default());
        tokio::spawn(handle).await.unwrap();
        for _ in 0..100 {
            if shown() == want {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(shown(), want);
    }
    t.cleanup().await;
}

#[tokio::test]
async fn a_sticky_role_given_in_a_quarantine_is_taken_after_an_outage() {
    let Some(t) = T::new(28).await else { return };
    let cfg = json!({"sticky_roles": {"enabled": true},
        "antinuke": {"quarantine_role": Q.to_string()}});
    server(&t, 0, cfg).await;
    let u = t.base * 10 + 1;
    t.set(|m| drop(m.members.insert((t.g(0).get(), u), vec![ROLE])));
    sqlx::query("INSERT INTO quarantines (guild_id, user_id, saved_roles) VALUES ($1, $2, '{}')")
        .bind(t.g(0).get() as i64)
        .bind(u as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
    // The mock's members joined in 2020.
    let payload = json!({"user": u, "roles": [ROLE], "joined_at": 1_577_836_800_000_000i64});
    let job = claimed(&t, crate::sticky::KIND, payload).await;
    crate::sticky::run_job(&t.app, t.g(0), &job).await.unwrap();
    assert_eq!(roles(&t, 0, u), Some(vec![Q]));
    // Out of quarantine, with Sticky roles turned off meanwhile: nothing is given.
    t.exec("DELETE FROM quarantines WHERE guild_id = $1").await;
    t.exec(
        "INSERT INTO member_roles (guild_id, user_id, roles, joined_at)
         SELECT $1, (payload->>'user')::bigint, '{}', to_timestamp(1577836800)
         FROM scheduled_jobs WHERE guild_id = $1",
    )
    .await;
    t.set(|m| drop(m.members.insert((t.g(0).get(), u), vec![])));
    save(&t, json!({"sticky_roles": {"enabled": false}})).await;
    crate::sticky::run_job(&t.app, t.g(0), &job).await.unwrap();
    assert_eq!(roles(&t, 0, u), Some(vec![]));
    t.exec("UPDATE guild_config SET config = '{\"sticky_roles\": {\"enabled\": true}}' WHERE guild_id = $1")
        .await;
    t.app.forget_cfg(t.g(0).get());
    crate::sticky::run_job(&t.app, t.g(0), &job).await.unwrap();
    assert_eq!(
        roles(&t, 0, u),
        Some(vec![ROLE]),
        "it is the setting that stopped it"
    );
    t.cleanup().await;
}

#[tokio::test]
async fn a_full_minute_of_sticky_roles_reads_nothing() {
    let Some(t) = T::new(27).await else { return };
    server(&t, 0, json!({"sticky_roles": {"enabled": true}})).await;
    let u = t.base * 10 + 1;
    let g = t.g(0).get();
    let payload = json!({"user": u, "roles": [ROLE], "joined_at": 1, "tries": 0});
    let job = claimed(&t, crate::sticky::KIND, payload).await;
    let minute = now_secs() / 60;
    t.app
        .sticky_budget
        .lock()
        .unwrap()
        .insert(g, (minute, u32::MAX));
    let e = crate::sticky::run_job(&t.app, t.g(0), &job).await;
    if now_secs() / 60 == minute {
        assert!(e.unwrap_err().is::<crate::channel_push::Held>());
        assert_eq!(t.calls("/guilds/"), 0);
        let waits = "SELECT count(*) FROM scheduled_jobs WHERE guild_id = $1 AND waiting";
        assert_eq!(t.count(waits).await, 1);
    }
    t.cleanup().await;
}
