//! Tests of what ends or undoes a moderation action (deep dive g2a): unban and renewal jobs, lock
//! timers, panic's end, reverts and raid punishments. They run only when DATABASE_URL points at
//! a scratch Postgres; Discord is the mock in `test_support`.
use std::sync::Arc;

use brim_antinuke::Inverse;
use brim_automod::{
    lockdown::{LockKind, Snapshot},
    store,
};
use brim_core::{jobs, permits::Level};
use serde_json::{json, Value};
use twilight_model::{gateway::payload::incoming::MemberAdd, id::Id, util::Timestamp};

use crate::{
    app::now_secs,
    commands::{self, ModKind},
    test_support::T,
};

/// (payload, seconds until it runs) of the pending `kind` jobs of server `i`, oldest first.
async fn pending(t: &T, i: u64, kind: &str) -> Vec<(Value, i64)> {
    sqlx::query_as(
        "SELECT payload, extract(epoch FROM run_at - now())::bigint FROM scheduled_jobs
         WHERE guild_id = $1 AND kind = $2 ORDER BY id",
    )
    .bind(t.g(i).get() as i64)
    .bind(kind)
    .fetch_all(&t.app.pool)
    .await
    .unwrap()
}

async fn enqueue(t: &T, i: u64, kind: &str, payload: Value, in_secs: i64) {
    let g = t.g(i).get() as i64;
    jobs::enqueue(&t.app.pool, g, kind, payload, now_secs() + in_secs)
        .await
        .unwrap();
}

/// The bot ranks above every mock member (they have no roles), so moderation is not refused.
fn bot_on_top(t: &T, i: u64) {
    let info = crate::hierarchy::GuildInfo {
        owner: Id::new(t.owner()),
        roles: Default::default(),
        role_perms: Default::default(),
        managed: Default::default(),
        bots: Default::default(),
        unpermittable: Default::default(),
        parents: Default::default(),
        channels: Default::default(),
        nsfw: Default::default(),
        voice: Default::default(),
        bot_top: 10,
        bot_perms: 1 << 3,
        fetched: std::time::Instant::now(),
    };
    t.app.guilds.lock().unwrap().insert(t.g(i), Arc::new(info));
}

fn iso(secs: i64) -> String {
    Timestamp::from_secs(secs).unwrap().iso_8601().to_string()
}

async fn ban(t: &T, i: u64, user: u64, duration: Option<i64>) {
    let o = Id::new(t.owner());
    let flags = crate::prefix::Flags::default();
    commands::apply_dm(
        &t.app,
        t.g(i),
        o,
        (o, &Level::Owner),
        ModKind::Ban,
        Id::new(user),
        Some("test"),
        duration,
        0,
        flags,
        None,
    )
    .await
    .unwrap();
}

/// Audit 11-17: a softban of someone not in the server is refused, so a banned id stays banned.
#[tokio::test]
async fn a_softban_of_a_non_member_keeps_the_ban() {
    let Some(t) = T::new(735).await else { return };
    // Anti-nuke on, so a permit's bans and kicks have a limit.
    t.server_config(0, t.owner(), json!({"antinuke": {"enabled": true}}))
        .await;
    t.ban(0, 7351, "raider");
    let o = Id::new(t.owner());
    let flags = crate::prefix::Flags {
        soft: true,
        ..Default::default()
    };
    let (gid, user) = (t.g(0), Id::new(7351));
    let done = commands::apply_dm(
        &t.app,
        gid,
        o,
        (o, &Level::Owner),
        ModKind::Ban,
        user,
        None,
        None,
        0,
        flags,
        None,
    )
    .await
    .unwrap();
    assert!(done.text.contains("not in the server"), "{}", done.text);
    assert!(t.banned(0, 7351).is_some(), "the softban lifted the ban");
    // A member who is left out is no use of the command: the limit counts neither.
    t.set(|m| {
        m.members.insert((gid.get(), 7352), vec![]);
    });
    let flags = crate::prefix::Flags {
        voice: true,
        ..Default::default()
    };
    bot_on_top(&t, 0);
    let staff = Level::Custom {
        rank: 1,
        perms: vec!["kick".into()],
        whitelist: vec![],
        limits: Default::default(),
    };
    let kick = commands::apply_dm(
        &t.app,
        gid,
        o,
        (Id::new(t.base + 5), &staff),
        ModKind::Kick,
        Id::new(7352),
        None,
        None,
        0,
        flags,
        None,
    )
    .await
    .unwrap();
    assert!(kick.text.contains("Skipped"), "{}", kick.text);
    let uses = "SELECT count(*) FROM command_uses WHERE guild_id = $1";
    assert_eq!(t.count(uses).await, 0);
    t.cleanup().await;
}

/// D8: panic's end lifts only a role lock it made; a lifted lock takes its own timer with it.
#[tokio::test]
async fn panic_end_and_unlock_leave_locks_they_did_not_make() {
    let Some(t) = T::new(70).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    let (g, gid) = (t.g(0).get(), t.g(0));
    let role = Snapshot {
        kind: Some(LockKind::Role),
        ..Default::default()
    };
    store::save_lock(&t.app.pool, g, &role).await.unwrap();
    store::lock_done(&t.app.pool, g, &role).await.unwrap();
    // A manual lock was there first, so panic's own lock returned false.
    crate::panic::end(&t.app, gid, &json!({"unlock": true, "locked": false}))
        .await
        .unwrap();
    let active = crate::lockdown::active(&t.app, gid).await.unwrap();
    assert_eq!(active, [LockKind::Role], "panic's end lifted a manual lock");
    // The lock's own timer and another lock's timer; a manual unlock drops only the first.
    enqueue(&t, 0, "unlock", json!({"lock": LockKind::Role}), 600).await;
    enqueue(&t, 0, "unlock", json!({"lock": LockKind::Channel(5)}), 600).await;
    let lifted = crate::lockdown::unlock(&t.app, gid, Some(&LockKind::Role))
        .await
        .unwrap();
    assert_eq!(lifted, 1);
    let timers: Vec<Value> = pending(&t, 0, "unlock")
        .await
        .into_iter()
        .map(|j| j.0)
        .collect();
    assert_eq!(timers, [json!({"lock": LockKind::Channel(5)})]);
    // A panic_end job from before `locked` existed still unlocks.
    store::save_lock(&t.app.pool, g, &role).await.unwrap();
    crate::panic::end(&t.app, gid, &json!({"unlock": true}))
        .await
        .unwrap();
    assert!(crate::lockdown::active(&t.app, gid)
        .await
        .unwrap()
        .is_empty());
    t.exec("DELETE FROM lock_snapshots WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// "Unlock" of one lock on the dashboard names the lock and who pressed: it counts as staff's.
#[tokio::test]
async fn an_unlock_of_one_lock_by_staff_counts_as_staff() {
    let Some(t) = T::new(790).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    let (g, gid) = (t.g(0).get(), t.g(0));
    let role = Snapshot {
        kind: Some(LockKind::Role),
        ..Default::default()
    };
    store::save_lock(&t.app.pool, g, &role).await.unwrap();
    store::lock_done(&t.app.pool, g, &role).await.unwrap();
    let job = brim_core::jobs::Job {
        id: 0,
        guild_id: gid.get() as i64,
        kind: "unlock".into(),
        payload: json!({"lock": LockKind::Role, "by": t.owner().to_string()}),
        attempts: 1,
    };
    super::dispatch(&t.app, &job).await.unwrap();
    let by = "SELECT count(*) FROM stat_daily WHERE guild_id = $1 AND kind = 'unlock' AND feature = 'staff'";
    for _ in 0..100 {
        if t.count(by).await > 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(t.count(by).await, 1);
    t.exec("DELETE FROM stat_daily WHERE guild_id = $1").await;
    t.cleanup().await;
}

/// D9: a revert step Discord refused stays unreverted, so the next run or /revert tries it again.
#[tokio::test]
async fn a_failed_revert_step_stays_for_the_next_run() {
    let Some(t) = T::new(71).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    t.ban(0, 700, "nuked");
    t.set(|m| m.fail_delete_channel = true);
    for (action, inv) in [
        ("BanAdd", Inverse::Unban { user: 700 }),
        ("ChannelCreate", Inverse::DeleteChannel { id: 9 }),
    ] {
        sqlx::query("INSERT INTO action_log (guild_id, actor_id, action, target_id, inverse) VALUES ($1, 42, $2, 9, $3)")
            .bind(t.g(0).get() as i64)
            .bind(action)
            .bind(json!(inv))
            .execute(&t.app.pool)
            .await
            .unwrap();
    }
    let sum = crate::antinuke::revert_actor(&t.app, t.g(0), Id::new(42), now_secs() - 60, None)
        .await
        .unwrap();
    assert_eq!(
        (sum.ops, sum.failed),
        (2, vec![Inverse::DeleteChannel { id: 9 }])
    );
    // The nuke case records only what was undone, not the failed step.
    assert_eq!(sum.done, [Inverse::Unban { user: 700 }]);
    assert_eq!(t.banned(0, 700), None, "the unban ran");
    let left: Vec<(String,)> = sqlx::query_as(
        "SELECT action FROM action_log WHERE guild_id = $1 AND NOT reverted ORDER BY id",
    )
    .bind(t.g(0).get() as i64)
    .fetch_all(&t.app.pool)
    .await
    .unwrap();
    assert_eq!(left, [("ChannelCreate".to_string(),)]);
    t.cleanup().await;
}

/// D13: heat panic is on even when its log cannot be sent, and the caller is not told it failed.
#[tokio::test]
async fn a_failed_heat_panic_log_does_not_fail_the_count() {
    let Some(t) = T::new(72).await else { return };
    let panic = json!({"heat_algorithm": true, "heat_executors": 1});
    t.server_config(
        0,
        t.owner(),
        json!({"panic": panic, "logging": {"fallback": "42"}}),
    )
    .await;
    t.set(|m| m.fail_message = true);
    let r = crate::panic::note(&t.app, t.g(0), Id::new(5), true).await;
    assert!(r.is_ok(), "{r:?}");
    assert!(t
        .app
        .heat_raiders
        .lock()
        .unwrap()
        .contains_key(&t.g(0).get()));
    t.cleanup().await;
}

/// D23: a ban drops the user's older unban job (a temp ban's), keeping only its own.
#[tokio::test]
async fn a_later_ban_drops_an_older_temp_bans_unban() {
    let Some(t) = T::new(73).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    enqueue(&t, 0, "unban", json!({"user": 710}), 600).await;
    enqueue(&t, 0, "unban", json!({"user": 711}), 600).await;
    ban(&t, 0, 710, None).await;
    assert!(t.banned(0, 710).is_some());
    let left = pending(&t, 0, "unban").await;
    assert_eq!(left.len(), 1, "{left:?}");
    assert_eq!(left[0].0, json!({"user": 711}), "another user's job stays");
    // A new temp ban keeps only its own end.
    ban(&t, 0, 711, Some(7200)).await;
    let left = pending(&t, 0, "unban").await;
    assert_eq!(left.len(), 1, "{left:?}");
    assert!(left[0].1 > 7000, "the new temp ban's job: {left:?}");
    t.cleanup().await;
}

/// D26: a new timeout drops an older renewal; a renewal for a member who left retries hourly.
#[tokio::test]
async fn timeout_renewals_end_with_the_timeout() {
    let Some(t) = T::new(75).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    bot_on_top(&t, 0);
    t.set(|m| {
        m.members.insert((t.g(0).get(), 730), vec![]);
    });
    let later = now_secs() + 40 * 86_400;
    enqueue(
        &t,
        0,
        "timeout_renew",
        json!({"user": 730, "until_secs": later}),
        600,
    )
    .await;
    let o = Id::new(t.owner());
    let flags = crate::prefix::Flags::default();
    commands::apply_dm(
        &t.app,
        t.g(0),
        o,
        (o, &Level::Owner),
        ModKind::Timeout,
        Id::new(730),
        None,
        Some(600),
        0,
        flags,
        None,
    )
    .await
    .unwrap();
    assert!(t
        .mock
        .lock()
        .unwrap()
        .timeouts
        .contains_key(&(t.g(0).get(), 730)));
    assert!(
        pending(&t, 0, "timeout_renew").await.is_empty(),
        "old renewal kept"
    );
    // 731 left: Discord keeps the timeout for a rejoin, so the renewal tries again in an hour.
    let job = jobs::Job {
        id: 0,
        guild_id: t.g(0).get() as i64,
        kind: "timeout_renew".into(),
        payload: json!({"user": 731, "until_secs": later}),
        attempts: 0,
    };
    super::dispatch(&t.app, &job).await.unwrap();
    let left = pending(&t, 0, "timeout_renew").await;
    assert_eq!(left.len(), 1, "{left:?}");
    assert!((3590..=3600).contains(&left[0].1), "{left:?}");
    t.cleanup().await;
}

/// D28: an automatic timeout never shortens a longer one.
#[tokio::test]
async fn an_automatic_timeout_keeps_a_longer_one() {
    let Some(t) = T::new(76).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    let (g, week) = (t.g(0).get(), iso(now_secs() + 7 * 86_400));
    t.set(|m| {
        m.members.insert((g, 740), vec![]);
        m.timeouts.insert((g, 740), week.clone());
    });
    commands::timeout(&t.app, t.g(0), Id::new(740), 300, "Automod")
        .await
        .unwrap();
    assert_eq!(t.mock.lock().unwrap().timeouts[&(g, 740)], week);
    // A shorter one is extended.
    t.set(|m| {
        m.timeouts.insert((g, 740), iso(now_secs() + 60));
    });
    commands::timeout(&t.app, t.g(0), Id::new(740), 300, "Automod")
        .await
        .unwrap();
    let until = t.mock.lock().unwrap().timeouts[&(g, 740)].clone();
    let until = Timestamp::parse(&until).unwrap().as_secs();
    assert!(until >= now_secs() + 290, "{until}");
    t.cleanup().await;
}

/// A filter or warn timeout past 28 days is renewed, not cut at Discord's limit.
#[tokio::test]
async fn a_long_automatic_timeout_is_renewed() {
    let Some(t) = T::new(117).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    t.set(|m| {
        m.members.insert((t.g(0).get(), 742), vec![]);
    });
    commands::timeout(&t.app, t.g(0), Id::new(742), 40 * 86_400, "Automod")
        .await
        .unwrap();
    let left = pending(&t, 0, "timeout_renew").await;
    assert_eq!(left.len(), 1, "a renewal is queued: {left:?}");
    t.cleanup().await;
}

fn raid_cfg() -> Value {
    json!({"joinraid": {
        "enabled": true, "count": 3, "span_ms": 60_000, "suspicious_only": false,
        "active_ms": 60_000, "string_patterns": [], "flag_younger_than_ms": null,
        "flag_no_avatar": true, "flag_spammer": false, "id_flag_min": null, "action": "Ban",
    }})
}

async fn join(t: &T, i: u64, u: u64) {
    t.set(|m| {
        m.members.insert((t.g(i).get(), u), vec![]);
    });
    let m: MemberAdd = serde_json::from_value(json!({
        "guild_id": t.g(i).to_string(), "roles": [], "joined_at": "2026-01-01T00:00:00.000000+00:00",
        "deaf": false, "mute": false, "flags": 0,
        "user": {"id": u.to_string(), "username": "raider", "discriminator": "0", "avatar": null},
    }))
    .unwrap();
    // Boxed: the join future is large and a test thread has 2 MB.
    Box::pin(crate::joingate::on_join(&t.app, &m, false, None))
        .await
        .unwrap();
}

/// The Join Gate's test mode records and logs the action and leaves the joiner alone. A renamed
/// member and a retry queued before it are left alone too, and nobody is flagged.
#[tokio::test]
async fn the_join_gate_test_mode_punishes_nobody() {
    let Some(t) = T::new(449).await else { return };
    let gid = t.g(0);
    let user = t.base + 5;
    let gate = json!({"enabled": true, "test_mode": true, "dm_punished": true,
        "no_avatar": {"enabled": true, "action": "Ban"},
        "username_filter": {"enabled": true, "action": "Kick"},
        "username_post_join": true, "username_terms": ["raid"]});
    t.server_config(
        0,
        t.owner(),
        json!({"joingate": gate, "logging": {"fallback": "88"}}),
    )
    .await;
    t.app
        .log_public
        .lock()
        .unwrap()
        .insert((gid, Id::new(88)), (false, std::time::Instant::now()));
    join(&t, 0, user).await;
    let update: twilight_model::gateway::payload::incoming::MemberUpdate =
        serde_json::from_value(json!({
            "guild_id": gid.to_string(), "roles": [], "pending": false, "deaf": false, "mute": false,
            "joined_at": "2026-01-01T00:00:00.000000+00:00", "nick": "raid2",
            "user": {"id": user.to_string(), "username": "bob", "discriminator": "0", "avatar": null},
        }))
        .unwrap();
    assert!(
        !crate::joingate::on_member_update(&t.app, &update)
            .await
            .unwrap(),
        "nothing was done, so auto-dehoist still runs"
    );
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM joingate_actions WHERE guild_id = $1 AND ok ORDER BY id",
    )
    .bind(gid.get() as i64)
    .fetch_all(&t.app.pool)
    .await
    .unwrap();
    assert_eq!(
        rows,
        ["Test mode: would be banned", "Test mode: would be kicked"]
    );
    assert_eq!(t.calls("POST /channels/88/messages"), 2);
    assert_eq!(t.calls("Ban the member"), 1);
    assert_eq!(t.calls("Kick the member"), 1);
    assert_eq!(t.banned(0, user), None);
    for call in ["DELETE", "PATCH", "PUT", "/users/@me/channels"] {
        assert_eq!(t.calls(call), 0, "{call}");
    }
    assert_eq!(
        t.count("SELECT count(*) FROM cases WHERE guild_id = $1")
            .await,
        0
    );
    let flags = brim_core::giveaways::flags(&t.app.pool, gid.get() as i64, user as i64, None)
        .await
        .unwrap();
    assert_eq!(flags, (false, false, false), "a test row flags nobody");
    t.cleanup().await;
}

/// A rename that the username filter punishes during a Discord outage is tried again by a job.
#[tokio::test]
async fn a_bad_new_name_is_punished_again_after_an_outage() {
    let Some(t) = T::new(459).await else { return };
    let gid = t.g(0);
    let user = t.base + 5;
    let gate = json!({"enabled": true, "username_post_join": true, "username_terms": ["raid"],
        "username_filter": {"enabled": true, "action": "Kick"}});
    t.server_config(0, t.owner(), json!({"joingate": gate}))
        .await;
    let update: twilight_model::gateway::payload::incoming::MemberUpdate =
        serde_json::from_value(json!({
            "guild_id": gid.to_string(), "roles": [], "pending": false, "deaf": false, "mute": false,
            "joined_at": "2026-01-01T00:00:00.000000+00:00", "nick": "raid2",
            "user": {"id": user.to_string(), "username": "bob", "discriminator": "0", "avatar": null},
        }))
        .unwrap();
    let kick = format!("DELETE /guilds/{gid}/members/{user}");
    t.set(|m| m.fail_at = Some(kick));
    assert!(crate::joingate::on_member_update(&t.app, &update)
        .await
        .unwrap());
    assert_eq!(t.take("raid_punish").await.len(), 1);
    t.cleanup().await;
}

/// No DM tells of a kick, ban or timeout of a member above Brim's role: Discord refuses it. A warn
/// needs no rank, so its DM goes.
#[tokio::test]
async fn a_bad_name_above_brims_role_gets_no_punishment_dm() {
    for (n, action) in [(629, "Ban"), (762, "Timeout"), (763, "Warn")] {
        let Some(t) = T::new(n).await else { return };
        above_and_below(&t, action).await;
        t.cleanup().await;
    }
}

async fn above_and_below(t: &T, action: &str) {
    let gid = t.g(0);
    let (user, below) = (t.base + 5, t.base + 6);
    let gate = json!({"enabled": true, "dm_punished": true, "username_post_join": true,
        "username_terms": ["raid"], "username_filter": {"enabled": true, "action": action}});
    t.server_config(0, t.owner(), json!({"joingate": gate}))
        .await;
    t.set(|m| {
        let mut live = crate::test_support::Live::new(gid.get(), t.owner(), 0);
        live.role(5, json!({"permissions": "8"})).role(6, json!({}));
        m.live.insert(gid.get(), live);
        m.members
            .insert((gid.get(), crate::test_support::ME), vec![5]);
        m.members.insert((gid.get(), user), vec![6]);
        m.members.insert((gid.get(), below), vec![]);
    });
    t.app.invalidate_guild(gid);
    for (who, roles) in [(user, json!(["6"])), (below, json!([]))] {
        let update: twilight_model::gateway::payload::incoming::MemberUpdate =
            serde_json::from_value(json!({
                "guild_id": gid.to_string(), "roles": roles, "pending": false, "deaf": false,
                "mute": false, "joined_at": "2026-01-01T00:00:00.000000+00:00", "nick": "raid2",
                "user": {"id": who.to_string(), "username": "bob", "discriminator": "0",
                    "avatar": null},
            }))
            .unwrap();
        crate::joingate::on_member_update(&t.app, &update)
            .await
            .unwrap();
        let told = t.calls("Automod action");
        let want = match action {
            "Warn" if who == user => 1,
            "Warn" => 2,
            _ => usize::from(who == below),
        };
        assert_eq!(told, want, "{action} {who}");
    }
}

/// A renamed member that test mode only logged still gets the join check Brim missed while offline.
#[tokio::test]
async fn a_name_logged_in_test_mode_is_no_handled_join() {
    let Some(t) = T::new(453).await else { return };
    let gid = t.g(0);
    let user = t.base + 5;
    let gate = json!({"enabled": true, "no_avatar": {"enabled": true, "action": "Ban"}});
    t.server_config(0, t.owner(), json!({"joingate": gate}))
        .await;
    t.set(|m| {
        m.members.insert((gid.get(), user), vec![]);
    });
    sqlx::query(
        "INSERT INTO joingate_actions (guild_id, user_id, action, reason, ok)
         VALUES ($1, $2, 'Test mode: Kick', 'username filter', true)",
    )
    .bind(gid.get() as i64)
    .bind(user as i64)
    .execute(&t.app.pool)
    .await
    .unwrap();
    // The mock's members joined on 2020-01-01.
    let job = jobs::Job {
        id: 0,
        guild_id: gid.get() as i64,
        kind: "missed_joins".into(),
        payload: json!({"since": 1_577_836_700, "until": 1_577_836_900}),
        attempts: 1,
    };
    Box::pin(crate::joingate::missed_joins(&t.app, gid, &job))
        .await
        .unwrap();
    assert_eq!(t.calls(&format!("PUT /guilds/{gid}/bans/{user}")), 1);
    t.cleanup().await;
}

/// A new session with Discord: the joins since the last sign of the old one are looked at, once.
#[tokio::test]
async fn a_new_session_looks_at_the_joins_of_the_gap() {
    let Some(t) = T::new(937).await else { return };
    let since = crate::app::now_secs() - 300;
    let queued = || async {
        let now = crate::app::now_secs();
        crate::joingate::queue_missed_joins(&t.app, t.g(0), Some(1), now).await;
        t.take("missed_joins").await
    };
    // The first GuildCreate of the process.
    queued().await;
    assert!(queued().await.is_empty(), "a server that was unavailable");
    crate::gap::note_joins(t.g(0), since);
    let jobs = queued().await;
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].1["since"], since);
    assert!(queued().await.is_empty());
    t.cleanup().await;
}

/// A join of a gap is judged by a join lock that was on when it happened: by one that is older, or
/// one that belongs to a raid that had begun. Not by a later one.
#[tokio::test]
async fn a_later_join_lock_does_not_judge_an_earlier_join() {
    let Some(t) = T::new(276).await else { return };
    let now = crate::app::now_secs();
    t.server_config(0, t.owner(), json!({})).await;
    let g = t.g(0).get();
    let lock = Snapshot {
        kind: Some(LockKind::Join(brim_automod::lockdown::JoinLock::Ban)),
        join_lock: true,
        ..Default::default()
    };
    store::save_lock(&t.app.pool, g, &lock).await.unwrap();
    store::lock_done(&t.app.pool, g, &lock).await.unwrap();
    sqlx::query("UPDATE lock_snapshots SET created_at = to_timestamp($2) WHERE guild_id = $1")
        .bind(g as i64)
        .bind((now - 100) as f64)
        .execute(&t.app.pool)
        .await
        .unwrap();
    crate::lockdown::forget_locks(g);
    let run = |at: Vec<(u64, i64)>| {
        let t = &t;
        async move {
            t.set(|m| {
                for (u, at) in at {
                    m.members.insert((g, u), vec![]);
                    m.joined.insert((g, u), at);
                }
            });
            let job = jobs::Job {
                id: 0,
                guild_id: g as i64,
                kind: "missed_joins".into(),
                payload: json!({"since": now - 900, "until": now - 5}),
                attempts: 1,
            };
            Box::pin(crate::joingate::missed_joins(&t.app, t.g(0), &job))
                .await
                .unwrap();
        }
    };
    run(vec![(911, now - 300), (912, now - 50)]).await;
    assert_eq!(t.banned(0, 911), None, "they joined before the lock");
    assert!(t.banned(0, 912).is_some());
    // A raid that ended before the lock is not its raid; the one that it was taken in is.
    for (from, until, banned) in [(400, 200, false), (400, 90, true)] {
        let raid = brim_automod::join::RaidDetector::restored(
            (now - from) * 1000,
            (now - until) * 1000,
            "code".into(),
        );
        t.app.raids.lock().unwrap().insert(g, raid);
        run(vec![]).await;
        assert_eq!(t.banned(0, 911).is_some(), banned);
    }
    // Live joins as before.
    join(&t, 0, 913).await;
    assert!(t.banned(0, 913).is_some());
    t.exec("DELETE FROM lock_snapshots WHERE guild_id = $1")
        .await;
    crate::lockdown::forget_locks(g);
    t.cleanup().await;
}

/// Work that Brim gave up on leaves the Overview when staff did it: an unban in Discord, an unlock,
/// the end of panic mode. The rest stays.
#[tokio::test]
async fn work_that_staff_did_by_hand_leaves_the_overview() {
    let Some(t) = T::new(277).await else { return };
    let g = t.g(0);
    t.server_config(0, t.owner(), json!({})).await;
    t.exec("DELETE FROM jobs_given_up WHERE guild_id = $1")
        .await;
    let appeal: i64 = sqlx::query_scalar(
        "INSERT INTO appeals (guild_id, user_id, username, kind, answers) VALUES ($1, 921, 'x', 'ban', '[]') RETURNING id",
    )
    .bind(g.get() as i64)
    .fetch_one(&t.app.pool)
    .await
    .unwrap();
    let (one, other) = (LockKind::Channel(5), LockKind::Channel(6));
    let rows = [
        ("unban", json!({"user": 921, "verify_retry": true})),
        ("staff_lift", json!({"user": 921, "what": "unban", "by": 1})),
        ("raider_lift", json!({"user": 921})),
        ("appeal_accept", json!({"id": appeal, "by": 1})),
        // Another member, and another kind of work.
        ("unban", json!({"user": 922})),
        (
            "staff_lift",
            json!({"user": 921, "what": "unquarantine", "by": 1}),
        ),
        ("sticky_restore", json!({"user": 921})),
        ("unlock", json!({"lock": one})),
        ("lock", json!({"finish": one})),
        ("unlock", json!({"lock": other, "left": true})),
        ("unlock", json!({})),
        ("lock", json!({"kind": "server"})),
        ("panic_end", json!({"unlock": true})),
    ];
    for (kind, p) in &rows {
        brim_core::job_words::gave_up(&t.app.pool, g.get() as i64, kind, p, "x")
            .await
            .unwrap();
    }
    let left = || async {
        let left: Vec<(String, Value)> = sqlx::query_as(
            "SELECT kind, payload FROM jobs_given_up WHERE guild_id = $1 ORDER BY id",
        )
        .bind(g.get() as i64)
        .fetch_all(&t.app.pool)
        .await
        .unwrap();
        let at = |(k, p): &(String, Value)| rows.iter().position(|r| r.0 == k && r.1 == *p);
        left.iter().map(|r| at(r).unwrap()).collect::<Vec<_>>()
    };
    let unban = json!({"guild_id": g.to_string(),
        "user": {"id": "921", "username": "x", "discriminator": "0", "avatar": null}});
    let unban = twilight_gateway::Event::BanRemove(serde_json::from_value(unban).unwrap());
    crate::events::handle(t.app.clone(), unban, Default::default()).await;
    assert_eq!(left().await, [4, 5, 6, 7, 8, 9, 10, 11, 12]);
    for k in [&one, &other] {
        let snap = Snapshot {
            kind: Some(k.clone()),
            ..Default::default()
        };
        store::save_lock(&t.app.pool, g.get(), &snap).await.unwrap();
        store::lock_done(&t.app.pool, g.get(), &snap).await.unwrap();
    }
    crate::lockdown::forget_locks(g.get());
    crate::lockdown::unlock(&t.app, g, Some(&one))
        .await
        .unwrap();
    assert_eq!(left().await, [4, 5, 6, 9, 10, 11, 12], "one lock");
    crate::panic::end(&t.app, g, &json!({"unlock": false}))
        .await
        .unwrap();
    assert_eq!(left().await, [4, 5, 6, 9, 10, 11]);
    crate::lockdown::unlock(&t.app, g, None).await.unwrap();
    assert_eq!(left().await, [4, 5, 6, 11], "nothing is locked");
    // Also when staff opened it in Discord and Brim has nothing to lift.
    let p = json!({"unlock": true});
    for kind in ["unlock", "panic_end"] {
        brim_core::job_words::gave_up(&t.app.pool, g.get() as i64, kind, &p, "x")
            .await
            .unwrap();
    }
    crate::lockdown::unlock(&t.app, g, None).await.unwrap();
    assert_eq!(left().await, [4, 5, 6, 11]);
    for sql in [
        "DELETE FROM jobs_given_up WHERE guild_id = $1",
        "DELETE FROM appeals WHERE guild_id = $1",
        "DELETE FROM lock_snapshots WHERE guild_id = $1",
    ] {
        t.exec(sql).await;
    }
    t.cleanup().await;
}

/// Brim is added to a server: who joined before it is not judged, though Brim was offline then.
#[tokio::test]
async fn joins_from_before_brim_was_in_the_server_are_not_judged() {
    let Some(t) = T::new(273).await else { return };
    let now = crate::app::now_secs();
    let queued = |joined: i64, until: i64| {
        let t = &t;
        async move {
            crate::gap::note_joins(t.g(0), now - 300);
            crate::joingate::queue_missed_joins(&t.app, t.g(0), Some(joined), until).await;
            t.take("missed_joins").await
        }
    };
    assert!(queued(now, now).await.is_empty(), "just added");
    let jobs = queued(now - 60, now).await;
    assert_eq!(jobs[0].1["since"], now - 59);
    let jobs = queued(now - 9_000, now - 10).await;
    assert_eq!(jobs[0].1["since"], now - 300);
    assert_eq!(jobs[0].1["until"], now - 10, "the joins since come live");
    t.cleanup().await;
}

/// A raid and a gap know of each other: who joined in the gap of a raid that goes on is removed at
/// once, and a raid found in the gap goes on for the live joins.
#[tokio::test]
async fn a_raid_goes_on_over_a_gap() {
    let Some(t) = T::new(274).await else { return };
    let now = crate::app::now_secs();
    let run = |i: u64, at: Vec<(u64, i64)>| {
        let t = &t;
        async move {
            let g = t.g(i).get();
            t.set(|m| {
                for (u, at) in at {
                    m.members.insert((g, u), vec![]);
                    m.joined.insert((g, u), at);
                }
            });
            let job = jobs::Job {
                id: 0,
                guild_id: g as i64,
                kind: "missed_joins".into(),
                payload: json!({"since": now - 50, "until": now - 5}),
                attempts: 1,
            };
            Box::pin(crate::joingate::missed_joins(&t.app, t.g(i), &job))
                .await
                .unwrap();
        }
    };
    // The raid was on before the gap.
    t.server_config(0, t.owner(), raid_cfg()).await;
    let raid = brim_automod::join::RaidDetector::restored(
        (now - 55) * 1000,
        (now + 600) * 1000,
        "code".into(),
    );
    t.app.raids.lock().unwrap().insert(t.g(0).get(), raid);
    run(0, vec![(901, now - 20)]).await;
    assert!(t.banned(0, 901).is_some(), "a raider of the gap stays");
    let codes: Vec<String> = sqlx::query_scalar("SELECT code FROM raid_log WHERE guild_id = $1")
        .bind(t.g(0).get() as i64)
        .fetch_all(&t.app.pool)
        .await
        .unwrap();
    assert_eq!(codes, ["code"], "counted apart");
    // The raid began in the gap: the next live joiner is removed.
    t.server_config(1, t.owner(), raid_cfg()).await;
    run(1, vec![(902, now - 9), (903, now - 8), (904, now - 7)]).await;
    assert!([902, 903, 904].iter().all(|u| t.banned(1, *u).is_some()));
    assert!(t.app.raids.lock().unwrap()[&t.g(1).get()].active(now * 1000));
    join(&t, 1, 905).await;
    assert!(
        t.banned(1, 905).is_some(),
        "the live joins do not know the raid"
    );
    // Two in the gap and one after it, before the check of the gap ran.
    t.server_config(2, t.owner(), raid_cfg()).await;
    join(&t, 2, 906).await;
    assert_eq!(t.banned(2, 906), None);
    run(2, vec![(907, now - 9), (908, now - 8), (906, now)]).await;
    assert!([906, 907, 908].iter().all(|u| t.banned(2, *u).is_some()));
    assert_eq!(t.calls(&format!("PUT /guilds/{}/bans/906", t.g(2))), 1);
    assert!(t
        .app
        .missed_raids
        .lock()
        .unwrap()
        .get(&t.g(2).get())
        .is_none());
    t.exec("DELETE FROM raid_log WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// A raid's retry is not lost to a Join Gate retry that test mode drops.
#[tokio::test]
async fn a_raid_retry_replaces_a_join_gate_retry_in_test_mode() {
    let Some(t) = T::new(452).await else { return };
    let gate = json!({"enabled": true, "test_mode": true});
    t.server_config(0, t.owner(), json!({"joingate": gate}))
        .await;
    let user = t.base + 5;
    sqlx::query("INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at) VALUES ($1, 'raid_punish', $2, now() + interval '1 hour')")
        .bind(t.g(0).get() as i64)
        .bind(json!({"user": user, "action": "Ban", "why": "join gate"}))
        .execute(&t.app.pool)
        .await
        .unwrap();
    crate::joingate::queue_retry(
        &t.app,
        t.g(0),
        user,
        brim_automod::join::Action::Kick,
        "join raid",
    )
    .await;
    let left = t.take("raid_punish").await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].1["why"], "join raid");
    t.cleanup().await;
}

/// D60: a join raid does not punish an earlier flagged joiner who is staff now.
#[tokio::test]
async fn a_join_raid_skips_a_joiner_made_staff_since() {
    let Some(t) = T::new(77).await else { return };
    t.server_config(0, t.owner(), raid_cfg()).await;
    join(&t, 0, 751).await;
    join(&t, 0, 752).await;
    t.exec("INSERT INTO trusted_admins (guild_id, user_id) VALUES ($1, 751)")
        .await;
    join(&t, 0, 753).await;
    assert_eq!(t.banned(0, 751), None, "staff was banned");
    assert!(t.banned(0, 752).is_some() && t.banned(0, 753).is_some());
    t.cleanup().await;
}

/// 300 accounts join at once: they are banned in few calls, though only 16 joins of a server work at
/// the same time, and each has its own record.
#[test]
fn a_wave_of_joins_is_banned_together() {
    crate::scale_tests::rt().block_on(async {
    use twilight_model::guild::Permissions;
    let Some(t) = T::on_own_shard(29).await else {
        return;
    };
    t.server_config(0, t.owner(), raid_cfg()).await;
    let both = Permissions::BAN_MEMBERS | Permissions::MANAGE_GUILD;
    crate::live::seed(&t.app, t.g(0), both);
    t.set(|m| m.delay_ms = 100);
    let events = (2000..2300u64).map(|u| {
        let ev = json!({"op": 0, "s": 1, "t": "GUILD_MEMBER_ADD", "d": {
            "guild_id": t.g(0).to_string(), "roles": [], "deaf": false, "mute": false, "flags": 0,
            "joined_at": "2026-01-01T00:00:00.000000+00:00",
            "user": {"id": u.to_string(), "username": "raider", "discriminator": "0", "avatar": null},
        }});
        let ev = twilight_gateway::parse(ev.to_string(), twilight_gateway::EventTypeFlags::all());
        let ev = ev.unwrap().unwrap().into();
        tokio::spawn(crate::events::handle(t.app.clone(), ev, Default::default()))
    });
    for join in events.collect::<Vec<_>>() {
        join.await.unwrap();
    }
    let g = t.g(0);
    assert!((2000..2300).all(|u| t.banned(0, u).is_some()));
    let together = t.calls(&format!("POST /guilds/{g}/bulk-ban"));
    let alone = t.calls(&format!("PUT /guilds/{g}/bans/"));
    eprintln!("300 joins: {together} calls for many, {alone} single bans");
    assert!(together >= 1 && together + alone < 60);
    let records = "SELECT count(DISTINCT user_id) FROM joingate_actions WHERE guild_id = $1 AND ok";
    assert_eq!(t.count(records).await, 300);
    t.cleanup().await;
    });
}

/// D64: a raid ban that fails with a 5xx is retried from a job; a refused one is not.
#[tokio::test]
async fn a_raid_ban_discord_did_not_answer_is_retried() {
    let Some(t) = T::new(78).await else { return };
    t.server_config(0, t.owner(), raid_cfg()).await;
    t.set(|m| m.fail_put_5xx = true);
    for u in [761, 762, 763] {
        join(&t, 0, u).await;
    }
    assert_eq!(t.banned(0, 761), None);
    let retries = pending(&t, 0, "raid_punish").await;
    assert_eq!(retries.len(), 3, "{retries:?}");
    t.set(|m| m.fail_put_5xx = false);
    for (payload, _) in retries {
        let job = jobs::Job {
            id: 0,
            guild_id: t.g(0).get() as i64,
            kind: "raid_punish".into(),
            payload,
            attempts: 0,
        };
        Box::pin(super::dispatch(&t.app, &job)).await.unwrap();
    }
    assert!([761, 762, 763].iter().all(|u| t.banned(0, *u).is_some()));
    // Refused (403): final, no retry.
    t.exec("DELETE FROM scheduled_jobs WHERE guild_id = $1")
        .await;
    t.set(|m| m.fail_put = true);
    for u in [764, 765, 766] {
        join(&t, 0, u).await;
    }
    assert!(pending(&t, 0, "raid_punish").await.is_empty());
    t.cleanup().await;
}

/// Audit 11-17: a join lock's ban that Discord did not answer is retried, not left undone.
#[tokio::test]
async fn a_join_lock_ban_discord_did_not_answer_is_retried() {
    let Some(t) = T::new(733).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    let join_lock = brim_automod::lockdown::JoinLock::Ban;
    let lock = Snapshot {
        kind: Some(LockKind::Join(join_lock)),
        join_lock: true,
        ..Default::default()
    };
    store::save_lock(&t.app.pool, t.g(0).get(), &lock)
        .await
        .unwrap();
    store::lock_done(&t.app.pool, t.g(0).get(), &lock)
        .await
        .unwrap();
    t.set(|m| m.fail_put_5xx = true);
    join(&t, 0, 7331).await;
    assert_eq!(t.banned(0, 7331), None);
    assert_eq!(pending(&t, 0, "raid_punish").await.len(), 1);
    t.exec("DELETE FROM lock_snapshots WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// Review of audit-o: a join lock ban Discord refuses does not skip the rest of the join, so the
/// Join Gate still removes the joiner.
#[tokio::test]
async fn a_refused_join_lock_ban_still_runs_the_join_gate() {
    let Some(t) = T::new(737).await else { return };
    let gate =
        json!({"joingate": {"enabled": true, "no_avatar": {"enabled": true, "action": "Kick"}}});
    t.server_config(0, t.owner(), gate).await;
    let lock = Snapshot {
        kind: Some(LockKind::Join(brim_automod::lockdown::JoinLock::Ban)),
        join_lock: true,
        ..Default::default()
    };
    store::save_lock(&t.app.pool, t.g(0).get(), &lock)
        .await
        .unwrap();
    store::lock_done(&t.app.pool, t.g(0).get(), &lock)
        .await
        .unwrap();
    t.set(|m| m.fail_put = true);
    join(&t, 0, 7371).await;
    assert_eq!(t.banned(0, 7371), None);
    let kick = format!("DELETE /guilds/{}/members/7371", t.g(0));
    assert_eq!(t.calls(&kick), 1, "the Join Gate kicked the joiner");
    t.exec("DELETE FROM lock_snapshots WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// Review of audit-o: one pending raid punishment retry per member, with the harshest action.
#[tokio::test]
async fn raid_punishment_retries_keep_one_job_with_the_harshest_action() {
    let Some(t) = T::new(738).await else { return };
    use brim_automod::join::Action;
    for action in [Action::Timeout(0), Action::Ban, Action::Kick] {
        crate::joingate::queue_retry(&t.app, t.g(0), 7381, action, "join raid").await;
    }
    crate::joingate::queue_retry(&t.app, t.g(0), 7382, Action::Kick, "join gate").await;
    let jobs = pending(&t, 0, "raid_punish").await;
    let actions: Vec<(&Value, &Value)> = jobs
        .iter()
        .map(|j| (&j.0["user"], &j.0["action"]))
        .collect();
    assert_eq!(
        actions,
        [
            (&json!(7381), &json!("Ban")),
            (&json!(7382), &json!("Kick"))
        ]
    );
    t.cleanup().await;
}

/// Audit 11-17: a Trusted Admin who rejoins during a join lock is left alone.
#[tokio::test]
async fn a_join_lock_skips_an_immune_joiner() {
    let Some(t) = T::new(736).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    let lock = Snapshot {
        kind: Some(LockKind::Join(brim_automod::lockdown::JoinLock::Ban)),
        join_lock: true,
        ..Default::default()
    };
    store::save_lock(&t.app.pool, t.g(0).get(), &lock)
        .await
        .unwrap();
    store::lock_done(&t.app.pool, t.g(0).get(), &lock)
        .await
        .unwrap();
    t.exec("INSERT INTO trusted_admins (guild_id, user_id) VALUES ($1, 7361)")
        .await;
    join(&t, 0, 7361).await;
    join(&t, 0, 7362).await;
    assert_eq!(t.banned(0, 7361), None, "the Trusted Admin was banned");
    assert!(t.banned(0, 7362).is_some(), "the lock bans everyone else");
    assert!(pending(&t, 0, "raid_punish").await.is_empty());
    t.exec("DELETE FROM lock_snapshots WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

fn raid_job(t: &T, payload: Value) -> jobs::Job {
    jobs::Job {
        id: 0,
        guild_id: t.g(0).get() as i64,
        kind: "raid_punish".into(),
        payload,
        attempts: 0,
    }
}

/// D64 review: a punishment that worked is not retried because its log failed.
#[tokio::test]
async fn a_failed_join_gate_log_does_not_retry_a_done_punishment() {
    let Some(t) = T::new(79).await else { return };
    let cfg = json!({"logging": {"fallback": "42"}});
    t.server_config(0, t.owner(), cfg).await;
    // Not a refusal: before the fix this failed `punish` and queued a second ban.
    t.set(|m| m.fail_message_5xx = true);
    let c = t.app.cfg(t.g(0).get()).await.unwrap();
    let ban = brim_automod::join::Action::Ban;
    let d = crate::joingate::Detail::default();
    crate::joingate::punish_or_retry(&t.app, &c, t.g(0), 790, ban, "join raid", d).await;
    assert!(t.banned(0, 790).is_some());
    assert!(pending(&t, 0, "raid_punish").await.is_empty());
    // The stats count the ban as a join raid ban, apart from other Join Gate bans.
    let n: i64 = sqlx::query_scalar(
        "SELECT coalesce(sum(n), 0)::bigint FROM stat_daily WHERE guild_id = $1 AND kind = 'ban' AND feature = 'join_raid'",
    )
    .bind(t.g(0).get() as i64)
    .fetch_one(&t.app.pool)
    .await
    .unwrap();
    assert_eq!(n, 1);
    t.cleanup().await;
}

/// D64 review: a retry leaves alone whoever was made staff or let back in since, and staff's
/// Allow (also every unban and ban appeal, through `raiders::allow`) drops a pending retry.
#[tokio::test]
async fn a_raid_retry_skips_staff_and_allowed_users() {
    let Some(t) = T::new(80).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    t.exec("INSERT INTO trusted_admins (guild_id, user_id) VALUES ($1, 801)")
        .await;
    // A TA counts only while in the server.
    t.set(|m| {
        m.members.insert((t.g(0).get(), 801), vec![]);
    });
    t.exec("INSERT INTO raider_allow (guild_id, user_id, by) VALUES ($1, 802, 1)")
        .await;
    for u in [801, 802, 803] {
        let job = raid_job(&t, json!({"user": u, "action": "Ban", "why": "join raid"}));
        super::dispatch(&t.app, &job).await.unwrap();
    }
    assert_eq!((t.banned(0, 801), t.banned(0, 802)), (None, None));
    assert!(t.banned(0, 803).is_some());
    let payload = json!({"user": 804, "action": "Ban", "why": "join raid"});
    enqueue(&t, 0, "raid_punish", payload, 30).await;
    let g = t.g(0).get() as i64;
    brim_core::raiders::allow(&t.app.pool, g, 804, 1)
        .await
        .unwrap();
    assert!(pending(&t, 0, "raid_punish").await.is_empty());
    t.cleanup().await;
}

/// D60b: when the staff lookup for an earlier flagged joiner fails, the raid retries later
/// instead of punishing now, and the retry checks immunity again. Review of audit-o: an earlier
/// joiner's level is read from the roles of their join, with no member fetch; only a member
/// updated since is fetched.
#[tokio::test]
async fn a_failed_staff_lookup_in_a_raid_retries_instead_of_punishing() {
    let Some(t) = T::new(170).await else { return };
    t.server_config(0, t.owner(), raid_cfg()).await;
    join(&t, 0, 401).await;
    join(&t, 0, 402).await;
    // 401 changed since its join (a member update); Discord fails every member lookup.
    t.app
        .raids
        .lock()
        .unwrap()
        .get_mut(&t.g(0).get())
        .unwrap()
        .changed(401);
    t.set(|m| m.fail_member = true);
    join(&t, 0, 403).await;
    assert_eq!(t.banned(0, 401), None, "unread: retried, not punished");
    assert!(t.banned(0, 402).is_some(), "read from its join");
    assert!(t.banned(0, 403).is_some(), "the joiner itself is punished");
    // D57: the join path itself never fetches invites; the tracker does that apart from it.
    assert_eq!(t.calls("/invites"), 0);
    let retries = pending(&t, 0, "raid_punish").await;
    assert_eq!(retries.len(), 1, "{retries:?}");
    // Made a Trusted Admin meanwhile: the retry spares them.
    t.exec("INSERT INTO trusted_admins (guild_id, user_id) VALUES ($1, 401)")
        .await;
    t.set(|m| m.fail_member = false);
    for (payload, _) in retries {
        super::dispatch(&t.app, &raid_job(&t, payload))
            .await
            .unwrap();
    }
    assert_eq!(t.banned(0, 401), None, "staff was banned");
    assert!(t.banned(0, 402).is_some());
    t.cleanup().await;
}

/// The Join Gate sends no DM for a kick or ban that Brim lacks the permission for.
#[tokio::test]
async fn the_join_gate_tells_no_punishment_it_cannot_do() {
    let Some(t) = T::new(759).await else { return };
    let cfg = json!({"joingate": {"enabled": true, "dm_punished": true,
        "no_avatar": {"enabled": true, "action": "Ban"}}});
    t.server_config(0, t.owner(), cfg).await;
    bot_on_top(&t, 0);
    {
        let mut all = t.app.guilds.lock().unwrap();
        let info = Arc::get_mut(all.get_mut(&t.g(0)).unwrap()).unwrap();
        info.bot_perms = 1 << 1;
    }
    join(&t, 0, 7591).await;
    assert_eq!(t.calls("Automod action: Ban"), 0);
    t.cleanup().await;
}

/// A punishment held back for an unread staff level sends its DM from the retry job, once, also
/// when that job is tried again.
#[tokio::test]
async fn a_held_back_punishment_is_told_once() {
    let Some(t) = T::new(758).await else { return };
    let mut cfg = raid_cfg();
    cfg["joingate"] = json!({"dm_punished": true});
    t.server_config(0, t.owner(), cfg).await;
    bot_on_top(&t, 0);
    join(&t, 0, 7581).await;
    join(&t, 0, 7582).await;
    t.app
        .raids
        .lock()
        .unwrap()
        .get_mut(&t.g(0).get())
        .unwrap()
        .changed(7581);
    t.set(|m| m.fail_member = true);
    join(&t, 0, 7583).await;
    assert_eq!(t.banned(0, 7581), None);
    let told = || t.calls("Automod action: Ban");
    assert_eq!(told(), 2, "the two punished at once");
    t.set(|m| (m.fail_member, m.fail_put_5xx) = (false, true));
    let job = || async {
        let rows = pending(&t, 0, "raid_punish").await;
        raid_job(&t, rows[0].0.clone())
    };
    assert!(super::dispatch(&t.app, &job().await).await.is_err());
    assert_eq!(told(), 3, "told before the first try");
    t.set(|m| m.fail_put_5xx = false);
    super::dispatch(&t.app, &job().await).await.unwrap();
    assert!(t.banned(0, 7581).is_some());
    assert_eq!(told(), 3, "not told again");
    t.exec("DELETE FROM scheduled_jobs WHERE guild_id = $1")
        .await;
    t.cleanup().await;
}

/// D60b and D12 in voice: a voice raid checks earlier flagged members for staff again by the same
/// rule as at their join (a permit by user id, no member read), and an account older than the Join
/// Gate's minimum age is only disconnected (owner decision Q7).
#[tokio::test]
async fn a_voice_raid_rechecks_earlier_members_for_staff() {
    let Some(t) = T::new(172).await else { return };
    let cfg = json!({"joinraid": {"voice": {
        "enabled": true, "count": 4, "span_ms": 60_000, "active_ms": 60_000, "action": "Ban"}}});
    t.server_config(0, t.owner(), cfg).await;
    // New accounts: an account older than the Join Gate's minimum age is only disconnected.
    let fresh = ((crate::app::now_secs() as u64 * 1000 - 1_420_070_400_000) << 22) + 1;
    let (n481, n482, n483) = (fresh + 481, fresh + 482, fresh + 483);
    let voice = |u: u64, member: bool| -> twilight_model::voice::VoiceState {
        let m = json!({"user": {"id": u.to_string(), "username": "v", "discriminator": "0", "avatar": null},
            "roles": [], "joined_at": "2026-01-01T00:00:00.000000+00:00", "deaf": false, "mute": false, "flags": 0});
        serde_json::from_value(json!({"guild_id": t.g(0).to_string(), "channel_id": "620",
            "user_id": u.to_string(), "session_id": "s", "deaf": false, "mute": false,
            "self_deaf": false, "self_mute": false, "self_stream": false, "self_video": false,
            "suppress": false, "request_to_speak_timestamp": null,
            "member": if member { m } else { Value::Null }}))
        .unwrap()
    };
    for u in [n481, n482, 484] {
        t.set(|m| {
            m.members.insert((t.g(0).get(), u), vec![]);
        });
        Box::pin(crate::voice_raid::on_voice(&t.app, &voice(u, false), None))
            .await
            .unwrap();
    }
    // The first is made staff; then Discord fails every member read, so neither can be checked now.
    sqlx::query("INSERT INTO trusted_admins (guild_id, user_id) VALUES ($1, $2)")
        .bind(t.g(0).get() as i64)
        .bind(n481 as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
    t.set(|m| m.fail_member = true);
    Box::pin(crate::voice_raid::on_voice(
        &t.app,
        &voice(n483, true),
        None,
    ))
    .await
    .unwrap();
    assert_eq!(t.banned(0, n481), None, "staff was banned");
    assert!(t.banned(0, n482).is_some(), "no member read is needed");
    assert!(t.banned(0, n483).is_some(), "the member who joined now");
    assert_eq!(
        t.banned(0, 484),
        None,
        "an old account is only disconnected"
    );
    let out = |u: u64| {
        t.calls(&format!(
            "PATCH /guilds/{}/members/{u} {{\"channel_id\":null}}",
            t.g(0)
        ))
    };
    assert_eq!((out(n481), out(n482), out(484)), (0, 1, 1));
    assert!(pending(&t, 0, "raid_punish").await.is_empty());
    t.cleanup().await;
}

/// R1: a raid that only kicks does not cancel a Join Gate ban of the same joiner.
#[tokio::test]
async fn a_raid_kick_does_not_cancel_a_join_gate_ban() {
    let Some(t) = T::new(183).await else { return };
    let mut cfg = raid_cfg();
    cfg["joinraid"]["action"] = json!("Kick");
    cfg["joingate"] = json!({"enabled": true, "no_avatar": {"enabled": true, "action": "Ban"}});
    t.server_config(0, t.owner(), cfg).await;
    for u in [831, 832, 833] {
        join(&t, 0, u).await;
    }
    assert!(t.banned(0, 833).is_some(), "the gate's ban still applies");
    t.cleanup().await;
}

/// D57 review: a raid kick or ban that failed leaves the joiner in, so they still get the
/// verification quarantine.
#[tokio::test]
async fn a_failed_raid_ban_still_quarantines_for_verification() {
    let Some(t) = T::new(184).await else { return };
    let mut cfg = raid_cfg();
    cfg["verification"] = json!({"enabled": true, "mode": "Web", "target": "Everyone",
        "on_fail": "Nothing", "roles": ["503"], "channel": "700", "quarantine_on_join": true});
    t.server_config(0, t.owner(), cfg).await;
    join(&t, 0, 841).await;
    join(&t, 0, 842).await;
    t.set(|m| m.fail_put = true);
    join(&t, 0, 843).await;
    assert_eq!(t.banned(0, 843), None);
    let kind = crate::antinuke::quarantine_kind(&t.app, t.g(0), Id::new(843))
        .await
        .unwrap();
    assert_eq!(
        kind,
        Some(true),
        "the joiner waits in verification's quarantine"
    );
    t.cleanup().await;
}

/// D56: a Raider List hit counts towards a Join Raid but is not punished a second time.
#[tokio::test]
async fn a_raider_list_hit_counts_in_a_raid_but_is_punished_once() {
    let Some(t) = T::new(171).await else { return };
    let mut cfg = raid_cfg();
    cfg["raider_list"] = json!({"enabled": true, "action": "kick"});
    t.server_config(0, t.owner(), cfg).await;
    let listed = t.base * 10 + 1;
    let add = "INSERT INTO raiders (user_id, status, category, reviewed_at, verified)
               VALUES ($1, 'confirmed', 'raid', now(), true)";
    sqlx::query(add)
        .bind(listed as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
    join(&t, 0, listed).await;
    join(&t, 0, 412).await;
    // The third join triggers only because the listed one counted.
    join(&t, 0, 413).await;
    assert!(t.banned(0, 412).is_some() && t.banned(0, 413).is_some());
    assert_eq!(
        t.banned(0, listed),
        None,
        "kicked by the list, not banned again"
    );
    assert_eq!(
        t.calls(&format!("DELETE /guilds/{}/members/{listed}", t.g(0))),
        1
    );
    sqlx::query("DELETE FROM raiders WHERE user_id = $1")
        .bind(listed as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
    t.cleanup().await;
}

/// D8 review: panic's end lifts only a lock its own lock call saved. A lock that failed before
/// saving (here: the bot's member cannot be read) is not panic's, so a later staff lock stays.
#[tokio::test]
async fn panic_owns_only_a_lock_it_saved() {
    let Some(t) = T::new(81).await else { return };
    let panic = json!({"lock_on_trigger": true, "duration_secs": 600});
    for i in [0, 1] {
        t.server_config(i, t.owner(), json!({ "panic": panic }))
            .await;
    }
    // Server 1 can be locked: the bot's own member is there.
    t.set(|m| {
        m.members
            .insert((t.g(1).get(), crate::test_support::ME), vec![]);
    });
    for i in [0, 1] {
        let cfg = t.app.cfg(t.g(i).get()).await.unwrap().panic.clone();
        crate::panic::start(&t.app, t.g(i), &cfg, None)
            .await
            .unwrap();
    }
    let locked = |p: Vec<(Value, i64)>| p[0].0["locked"].clone();
    assert_eq!(
        locked(pending(&t, 0, "panic_end").await),
        false,
        "a failed lock is not panic's"
    );
    assert!(crate::lockdown::active(&t.app, t.g(0))
        .await
        .unwrap()
        .is_empty());
    assert_eq!(locked(pending(&t, 1, "panic_end").await), true);
    assert_eq!(
        crate::lockdown::active(&t.app, t.g(1)).await.unwrap(),
        [LockKind::Role, LockKind::Server]
    );
    for i in [0, 1] {
        t.app.panic_runs.lock().unwrap().remove(&t.g(i).get());
    }
    t.exec("DELETE FROM lock_snapshots WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// Live 13-11: panic's role lock left @everyone writing. Panic now also takes a server lock from
/// the main roles, gives a whitelisted category back only what that lock took, and its end lifts
/// both. A server lock staff made first stays after panic.
#[tokio::test]
async fn panic_stops_writing_and_puts_it_back() {
    let Some(t) = T::new(82).await else { return };
    const SEND: u64 = 1 << 11;
    const VIEW: u64 = 1 << 10;
    const MENTION: u64 = 1 << 17;
    const CAT: u64 = 50;
    let everyone = VIEW | SEND | MENTION | (1 << 47);
    for i in [0, 1] {
        let g = t.g(i).get();
        let panic = json!({"lock_on_trigger": true, "duration_secs": 600, "unlock_when_ending": true,
                           "whitelisted_categories": [(CAT + i).to_string()]});
        t.server_config(i, t.owner(), json!({ "panic": panic }))
            .await;
        t.set(|m| {
            m.members.insert((g, crate::test_support::ME), vec![7 + i]);
            m.roles
                .insert(g, vec![(g, false, everyone, 0), (7 + i, false, 8, 5)]);
            // The category already denies @everyone reactions: the exemption must not open them.
            let deny = (1u64 << 6).to_string();
            m.overwrites.insert(
                CAT + i,
                vec![json!({"id": g.to_string(), "type": 0, "allow": "0", "deny": deny})],
            );
            m.channel_guild.insert(CAT + i, g);
        });
    }
    let perms = |i: u64| {
        let g = t.g(i).get();
        t.mock.lock().unwrap().roles[&g]
            .iter()
            .find(|r| r.0 == g)
            .unwrap()
            .2
    };
    // Server 1: staff locked the server before panic.
    crate::lockdown::lock(&t.app, t.g(1), LockKind::Server)
        .await
        .unwrap();
    assert_eq!(perms(1) & SEND, 0);
    for i in [0, 1] {
        let cfg = t.app.cfg(t.g(i).get()).await.unwrap().panic.clone();
        crate::panic::start(&t.app, t.g(i), &cfg, None)
            .await
            .unwrap();
    }
    assert_eq!(
        crate::lockdown::active(&t.app, t.g(0)).await.unwrap(),
        [LockKind::Role, LockKind::Server]
    );
    assert_eq!(
        perms(0) & (SEND | MENTION),
        0,
        "panic left @everyone writing"
    );
    assert_ne!(perms(0) & (1 << 47), 0, "unknown bits are kept");
    let end0 = pending(&t, 0, "panic_end").await[0].0.clone();
    assert_eq!(
        (end0["locked"].clone(), end0["locked_server"].clone()),
        (json!(true), json!(true))
    );
    let ex = end0["exempt"].as_array().unwrap();
    assert_eq!(ex.len(), 1, "{end0}");
    assert_eq!(ex[0]["role"], json!(t.g(0).get()));
    assert_eq!(
        (ex[0]["had"].clone(), ex[0]["deny"].clone()),
        (json!(true), json!(1u64 << 6))
    );
    let put = {
        let m = t.mock.lock().unwrap();
        m.log
            .iter()
            .filter(|l| {
                l.starts_with("PUT ") && l.contains(&format!("channels/{CAT}/permissions/"))
            })
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(put.len(), 1, "{put:?}");
    let body: Value = serde_json::from_str(put[0].splitn(3, ' ').nth(2).unwrap()).unwrap();
    let allow: u64 = body["allow"].as_str().unwrap().parse().unwrap();
    let deny: u64 = body["deny"].as_str().unwrap().parse().unwrap();
    assert_eq!(allow & SEND, SEND, "{body}");
    assert_eq!((allow & (1 << 6), deny), (0, 1 << 6), "{body}");
    assert_eq!(
        allow & MENTION,
        0,
        "the role lock's Mention @everyone came back: {body}"
    );
    // Server 1: the staff lock already took writing, so panic adds only the role lock and
    // the category, which the staff lock silenced too, is left as it is.
    assert_eq!(
        crate::lockdown::active(&t.app, t.g(1)).await.unwrap(),
        [LockKind::Server, LockKind::Role]
    );
    let end1 = pending(&t, 1, "panic_end").await[0].0.clone();
    assert_eq!(end1["locked_server"], json!(false));
    assert_eq!(end1["exempt"], json!([]));
    for i in [0, 1] {
        let p = pending(&t, i, "panic_end").await[0].0.clone();
        crate::panic::end(&t.app, t.g(i), &p).await.unwrap();
    }
    assert!(crate::lockdown::active(&t.app, t.g(0))
        .await
        .unwrap()
        .is_empty());
    assert_eq!(perms(0), everyone);
    assert_eq!(
        t.calls(&format!("channels/{CAT}/permissions/")),
        2,
        "the category overwrite is put back"
    );
    assert_eq!(
        crate::lockdown::active(&t.app, t.g(1)).await.unwrap(),
        [LockKind::Server],
        "panic's end lifted the staff lock"
    );
    assert_eq!(perms(1) & SEND, 0);
    t.exec("DELETE FROM lock_snapshots WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// Discord answers nothing while panic starts: its later lock leaves a whitelisted category open as
/// the start would have, and the end puts the category back.
#[tokio::test]
async fn a_late_panic_lock_leaves_its_categories_open() {
    let Some(t) = T::new(16).await else { return };
    const SEND: u64 = 1 << 11;
    const VIEW: u64 = 1 << 10;
    const CAT: u64 = 52;
    // Members do not see this one, and may not write in the next.
    const PRIVATE: u64 = 53;
    const READ_ONLY: u64 = 54;
    let (g, gid) = (t.g(0).get(), t.g(0));
    let panic = json!({"lock_on_trigger": true, "duration_secs": 600, "unlock_when_ending": true,
                       "whitelisted_categories": [CAT.to_string(), PRIVATE.to_string(), READ_ONLY.to_string()]});
    t.server_config(0, t.owner(), json!({ "panic": panic }))
        .await;
    t.set(|m| {
        for (c, deny) in [(PRIVATE, VIEW), (READ_ONLY, SEND)] {
            let ow =
                json!({"id": g.to_string(), "type": 0, "allow": "0", "deny": deny.to_string()});
            m.overwrites.insert(c, vec![ow]);
            m.channel_guild.insert(c, g);
        }
        m.members.insert((g, crate::test_support::ME), vec![7]);
        m.roles
            .insert(g, vec![(g, false, SEND | VIEW, 0), (7, false, 8, 5)]);
        m.channel_guild.insert(CAT, g);
        m.overwrites.insert(CAT, vec![]);
        m.fail_at = Some("GET /".into());
    });
    let cfg = t.app.cfg(g).await.unwrap().panic.clone();
    crate::panic::start(&t.app, gid, &cfg, None).await.unwrap();
    let end = async || pending(&t, 0, "panic_end").await[0].0.clone();
    assert_eq!(end().await["exempt"], json!([]));
    t.set(|m| {
        m.fail_at = None;
        m.log.clear();
    });
    crate::panic::lock_again(&t.app, gid).await.unwrap();
    let log = t.mock.lock().unwrap().log.clone();
    let at = |what: &str| log.iter().position(|l| l.starts_with(what));
    let open = at(&format!("PUT /channels/{CAT}/permissions/{g}")).expect("the category is closed");
    let locked = |l: &&String| l.starts_with(&format!("PATCH /guilds/{g}/roles/{g}"));
    let last = log.iter().rposition(|l| locked(&l)).expect("no lock");
    assert!(open < last, "{log:?}");
    let now = end().await;
    assert_eq!(now["locked_server"], true);
    assert_eq!(now["exempt"].as_array().unwrap().len(), 2, "{now}");
    let put = |c: u64| {
        let mut all = log.iter();
        all.find(|l| l.starts_with(&format!("PUT /channels/{c}/")))
    };
    assert!(
        put(READ_ONLY).is_none(),
        "members write where they could not"
    );
    let hidden = put(PRIVATE).unwrap().splitn(3, ' ').nth(2).unwrap();
    let hidden: Value = serde_json::from_str(hidden).unwrap();
    let bits = |k: &str| hidden[k].as_str().unwrap().parse::<u64>().unwrap();
    assert_eq!(bits("allow") & VIEW, 0, "{hidden}");
    assert_eq!(bits("deny"), VIEW, "{hidden}");
    crate::panic::end(&t.app, gid, &now).await.unwrap();
    assert_eq!(
        t.calls(&format!("DELETE /channels/{CAT}/permissions/{g}")),
        1
    );
    t.exec("DELETE FROM lock_snapshots WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// Discord does not answer about a whitelisted category while the lock works: the category opens as
/// soon as it answers, as the start would have opened it, also when Brim restarts in the start. Not
/// after staff unlocked or panic ended.
#[tokio::test]
async fn a_category_that_panic_could_not_open_opens_later() {
    let Some(t) = T::new(17).await else { return };
    const SEND: u64 = 1 << 11;
    const VIEW: u64 = 1 << 10;
    const CAT: u64 = 55;
    const OPEN: u64 = 56;
    let (g, gid) = (t.g(0).get(), t.g(0));
    let panic = json!({"lock_on_trigger": true, "duration_secs": 600, "unlock_when_ending": true,
                       "whitelisted_categories": [CAT.to_string(), OPEN.to_string()]});
    t.server_config(0, t.owner(), json!({ "panic": panic }))
        .await;
    t.set(|m| {
        m.members.insert((g, crate::test_support::ME), vec![7]);
        m.roles
            .insert(g, vec![(g, false, SEND | VIEW, 0), (7, false, 8, 5)]);
        for c in [CAT, OPEN] {
            m.channel_guild.insert(c, g);
            m.overwrites.insert(c, vec![]);
        }
    });
    let cfg = t.app.cfg(g).await.unwrap().panic.clone();
    let puts = |c: u64| t.calls(&format!("PUT /channels/{c}/permissions/{g}"));
    let jobs = async || pending(&t, 0, crate::panic::OPEN_JOB).await.len();
    let read = format!("GET /channels/{CAT}");
    let write = format!("PUT /channels/{CAT}/");
    for (fails, how) in [
        (&read, "opens"),
        (&write, "opens"),
        (&read, "unlock"),
        (&read, "end"),
        (&read, "restart"),
    ] {
        t.set(|m| {
            m.log.clear();
            m.fail_at = Some(fails.clone());
        });
        let opens = matches!(how, "opens" | "restart");
        let start = crate::panic::start(&t.app, gid, &cfg, None);
        if how == "restart" {
            t.set(|m| m.slow = vec![(format!("/channels/{CAT}"), 60_000)]);
            let cut = tokio::time::timeout(std::time::Duration::from_secs(1), start).await;
            assert!(cut.is_err());
            t.set(|m| m.slow.clear());
            crate::panic::resume(&t.app, gid).await.unwrap();
        } else {
            start.await.unwrap();
        }
        let end = async || pending(&t, 0, "panic_end").await[0].0.clone();
        assert_eq!(end().await["locked_server"], true, "{how}");
        assert_eq!(jobs().await, 1, "{fails}: nobody opens the category");
        crate::panic::open_again(&t.app, gid).await.unwrap_err();
        t.set(|m| {
            m.fail_at = None;
            m.log.clear();
        });
        match how {
            "unlock" => {
                let all = crate::lockdown::unlock_by_staff(&t.app, gid, None).await;
                all.unwrap();
            }
            "end" => crate::panic::end(&t.app, gid, &end().await).await.unwrap(),
            _ => {}
        }
        crate::panic::open_again(&t.app, gid).await.unwrap();
        crate::panic::open_again(&t.app, gid).await.unwrap();
        assert_eq!((puts(CAT), puts(OPEN)), (usize::from(opens), 0), "{how}");
        if opens {
            let now = end().await;
            let exempt = now["exempt"].as_array().unwrap();
            assert_eq!(exempt.len(), 2, "{now}");
            assert!(exempt.iter().all(|e| e["had"] == false), "{now}");
            crate::panic::end(&t.app, gid, &now).await.unwrap();
            assert!(t.calls(&format!("DELETE /channels/{CAT}/permissions/{g}")) > 0);
        }
        t.exec("DELETE FROM scheduled_jobs WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.exec("DELETE FROM lock_snapshots WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.app.panic_runs.lock().unwrap().remove(&g);
        t.set(|m| {
            m.roles
                .insert(g, vec![(g, false, SEND | VIEW, 0), (7, false, 8, 5)]);
            m.overwrites.insert(CAT, vec![]);
            m.overwrites.insert(OPEN, vec![]);
        });
    }
    t.cleanup().await;
}

/// A lock of the channels makes the quarantine channel read only for the quarantine role, which
/// the main roles' lock does not reach, and the unlock puts its overwrite back.
#[tokio::test]
async fn a_lock_makes_the_quarantine_channel_read_only() {
    let Some(t) = T::new(401).await else { return };
    const SEND: u64 = 1 << 11;
    const QROLE: u64 = 9;
    const QCHAN: u64 = 730;
    let (g, gid) = (t.g(0).get(), t.g(0));
    let an = json!({"quarantine_role": QROLE.to_string(), "quarantine_channel": QCHAN.to_string()});
    t.server_config(0, t.owner(), json!({ "antinuke": an }))
        .await;
    let (allow, deny) = brim_core::sections::QuarantineSpots {
        verification: None,
        open: Some(QCHAN),
    }
    .shape(QCHAN, false);
    t.set(|m| {
        m.members.insert((g, crate::test_support::ME), vec![7]);
        m.roles.insert(
            g,
            vec![(g, false, SEND | (1 << 10), 0), (QROLE, false, 0, 1), (7, false, 8, 5)],
        );
        m.overwrites.insert(
            QCHAN,
            vec![json!({"id": QROLE.to_string(), "type": 0, "allow": allow.to_string(), "deny": deny.to_string()})],
        );
        m.channel_guild.insert(QCHAN, g);
    });
    let puts = || {
        let m = t.mock.lock().unwrap();
        m.log
            .iter()
            .filter(|l| l.starts_with(&format!("PUT /channels/{QCHAN}/permissions/{QROLE} ")))
            .map(|l| serde_json::from_str::<Value>(l.splitn(3, ' ').nth(2).unwrap()).unwrap())
            .collect::<Vec<_>>()
    };
    let bits = |v: &Value, k: &str| v[k].as_str().unwrap().parse::<u64>().unwrap();
    crate::lockdown::lock(&t.app, gid, LockKind::Server)
        .await
        .unwrap();
    let locked = puts();
    assert_eq!(locked.len(), 1, "{locked:?}");
    assert_eq!(bits(&locked[0], "allow") & SEND, 0);
    assert_ne!(bits(&locked[0], "deny") & SEND, 0);
    crate::lockdown::unlock(&t.app, gid, Some(&LockKind::Server))
        .await
        .unwrap();
    let back = puts();
    assert_eq!(back.len(), 2, "{back:?}");
    assert_eq!(
        (bits(&back[1], "allow"), bits(&back[1], "deny")),
        (allow, deny)
    );
    t.cleanup().await;
}

/// Owner decision 13-11: a lock from before panic that is lifted during panic (its timer ran) is taken
/// again by panic, which then owns it; a role a restore made again under a lock is locked too;
/// an end that ran or is running while panic started is seen by the start.
#[tokio::test]
async fn panic_takes_back_what_an_older_lock_gave_up() {
    let Some(t) = T::new(83).await else { return };
    const SEND: u64 = 1 << 11;
    let (g, gid) = (t.g(0).get(), t.g(0));
    let panic = json!({"lock_on_trigger": true, "duration_secs": 600, "unlock_when_ending": true});
    t.server_config(0, t.owner(), json!({ "panic": panic }))
        .await;
    t.set(|m| {
        m.members.insert((g, crate::test_support::ME), vec![7]);
        m.roles
            .insert(g, vec![(g, false, SEND | (1 << 10), 0), (7, false, 8, 5)]);
    });
    let perms = |id: u64| {
        t.mock.lock().unwrap().roles[&g]
            .iter()
            .find(|r| r.0 == id)
            .unwrap()
            .2
    };
    crate::lockdown::lock(&t.app, gid, LockKind::Server)
        .await
        .unwrap();
    let cfg = t.app.cfg(g).await.unwrap().panic.clone();
    crate::panic::start(&t.app, gid, &cfg, None).await.unwrap();
    let flags = || async {
        let p = pending(&t, 0, "panic_end").await[0].0.clone();
        (p["locked"].clone(), p["locked_server"].clone())
    };
    assert_eq!(flags().await, (json!(true), json!(false)));
    assert_eq!(
        pending(&t, 0, "panic_end").await[0].0["waits_server"],
        json!(true)
    );
    // The staff lock's timer runs during panic.
    crate::lockdown::unlock(&t.app, gid, Some(&LockKind::Server))
        .await
        .unwrap();
    assert_eq!(perms(g) & SEND, 0, "everyone writes again during panic");
    assert_eq!(flags().await, (json!(true), json!(true)));
    // Staff lifting panic's own lock is not undone, also not by a later unlock of another part.
    crate::lockdown::unlock(&t.app, gid, Some(&LockKind::Server))
        .await
        .unwrap();
    assert_ne!(perms(g) & SEND, 0);
    assert_eq!(flags().await, (json!(true), json!(false)));
    crate::lockdown::unlock(&t.app, gid, Some(&LockKind::Role))
        .await
        .unwrap();
    assert_ne!(
        perms(g) & SEND,
        0,
        "an unlock of another part muted everyone again"
    );
    let p = pending(&t, 0, "panic_end").await[0].0.clone();
    assert_eq!(
        (p["waits_role"].clone(), p["waits_server"].clone()),
        (json!(false), json!(false))
    );
    // A restore made the locked role 7 again as 70, with the backup's Send.
    crate::lockdown::lock(&t.app, gid, LockKind::Server)
        .await
        .unwrap();
    t.set(|m| m.roles.get_mut(&g).unwrap().push((70, false, SEND, 1)));
    t.exec("UPDATE lock_snapshots SET snapshot = jsonb_set(snapshot, '{role_perms}', '[[7, 2048]]') WHERE guild_id = $1 AND kind = 'Some(Server)'").await;
    crate::lockdown::forget_locks(g);
    crate::lockdown::relink_roles(&t.app, gid, &[(7, 70)].into_iter().collect()).await;
    assert_eq!(
        perms(70) & SEND,
        0,
        "the recreated role writes during the lock"
    );
    crate::lockdown::unlock(&t.app, gid, Some(&LockKind::Server))
        .await
        .unwrap();
    assert_ne!(
        perms(70) & SEND,
        0,
        "the unlock gave the recreated role nothing back"
    );
    // Server 1: the staff lock ran out while panic was still starting (relock waited then).
    let (g1, gid1) = (t.g(1).get(), t.g(1));
    t.server_config(1, t.owner(), json!({ "panic": panic }))
        .await;
    t.set(|m| {
        m.members.insert((g1, crate::test_support::ME), vec![8]);
        m.roles
            .insert(g1, vec![(g1, false, SEND | (1 << 10), 0), (8, false, 8, 5)]);
    });
    crate::lockdown::lock(&t.app, gid1, LockKind::Server)
        .await
        .unwrap();
    crate::panic::start(&t.app, gid1, &cfg, None).await.unwrap();
    crate::lockdown::unlock_now(&t.app, gid1, Some(&LockKind::Server), None)
        .await
        .unwrap();
    crate::panic::catch_up_waits(&t.app, gid1).await.unwrap();
    let p1 = pending(&t, 1, "panic_end").await[0].0.clone();
    assert_eq!(
        (p1["locked_server"].clone(), p1["waits_server"].clone()),
        (json!(true), json!(false))
    );
    assert_eq!(
        crate::lockdown::active(&t.app, gid1).await.unwrap(),
        [LockKind::Role, LockKind::Server]
    );
    t.app.panic_runs.lock().unwrap().remove(&g1);
    // An end the scheduler took (or that ran) is no longer "later".
    assert!(crate::panic::ends_later(&t.app, gid).await);
    t.exec("UPDATE scheduled_jobs SET locked_until = now() + interval '1 minute' WHERE guild_id = $1 AND kind = 'panic_end'").await;
    assert!(!crate::panic::ends_later(&t.app, gid).await);
    t.exec("DELETE FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'panic_end'")
        .await;
    assert!(!crate::panic::ends_later(&t.app, gid).await);
    t.app.panic_runs.lock().unwrap().remove(&g);
    t.exec("DELETE FROM lock_snapshots WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// Live 11-13: a role lock and unlock keep permission bits twilight does not know (1<<48, Set
/// Voice Channel Status), on the role and on a channel overwrite.
#[tokio::test]
async fn a_lock_and_unlock_keep_unknown_permission_bits() {
    let Some(t) = T::new(86).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    let (g, gid) = (t.g(0).get(), t.g(0));
    let (voice_status, ban) = (1u64 << 48, 1u64 << 2);
    t.set(|m| {
        m.roles.insert(
            g,
            vec![(g, false, voice_status | ban, 0), (500, true, 8, 10)],
        );
        m.members.insert((g, crate::test_support::ME), vec![500]);
    });
    assert!(crate::lockdown::lock(&t.app, gid, LockKind::Role)
        .await
        .unwrap());
    let perms = |t: &T| t.mock.lock().unwrap().roles[&g][0].2;
    assert_eq!(
        perms(&t),
        voice_status,
        "locked: Ban Members goes, bit 48 stays"
    );
    crate::lockdown::unlock(&t.app, gid, Some(&LockKind::Role))
        .await
        .unwrap();
    assert_eq!(perms(&t), voice_status | ban);
    // Overwrites are read through the same twilight type.
    let o: twilight_model::channel::permission_overwrite::PermissionOverwrite =
        serde_json::from_value(
            json!({"id": "5", "type": 0, "allow": voice_status.to_string(), "deny": "0"}),
        )
        .unwrap();
    assert_eq!(o.allow.bits(), voice_status);
    t.exec("DELETE FROM lock_snapshots WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// Owner decision 11-17: a member removed for not verifying in time gets a "Timed out" DM first, with a
/// single-use invite back; the third time in a day is a 7-day ban, with a new invite when it ends.
#[tokio::test]
async fn a_verification_timeout_kicks_twice_then_bans_for_7_days() {
    let Some(t) = T::new(411).await else { return };
    t.server_config(
        0,
        t.owner(),
        json!({"verification": {"enabled": true, "mode": "Captcha",
        "target": "Everyone", "on_fail": "Kick", "roles": ["503"], "channel": "700"}}),
    )
    .await;
    let g = t.g(0).get();
    // The verification channel and role are this server's (both checked at use).
    t.set(|m| {
        m.channels.insert(g, json!([{"id": "700", "type": 0, "guild_id": g.to_string(), "name": "verify", "position": 0}]));
        m.text_channels.insert(700, (g, true));
        m.roles.insert(g, vec![(g, false, 66560, 0), (503, false, 0, 1), (520, true, 8, 10)]);
        m.members.insert((g, crate::test_support::ME), vec![520]);
    });
    t.app.invalidate_guild(t.g(0));
    // The Verify button is there.
    crate::verify::panel::ensure(&t.app, t.g(0)).await.unwrap();
    for round in 1..=3 {
        t.set(|m| {
            m.members.insert((g, 851), vec![]);
        });
        t.run_out(0, 851).await;
        assert_eq!(
            t.calls("POST /users/@me/channels"),
            round,
            "DM before each removal"
        );
        assert_eq!(
            t.calls("POST /channels/700/invites"),
            round.min(2),
            "no invite with the ban"
        );
    }
    assert_eq!(
        t.calls(&format!("DELETE /guilds/{g}/members/851")),
        2,
        "two kicks"
    );
    let stored = t
        .count("SELECT count(*) FROM verify_timeouts WHERE guild_id = $1 AND user_id = 851")
        .await;
    assert_eq!(stored, 3, "stored, so a restart keeps the count");
    assert_eq!(
        t.calls(&format!("PUT /guilds/{g}/bans/851")),
        1,
        "third time out bans"
    );
    let left = pending(&t, 0, "unban").await;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].0, json!({"user": 851, "verify_retry": true}));
    assert!(
        (7 * 86_400 - 60..=7 * 86_400).contains(&left[0].1),
        "unban in 7 days"
    );
    // The unban DMs a fresh invite.
    let job = jobs::Job {
        id: 0,
        guild_id: g as i64,
        kind: "unban".into(),
        payload: left[0].0.clone(),
        attempts: 0,
    };
    super::dispatch(&t.app, &job).await.unwrap();
    assert_eq!(t.calls(&format!("DELETE /guilds/{g}/bans/851")), 1);
    assert_eq!(t.calls("POST /channels/700/invites"), 3, "invite at unban");
    assert_eq!(t.calls("POST /users/@me/channels"), 4, "DM at unban");
    // A ban staff put on top (another reason) stays.
    t.ban(0, 853, "Spam");
    let job = jobs::Job {
        payload: json!({"user": 853, "verify_retry": true}),
        ..job
    };
    super::dispatch(&t.app, &job).await.unwrap();
    assert!(t.banned(0, 853).is_some(), "staff ban kept");
    assert_eq!(t.calls("POST /users/@me/channels"), 4, "no DM");
    t.cleanup().await;
}

/// A ban that fails leaves no unban job and does not count, so the retry bans once.
#[tokio::test]
async fn a_failed_verification_ban_is_not_counted_twice() {
    let Some(t) = T::new(412).await else { return };
    t.server_config(
        0,
        t.owner(),
        json!({"verification": {"enabled": true, "mode": "Captcha",
        "target": "Everyone", "on_fail": "Kick", "roles": ["503"], "channel": "700"}}),
    )
    .await;
    let g = t.g(0).get();
    t.set(|m| {
        m.roles.insert(
            g,
            vec![(g, false, 66560, 0), (503, false, 0, 1), (520, true, 8, 10)],
        );
        m.members.insert((g, crate::test_support::ME), vec![520]);
        m.text_channels.insert(700, (g, true));
    });
    t.app.invalidate_guild(t.g(0));
    // The Verify button is there.
    crate::verify::panel::ensure(&t.app, t.g(0)).await.unwrap();
    let run = || async {
        t.set(|m| {
            m.members.insert((g, 852), vec![]);
        });
        let job = t.limit_of(0, 852).await;
        crate::verify::deadline(&t.app, t.g(0), &job).await
    };
    run().await.unwrap();
    run().await.unwrap();
    // A deadline from an earlier join, after a quick rejoin, is no time out.
    t.set(|m| m.just_joined.push(852));
    let e = run().await.unwrap_err();
    assert!(e.is::<crate::channel_push::Held>(), "{e:?}");
    assert_eq!(
        t.calls(&format!("DELETE /guilds/{g}/members/852")),
        2,
        "no kick for the rejoin"
    );
    assert_eq!(
        t.calls(&format!("PUT /guilds/{g}/bans/852")),
        0,
        "no ban for the rejoin"
    );
    t.set(|m| m.just_joined.clear());
    t.set(|m| m.fail_put = true);
    assert!(
        run().await.is_err(),
        "the failed ban fails the job, so it is retried"
    );
    assert!(
        pending(&t, 0, "unban").await.is_empty(),
        "no unban job left behind"
    );
    t.set(|m| m.fail_put = false);
    run().await.unwrap();
    assert_eq!(
        t.calls(&format!("DELETE /guilds/{g}/members/852")),
        2,
        "the retry still bans"
    );
    assert_eq!(pending(&t, 0, "unban").await.len(), 1);
    t.cleanup().await;
}

/// The first time verification is on, members already there get the verified role (not bots,
/// not quarantined), once. Where it was on already, the sweep gives the rest the time limit.
#[tokio::test]
async fn verification_turned_on_lets_existing_members_in_once_then_sweeps() {
    let Some(t) = T::new(973).await else { return };
    let cfg = json!({"verification": {"enabled": true, "mode": "Captcha",
        "target": "Everyone", "on_fail": "Kick", "roles": ["503"], "channel": "700"}});
    t.server_config(0, t.owner(), cfg).await;
    let g = t.g(0).get();
    t.set(|m| {
        // The verification role is this server's (checked at use).
        m.roles.insert(
            g,
            vec![(g, false, 66560, 0), (503, false, 0, 1), (520, true, 8, 10)],
        );
        m.members.insert((g, crate::test_support::ME), vec![520]);
        m.members.insert((g, 851), vec![]);
        m.members.insert((g, 852), vec![503]);
        m.members.insert((g, 853), vec![]);
        m.members.insert((g, 854), vec![]);
        m.members.insert((g, 855), vec![]);
        m.bots.push(854);
    });
    t.app.invalidate_guild(t.g(0));
    // 855 holds a permit (staff): never swept.
    for sql in [
        "INSERT INTO permits (id, guild_id, name) VALUES ($1, $1, 'Mods')",
        "INSERT INTO permit_members (permit_id, guild_id, user_id) VALUES ($1, $1, 855)",
        "INSERT INTO permit_members_migrated (guild_id) VALUES ($1)",
    ] {
        sqlx::query(sql)
            .bind(g as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
    }
    sqlx::query("INSERT INTO quarantines (guild_id, user_id, saved_roles) VALUES ($1, 853, '{}')")
        .bind(g as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
    // The save queues one grant job; the job gives the roles.
    let grant = || async {
        let queued = t.take(crate::verify::GRANT).await;
        for _ in &queued {
            let job = jobs::Job {
                id: 0,
                guild_id: g as i64,
                kind: crate::verify::GRANT.into(),
                payload: json!({}),
                attempts: 0,
            };
            crate::verify::grant_all(&t.app, t.g(0), &job)
                .await
                .unwrap();
        }
        queued.len()
    };
    // Discord refuses the role: nobody counts as let in, and a new run waits an hour.
    t.set(|m| m.fail_role_add = true);
    crate::verify::on_saved(&t.app, t.g(0)).await.unwrap();
    assert_eq!(grant().await, 1);
    let state = || async {
        sqlx::query_scalar::<_, bool>("SELECT granted FROM verify_started WHERE guild_id = $1")
            .bind(g as i64)
            .fetch_one(&t.app.pool)
            .await
            .unwrap()
    };
    assert!(!state().await, "a refused grant counts as granted");
    let again = t.take(crate::verify::GRANT).await;
    assert!(again.len() == 1 && again[0].2 > 3500, "{again:?}");
    t.set(|m| m.fail_role_add = false);
    crate::verify::on_saved(&t.app, t.g(0)).await.unwrap();
    assert_eq!(grant().await, 1);
    assert!(state().await);
    let roles = |u: u64| t.mock.lock().unwrap().members[&(g, u)].clone();
    assert_eq!(roles(851), [503]);
    assert!(roles(853).is_empty(), "quarantined");
    assert!(roles(854).is_empty(), "a bot");
    // Once: a later save with the same roles queues nothing.
    t.set(|m| {
        m.members.insert((g, 851), vec![]);
        m.members.insert((g, 855), vec![]);
    });
    crate::verify::on_saved(&t.app, t.g(0)).await.unwrap();
    assert_eq!(grant().await, 0);
    assert!(roles(851).is_empty());
    // While a grant is still running, the sweep only looks again later.
    t.exec("UPDATE verify_started SET granted = false WHERE guild_id = $1")
        .await;
    crate::verify::sweep(&t.app, t.g(0), &crate::scheduler::Walk::whole())
        .await
        .unwrap();
    assert!(t.take("verify_deadline").await.is_empty());
    assert_eq!(t.take("verify_sweep").await.len(), 1);
    assert_eq!(
        t.take(crate::verify::GRANT).await.len(),
        1,
        "the grant is queued again"
    );
    t.exec("UPDATE verify_started SET granted = true WHERE guild_id = $1")
        .await;
    // Started already: the sweep gives 851 the time limit and a DM, once.
    crate::verify::sweep(&t.app, t.g(0), &crate::scheduler::Walk::whole())
        .await
        .unwrap();
    crate::verify::sweep(&t.app, t.g(0), &crate::scheduler::Walk::whole())
        .await
        .unwrap();
    let jobs = t.take("verify_deadline").await;
    let users: Vec<u64> = jobs
        .iter()
        .map(|(_, p, _)| p["user"].as_u64().unwrap())
        .collect();
    assert_eq!(users, [851]);
    t.exec("DELETE FROM verify_started WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.exec("DELETE FROM quarantines WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.exec("DELETE FROM permit_members WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.exec("DELETE FROM permits WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.exec("DELETE FROM permit_members_migrated WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// Proof links: a proof that cannot go onto the mod log is told to the moderator, never lost
/// silently, and the case keeps the link it got.
#[tokio::test]
async fn a_proof_that_cannot_be_kept_is_told() {
    let Some(t) = T::new(736).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    bot_on_top(&t, 0);
    let o = Id::new(t.owner());
    let ban = |i: u64, user: u64| {
        commands::apply_dm(
            &t.app,
            t.g(i),
            o,
            (o, &Level::Owner),
            ModKind::Ban,
            Id::new(user),
            Some("test"),
            None,
            0,
            crate::prefix::Flags::default(),
            Some("https://example.com/a.png"),
        )
    };
    let done = ban(0, 7361).await.unwrap();
    assert!(
        done.text.contains("No Mod logs channel is set"),
        "{}",
        done.text
    );
    // With a mod log, a file from outside Discord's hosts is not fetched.
    let ch = 7369;
    t.set(|m| {
        m.text_channels.insert(ch, (t.g(1).get(), false));
    });
    t.server_config(
        1,
        t.owner(),
        json!({"logging": {"routes": {"mod_command": ch.to_string()}}}),
    )
    .await;
    bot_on_top(&t, 1);
    let done = ban(1, 7362).await.unwrap();
    assert!(done.text.contains("could not be copied"), "{}", done.text);
    let kept: Vec<(String, String, bool)> = sqlx::query_as(
        "SELECT kind, body, verified FROM case_proofs WHERE guild_id = ANY($1) ORDER BY guild_id",
    )
    .bind([t.g(0).get() as i64, t.g(1).get() as i64])
    .fetch_all(&t.app.pool)
    .await
    .unwrap();
    let link = (
        "link".to_string(),
        "https://example.com/a.png".to_string(),
        false,
    );
    assert_eq!(kept, [link.clone(), link]);
    t.cleanup().await;
}

/// A punishment the bot makes by itself keeps the member's message as verified proof, and the
/// server's limit for those copies deletes them while proof from staff stays.
#[tokio::test]
async fn the_catch_channel_keeps_the_message_as_verified_proof() {
    let Some(t) = T::new(998).await else { return };
    use crate::proof::tests::proofs;
    use twilight_model::gateway::payload::incoming::MessageCreate;
    let gid = t.g(0);
    let cfg = json!({"catch": {"enabled": true, "channel": "7", "action": "Kick"},
                     "retention": {"proofs_days": 30}});
    t.server_config(0, t.owner(), cfg).await;
    let user = t.base + 5;
    t.set(|m| {
        m.members.insert((gid.get(), user), vec![]);
    });
    bot_on_top(&t, 0);
    let post = MessageCreate {
        channel_type: None,
        message: crate::automod::more_tests::msg(
            json!({"guild_id": gid.to_string(), "content": "free nitro",
            "author": {"id": user.to_string(), "username": "x", "discriminator": "0", "avatar": null}}),
        ),
    };
    assert!(crate::catch::on_message(&t.app, &post).await.unwrap());
    let me = t.app.me.get() as i64;
    assert_eq!(
        proofs(&t).await,
        [("text".into(), "free nitro".into(), true, me)]
    );
    let where_: (i64, i64) =
        sqlx::query_as("SELECT channel_id, message_id FROM case_proofs WHERE guild_id = $1")
            .bind(gid.get() as i64)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
    assert_eq!(where_, (7, 100));

    t.exec("INSERT INTO case_proofs (guild_id, case_no, kind, body, added_by, added_at)
            SELECT guild_id, case_no, 'text', 'from staff', 9, now() - interval '40 days' FROM cases WHERE guild_id = $1")
        .await;
    crate::retention::sweep(&t.app.pool, Some(gid.get() as i64))
        .await
        .unwrap();
    assert_eq!(proofs(&t).await.len(), 2, "a fresh copy stays");
    t.exec("UPDATE case_proofs SET added_at = now() - interval '40 days' WHERE guild_id = $1")
        .await;
    crate::retention::sweep(&t.app.pool, Some(gid.get() as i64))
        .await
        .unwrap();
    assert_eq!(
        proofs(&t).await,
        [("text".into(), "from staff".into(), false, 9)]
    );
    t.cleanup().await;
}

/// Q15 (security review): a job queued on the dashboard runs only while its asker still may.
#[tokio::test]
async fn queued_jobs_recheck_the_asker() {
    let Some(t) = T::new(60).await else { return };
    let g = t.g(0);
    t.server_config(0, t.owner(), json!({})).await;
    // 61 is an Extra Owner in the server; 62 was one but left.
    sqlx::query("INSERT INTO extra_owners (guild_id, user_id) VALUES ($1, 61), ($1, 62)")
        .bind(g.get() as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
    t.set(|m| {
        m.members.insert((g.get(), 61), vec![]);
    });
    let job = |kind: &str, payload: Value| jobs::Job {
        id: 0,
        guild_id: g.get() as i64,
        kind: kind.into(),
        payload,
        attempts: 0,
    };
    let refused = |j: jobs::Job| {
        let app = t.app.clone();
        async move { super::refused(&app, g, &j).await.unwrap() }
    };
    assert_eq!(
        refused(job("backup_load", json!({"id": 1, "by": 61}))).await,
        None
    );
    assert!(refused(job("backup_load", json!({"id": 1, "by": 62})))
        .await
        .is_some());
    assert!(
        refused(job("backup_load", json!({"id": 1})))
            .await
            .is_some(),
        "no asker"
    );
    assert!(refused(job("panic_start", json!({"by": 62})))
        .await
        .is_some());
    assert_eq!(
        refused(job("lock", json!({"kind": "sc", "by": 61}))).await,
        None
    );
    assert!(refused(job("lock", json!({"kind": "sc", "by": 62})))
        .await
        .is_some());
    // The backup of what a setup made runs whoever started the setup; a person's needs an owner.
    assert_eq!(
        refused(job("backup_create", json!({"setup": true}))).await,
        None
    );
    assert!(refused(job("backup_create", json!({"by": 62})))
        .await
        .is_some());
    // The bot's own lock timer names nobody and still runs.
    assert_eq!(
        refused(job("unlock", json!({"lock": LockKind::Role}))).await,
        None
    );
    assert!(refused(job("unlock", json!({"by": 62}))).await.is_some());
    assert!(
        refused(job("unlock", json!({}))).await.is_some(),
        "lift all names its asker"
    );
    // Other kinds are not checked.
    assert_eq!(refused(job("unban", json!({"user": 5}))).await, None);
    // Panic mode's timed end names nobody and runs; an early end runs only for TA and up.
    assert_eq!(
        refused(job("panic_end", json!({"unlock": false}))).await,
        None
    );
    assert_eq!(
        refused(job("panic_end", json!({"ended_by": "61"}))).await,
        None
    );
    // A refused early end puts the timed end back, without the asker.
    let ends = now_secs() + 3_000;
    let id = jobs::enqueue(
        &t.app.pool,
        g.get() as i64,
        "panic_end",
        json!({"unlock": false, "ended_by": "62", "ends_at": ends}),
        now_secs(),
    )
    .await
    .unwrap();
    let early = jobs::Job {
        id,
        ..job(
            "panic_end",
            json!({"unlock": false, "ended_by": "62", "ends_at": ends}),
        )
    };
    super::dispatch(&t.app, &early).await.unwrap();
    jobs::finish(&t.app.pool, id).await.unwrap();
    let back = pending(&t, 0, "panic_end").await;
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].0, json!({"unlock": false}));
    assert!((2_990..=3_000).contains(&back[0].1), "at the timed end");
    t.cleanup().await;
}

#[test]
fn dashboard_lock_bar() {
    let custom = |perms: &[&str]| Level::Custom {
        rank: 1,
        perms: perms.iter().map(|p| p.to_string()).collect(),
        whitelist: vec![],
        limits: Default::default(),
    };
    let all = [LockKind::Role];
    assert!(super::may_lock(
        &Level::TrustedAdmin,
        "lockdown",
        &all,
        true
    ));
    let roles = custom(&["dashboard_edit", "lock_staff_roles"]);
    assert!(super::may_lock(&roles, "lockdown", &all, false));
    // No Dashboard Edit, a panic mode lock of mod commands, or the kind's own permit perm missing.
    assert!(!super::may_lock(
        &custom(&["lock_staff_roles"]),
        "lockdown",
        &all,
        false
    ));
    assert!(!super::may_lock(&roles, "lockdown", &all, true));
    assert!(!super::may_lock(
        &custom(&["dashboard_edit", "lockdown", "lock_channels"]),
        "lock_updates",
        &[],
        false
    ));
    assert!(!super::may_lock(
        &custom(&["dashboard_edit", "lock_channels"]),
        "lockdown",
        &all,
        false
    ));
    assert!(!super::may_lock(&Level::None, "lockdown", &[], false));
}

/// The golden channel's default is a softban with 7 days of purge; a burst of messages makes one
/// case and one count; a pin notice is not writing; a slash command used there catches the
/// member who ran it, not the app that answered.
#[tokio::test]
async fn the_catch_channel_catches_once_skips_system_messages_and_sees_slash_commands() {
    let Some(t) = T::new(976).await else { return };
    use twilight_model::gateway::payload::incoming::MessageCreate;
    let gid = t.g(0);
    let cfg = json!({"catch": {"enabled": true, "channel": "7"}, "misc": {"ban_purge_days": 0}});
    t.server_config(0, t.owner(), cfg).await;
    let (spam, pinner, slash) = (t.base + 5, t.base + 6, t.base + 7);
    t.set(|m| {
        for u in [spam, pinner, slash] {
            m.members.insert((gid.get(), u), vec![]);
        }
    });
    bot_on_top(&t, 0);
    let post = |id: u64, extra: Value| {
        let mut v = json!({"guild_id": gid.to_string(), "id": id.to_string(), "content": "free nitro",
            "author": {"id": spam.to_string(), "username": "x", "discriminator": "0", "avatar": null}});
        for (k, x) in extra.as_object().unwrap() {
            v[k] = x.clone();
        }
        MessageCreate {
            channel_type: None,
            message: crate::automod::more_tests::msg(v),
        }
    };
    let cases = || async {
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM cases WHERE guild_id = $1")
            .bind(gid.get() as i64)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
        n
    };
    // A burst: both messages are handled, only the first punishes.
    assert!(crate::catch::on_message(&t.app, &post(100, json!({})))
        .await
        .unwrap());
    assert!(crate::catch::on_message(&t.app, &post(101, json!({})))
        .await
        .unwrap());
    assert_eq!(cases().await, 1);
    assert_eq!(
        t.calls("\"delete_message_seconds\":604800"),
        1,
        "softban purges 7 days"
    );
    let hits: (i64, String) =
        sqlx::query_as("SELECT count(*), max(action) FROM catch_hits WHERE guild_id = $1")
            .bind(gid.get() as i64)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
    assert_eq!(hits, (1, "softban".into()));
    // A pin notice (type 6) is a system message by the pinner.
    let pin = json!({"type": 6, "author": {"id": pinner.to_string(), "username": "p", "discriminator": "0", "avatar": null}});
    assert!(!crate::catch::on_message(&t.app, &post(102, pin))
        .await
        .unwrap());
    // Another app's answer to a slash command: the member who ran it is caught.
    let user = |u: u64| json!({"id": u.to_string(), "username": "s", "discriminator": "0", "avatar": null});
    let answer = json!({"type": 20, "author": {"id": "4242", "username": "app", "discriminator": "0", "avatar": null, "bot": true},
        "interaction_metadata": {"id": "9", "type": 2, "user": user(slash), "authorizing_integration_owners": {}}});
    assert!(crate::catch::on_message(&t.app, &post(103, answer))
        .await
        .unwrap());
    let who: Vec<i64> =
        sqlx::query_scalar("SELECT user_id FROM cases WHERE guild_id = $1 ORDER BY case_no")
            .bind(gid.get() as i64)
            .fetch_all(&t.app.pool)
            .await
            .unwrap();
    assert_eq!(who, [spam as i64, slash as i64]);
    // Two catches queue one notice job, a little later, so a raid is one edit.
    let jobs = t.take(crate::catch::NOTICE_JOB).await;
    assert_eq!(jobs.len(), 1);
    assert!((20..=30).contains(&jobs[0].2), "{}", jobs[0].2);
    t.exec("DELETE FROM catch_hits WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// A kick from the golden channel also deletes the member's recent messages in other channels
/// (the ones Auto Mod tracked), as a ban's purge would.
#[tokio::test]
async fn a_catch_channel_kick_deletes_the_spam_in_other_channels() {
    let Some(t) = T::new(977).await else { return };
    use twilight_model::gateway::payload::incoming::MessageCreate;
    let gid = t.g(0);
    let cfg = json!({"catch": {"enabled": true, "channel": "7", "action": "Kick"}});
    t.server_config(0, t.owner(), cfg).await;
    let spam = t.base + 5;
    t.set(|m| {
        m.members.insert((gid.get(), spam), vec![]);
    });
    bot_on_top(&t, 0);
    // A fresh id (now), so it is inside Discord's 14 days for deletes.
    let other = ((crate::app::now_secs() as u64 * 1000 - 1_420_070_400_000) << 22) + 1;
    t.app
        .heat
        .lock()
        .unwrap()
        .entry((gid.get(), spam))
        .or_default()
        .1
        .track(8, other);
    let post = MessageCreate {
        channel_type: None,
        message: crate::automod::more_tests::msg(json!({"guild_id": gid.to_string(),
            "author": {"id": spam.to_string(), "username": "x", "discriminator": "0", "avatar": null}})),
    };
    assert!(crate::catch::on_message(&t.app, &post).await.unwrap());
    assert_eq!(
        t.calls(&format!("/channels/8/messages/{other}")),
        1,
        "the spam elsewhere is deleted"
    );
    t.exec("DELETE FROM catch_hits WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// B4: a restart while panic started, after its end job was saved and before its locks: the next
/// start queues the resume, which takes the locks; a finished start queues nothing. B12: a job of
/// a kind this build does not know is kept for an hour, not deleted.
#[tokio::test]
async fn a_panic_start_cut_off_by_a_restart_is_finished() {
    let Some(t) = T::new(901).await else { return };
    const SEND: u64 = 1 << 11;
    let (g, gid) = (t.g(0).get(), t.g(0));
    let panic = json!({"lock_on_trigger": true, "duration_secs": 600, "unlock_when_ending": true});
    t.server_config(0, t.owner(), json!({ "panic": panic }))
        .await;
    t.set(|m| {
        m.members.insert((g, crate::test_support::ME), vec![7]);
        m.roles
            .insert(g, vec![(g, false, SEND | (1 << 10), 0), (7, false, 8, 5)]);
    });
    // As `start` leaves it when the bot stops right after the end job was saved.
    let cut = json!({"lock_mod_commands": false, "unlock": false, "exempt": [], "locked": false,
        "locked_server": false, "steps": 0, "done": false, "started_by": null});
    enqueue(&t, 0, "panic_end", cut, 600).await;
    crate::panic::restore(&t.app).await.unwrap();
    assert_eq!(pending(&t, 0, crate::panic::RESUME_JOB).await.len(), 1);
    assert!(t.app.panic_runs.lock().unwrap().contains_key(&g));
    crate::panic::resume(&t.app, gid).await.unwrap();
    let p = pending(&t, 0, "panic_end").await[0].0.clone();
    assert_eq!(
        (p["done"].clone(), p["locked"].clone(), p["unlock"].clone()),
        (json!(true), json!(true), json!(true))
    );
    let perms = t.mock.lock().unwrap().roles[&g]
        .iter()
        .find(|r| r.0 == g)
        .unwrap()
        .2;
    assert_eq!(perms & SEND, 0, "the resumed start locked the server");
    // A finished start: a second restart queues no resume.
    t.exec("DELETE FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'panic_resume'")
        .await;
    crate::panic::restore(&t.app).await.unwrap();
    assert!(pending(&t, 0, crate::panic::RESUME_JOB).await.is_empty());

    // B12: a kind of a newer build stays, an hour later.
    // The oldest of all: other tests' due jobs may fill the claim.
    enqueue(&t, 0, "kind_of_a_newer_brim", json!({}), -10_000_000).await;
    let job = jobs::claim_due_skipping(&t.app.pool, 50, jobs::Lane::Light, &[])
        .await
        .unwrap()
        .into_iter()
        .find(|j| j.kind == "kind_of_a_newer_brim")
        .unwrap();
    super::settle(&t.app, jobs::Lane::Light, job).await;
    let left: f64 = sqlx::query_scalar(
        "SELECT extract(epoch FROM locked_until - now())::float8 FROM scheduled_jobs
         WHERE guild_id = $1 AND kind = 'kind_of_a_newer_brim'",
    )
    .bind(g as i64)
    .fetch_one(&t.app.pool)
    .await
    .unwrap();
    assert!(left > 3000.0, "{left}");
    t.cleanup().await;
}

/// B6: two nukers caught before a restart and a third after it start panic mode.
#[tokio::test]
async fn the_panic_count_survives_a_restart() {
    let Some(t) = T::new(902).await else { return };
    let (g, gid) = (t.g(0).get(), t.g(0));
    let panic = json!({"executors": 3, "window_secs": 600, "duration_secs": 600});
    t.server_config(0, t.owner(), json!({ "panic": panic }))
        .await;
    for u in [11, 12] {
        crate::panic::note(&t.app, gid, Id::new(u), false)
            .await
            .unwrap();
    }
    // A restart: the count in memory is gone, the start reads it back.
    *t.app.panic.lock().unwrap() =
        brim_antinuke::PanicTracker::new(std::time::Duration::from_secs(600), 0);
    crate::antinuke::seed_windows(&t.app).await.unwrap();
    crate::panic::note(&t.app, gid, Id::new(13), false)
        .await
        .unwrap();
    assert!(t.app.panic_runs.lock().unwrap().contains_key(&g));
    let left: i64 = sqlx::query_scalar("SELECT count(*) FROM panic_hits WHERE guild_id = $1")
        .bind(g as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
    assert_eq!(left, 0, "the trip cleared the count");
    t.cleanup().await;
}

/// Every job that pages members or reactions runs on the heavy lane (P11): on the light lane it
/// held a server's lock, unlock and panic end for minutes. A new walk goes in this list. Each
/// `Walk::of` in the dispatch belongs to one of them.
#[test]
fn member_and_reaction_walks_run_on_the_heavy_lane() {
    let walks = [
        "verify_sweep",
        "staff_role_off",
        crate::exempt_roles::KIND,
        "raider_scan",
        "permit_sync",
        crate::reaction_roles::STRIP_JOB,
        crate::reaction_roles::CATCHUP_JOB,
        crate::joingate::MISSED_REJOINS,
        crate::verify::given::CATCH_UP,
        crate::antinuke::ENFORCE_SWEEP,
        crate::antinuke::ROLE_MOVE,
    ];
    for k in walks {
        assert_eq!(jobs::Lane::of(k), jobs::Lane::Heavy, "{k}");
    }
    let src = include_str!("scheduler.rs");
    let named = [
        "\"staff_role_off\"",
        "\"verify_sweep\"",
        "\"raider_scan\"",
        "STRIP_JOB",
        "ENFORCE_SWEEP",
        "ROLE_MOVE",
    ];
    for (at, _) in src.match_indices("Walk::of(job)") {
        let arm = src[..at].rsplit("=>").nth(1).unwrap_or_default();
        let key = arm.lines().last().unwrap_or_default();
        assert!(
            named.iter().any(|n| key.contains(n)),
            "a walk that is not in the list: {key}"
        );
    }
}

/// Golden channel hits older than 90 days move into the server's total: the caught count stays
/// the same and the hit rows get fewer.
#[test]
fn old_catch_hits_move_into_the_total() {
    crate::scale_tests::rt().block_on(async {
        let Some(t) = T::new(871).await else { return };
        let g = t.g(0).get() as i64;
        for q in [
            "INSERT INTO catch_hits (guild_id, action, at) SELECT $1, 'kick', now() - interval '100 days' FROM generate_series(1, 7)",
            "INSERT INTO catch_hits (guild_id, action) SELECT $1, 'kick' FROM generate_series(1, 3)",
        ] {
            sqlx::query(q).bind(g).execute(&t.app.pool).await.unwrap();
        }
        let shown = || async {
            sqlx::query_scalar::<_, i64>(
                "SELECT (SELECT count(*) FROM catch_hits WHERE guild_id = $1) + coalesce((SELECT n FROM catch_total WHERE guild_id = $1), 0)",
            )
            .bind(g)
            .fetch_one(&t.app.pool)
            .await
            .unwrap()
        };
        assert_eq!(shown().await, 10);
        crate::data_purge::prune_catch_hits(&t.app.pool).await.unwrap();
        assert_eq!(shown().await, 10);
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM catch_hits WHERE guild_id = $1")
            .bind(g)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
        assert_eq!(rows, 3);
        // A second run adds nothing.
        crate::data_purge::prune_catch_hits(&t.app.pool).await.unwrap();
        assert_eq!(shown().await, 10);
        sqlx::query("DELETE FROM catch_hits WHERE guild_id = $1").bind(g).execute(&t.app.pool).await.unwrap();
        sqlx::query("DELETE FROM catch_total WHERE guild_id = $1").bind(g).execute(&t.app.pool).await.unwrap();
        t.cleanup().await;
    });
}

/// The golden channel notice is edited in place to today's text with the caught count: an old
/// notice (title "Catch channel") included, and a second run changes nothing.
#[tokio::test]
async fn the_golden_channel_notice_is_edited_to_show_the_caught_count() {
    let Some(t) = T::new(5).await else { return };
    let gid = t.g(0);
    let cfg = json!({"catch": {"enabled": true, "channel": "7"}});
    t.server_config(0, t.owner(), cfg).await;
    sqlx::query(
        "INSERT INTO catch_hits (guild_id, action) SELECT $1, 'ban' FROM generate_series(1, 12)",
    )
    .bind(gid.get() as i64)
    .execute(&t.app.pool)
    .await
    .unwrap();
    t.set(|m| {
        m.text_channels.insert(7, (gid.get(), true));
        m.recent = vec![json!({"id": "55", "channel_id": "7", "author": {"id": "1", "username": "b", "discriminator": "0", "avatar": null},
            "content": "", "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null, "tts": false,
            "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [], "components": [],
            "pinned": true, "type": 0,
            "embeds": [{"type": "rich", "title": "Catch channel", "description": "old text"}]})];
    });
    crate::catch::post_notice(&t.app, gid).await.unwrap();
    assert_eq!(t.calls("PATCH /channels/7/messages/55"), 1);
    assert_eq!(t.calls("Caught: `12`"), 1);
    assert_eq!(t.calls("POST /channels/7/messages"), 0, "no second notice");
    t.exec("DELETE FROM catch_hits WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// A verification role Brim cannot give: staff read it once, no matter how often the grant looks
/// again, the other roles are given, and the missing one follows when Discord lets Brim give it.
#[tokio::test]
async fn a_verification_role_brim_cannot_give_is_said_once() {
    let Some(t) = T::new(918).await else { return };
    let g = t.g(0).get();
    let cfg = json!({"logging": {"fallback": "88"}, "verification": {"enabled": true,
        "mode": "Captcha", "target": "Everyone", "roles": ["503", "504"], "channel": "700"}});
    t.server_config(0, t.owner(), cfg).await;
    t.set(|m| {
        let roles = vec![
            (g, false, 0, 0),
            (503, false, 0, 1),
            (504, false, 0, 2),
            (520, true, 8, 10),
        ];
        m.roles.insert(g, roles);
        m.members.insert((g, crate::test_support::ME), vec![520]);
        m.members.insert((g, 851), vec![]);
        m.members.insert((g, 852), vec![]);
    });
    t.app.invalidate_guild(t.g(0));
    // The log channel is known to be private.
    t.app.log_public.lock().unwrap().insert(
        (t.g(0), twilight_model::id::Id::new(88)),
        (false, std::time::Instant::now()),
    );
    t.exec("DELETE FROM verify_started WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    let look = || async {
        let n = t.take(crate::verify::GRANT).await.len();
        let job = jobs::Job {
            id: 0,
            guild_id: g as i64,
            kind: crate::verify::GRANT.into(),
            payload: json!({}),
            attempts: 1,
        };
        crate::verify::grant_all(&t.app, t.g(0), &job)
            .await
            .unwrap();
        n
    };
    let said = || t.calls("POST /channels/88/messages");
    let roles = |u: u64| t.mock.lock().unwrap().members[&(g, u)].clone();
    t.set(|m| m.fail_role_add = true);
    crate::verify::on_saved(&t.app, t.g(0)).await.unwrap();
    assert_eq!(look().await, 1);
    // One call for each role: every other member would be refused too.
    assert_eq!(t.calls("PUT /guilds/"), 2);
    assert_eq!(said(), 1);
    assert_eq!(look().await, 1, "it looks again");
    assert_eq!(said(), 1, "said twice");
    // Only one of the two roles stands above Brim's: the other one is given.
    t.set(|m| {
        m.fail_role_add = false;
        m.refuse_role = Some(504);
    });
    look().await;
    assert_eq!((roles(851), roles(852)), (vec![503], vec![503]));
    assert_eq!(said(), 2, "another reason is told");
    t.set(|m| m.refuse_role = None);
    look().await;
    assert_eq!((roles(851), roles(852)), (vec![503, 504], vec![503, 504]));
    assert_eq!(said(), 2);
    assert_eq!(t.take(crate::verify::GRANT).await.len(), 0, "done");
    t.exec("DELETE FROM verify_started WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
}

/// How far the grant is, as the setup reads it before it hides a channel: the pass is done when
/// everyone was looked at, though one member left meanwhile and Discord refuses another one, and a
/// role Brim may not give is named and not counted as given.
#[tokio::test]
async fn the_grant_tells_how_far_it_is() {
    use brim_core::verify_pass::{ask, read, State};
    let Some(t) = T::new(919).await else { return };
    let g = t.g(0).get();
    let gi = g as i64;
    let cfg = |roles: serde_json::Value| {
        json!({"verification": {"enabled": true, "mode": "Captcha", "target": "Everyone",
            "roles": roles, "channel": "700"}})
    };
    t.server_config(0, t.owner(), cfg(json!(["503", "504"])))
        .await;
    let ranks = |second: i64| {
        vec![
            (g, false, 0, 0),
            (503, false, 0, 1),
            (504, false, 0, second),
            (520, true, 8, 10),
        ]
    };
    t.set(|m| {
        m.roles.insert(g, ranks(2));
        m.sizes.insert(g, 4);
        m.members.insert((g, crate::test_support::ME), vec![520]);
        for u in [851, 852, 853] {
            m.members.insert((g, u), vec![]);
        }
        m.refuse_member = Some(852);
    });
    t.app.invalidate_guild(t.g(0));
    t.exec("DELETE FROM verify_started WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    let pool = &t.app.pool;
    let now = crate::app::now_secs() - 1;
    let how = || async { read(pool, gi, &[503, 504], now).await.unwrap() };
    assert_eq!(how().await.state, State::Idle, "nobody asked");
    ask(pool, gi).await.unwrap();
    // The bot's own work after the save asks too: still one job, that is due now.
    crate::verify::on_saved(&t.app, t.g(0)).await.unwrap();
    assert_eq!(how().await.state, State::Going);
    let look = || async {
        let queued = t.take(crate::verify::GRANT).await;
        assert_eq!(queued.len(), 1);
        let job = jobs::Job {
            id: 0,
            guild_id: gi,
            kind: crate::verify::GRANT.into(),
            payload: json!({}),
            attempts: 1,
        };
        let grant = crate::verify::grant_all(&t.app, t.g(0), &job);
        grant.await.unwrap();
        queued[0].2
    };
    assert!(look().await <= 1, "it waits");
    let p = how().await;
    assert_eq!(p.state, State::Done, "one member holds the pass back");
    assert_eq!((p.done, p.total, p.missed), (4, 4, 1));
    let roles = |u: u64| t.mock.lock().unwrap().members[&(g, u)].clone();
    assert_eq!((roles(851), roles(853)), (vec![503, 504], vec![503, 504]));
    // The refused member gets another try in an hour, alone.
    t.set(|m| m.refuse_member = None);
    let again = t.take("verify_give").await;
    assert!(again.len() == 1 && again[0].2 > 3500, "{again:?}");
    crate::verify::give_one(&t.app, t.g(0), Id::new(852))
        .await
        .unwrap();
    assert_eq!(roles(852), [503, 504]);
    assert_eq!(t.take(crate::verify::GRANT).await.len(), 0);
    // A role above Brim's own is added: refused with its name, and never counted as given.
    t.set(|m| {
        m.roles.insert(g, ranks(20));
        for u in [851, 852, 853] {
            m.members.insert((g, u), vec![]);
        }
    });
    t.app.invalidate_guild(t.g(0));
    t.exec("DELETE FROM verify_started WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    ask(pool, gi).await.unwrap();
    look().await;
    let p = how().await;
    assert_eq!((p.given, roles(851)), (vec![503], vec![503]));
    assert!(
        matches!(&p.state, State::Refused(w) if w.contains("<@&504>")),
        "{:?}",
        p.state
    );
    // A refusal from before the ask is not its answer.
    let later = read(pool, gi, &[503, 504], now + 3600).await.unwrap();
    assert_eq!(later.state, State::Going);
    // Brim's role goes up: the next look gives the role, with no save.
    t.set(|m| {
        m.roles.insert(g, ranks(2));
    });
    t.app.invalidate_guild(t.g(0));
    look().await;
    assert_eq!(
        (how().await.state, roles(851)),
        (State::Done, vec![503, 504])
    );
    t.exec("DELETE FROM verify_started WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.cleanup().await;
}

/// A light job that Discord's limits hold back longer than a job may run is tried again and never
/// dropped for it, however often; other work of the server goes first. A job that fails is.
#[tokio::test]
async fn a_job_held_back_by_discord_is_not_given_up() {
    let Some(t) = T::new(914).await else { return };
    let g = t.g(0).get() as i64;
    let try_it = |n: i32, e: anyhow::Error| {
        let t = &t;
        async move {
            enqueue(t, 0, "ticket_rename", json!({}), -1).await;
            let id = sqlx::query_scalar(
                "UPDATE scheduled_jobs SET attempts = $2 WHERE guild_id = $1 RETURNING id",
            )
            .bind(g)
            .bind(n)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
            let job = jobs::Job {
                id,
                guild_id: g,
                kind: "ticket_rename".into(),
                payload: json!({}),
                attempts: n,
            };
            super::ended(&t.app, jobs::Lane::Light, job, Err(e)).await;
            let left: Vec<(i32, f64)> = sqlx::query_as(
                "SELECT attempts, extract(epoch FROM locked_until - now())::float8
                 FROM scheduled_jobs WHERE guild_id = $1",
            )
            .bind(g)
            .fetch_all(&t.app.pool)
            .await
            .unwrap();
            t.exec("DELETE FROM scheduled_jobs WHERE guild_id = $1")
                .await;
            left
        }
    };
    let last = jobs::MAX_ATTEMPTS;
    let held = try_it(last, super::Overran(15).into()).await;
    assert_eq!(held.len(), 1, "given up");
    assert_eq!(held[0].0, last - 1, "the wait counted as a try");
    assert!(held[0].1 > 200.0, "{held:?}");
    assert!(try_it(last, anyhow::anyhow!("no")).await.is_empty());
    t.exec("DELETE FROM jobs_given_up WHERE guild_id = $1")
        .await;
    t.cleanup().await;
}

/// Every job kind that Brim runs has everyday words for the post and the Overview: read from the
/// arms of the scheduler and the Raider List's own jobs, so a new kind cannot go without.
#[test]
fn every_job_kind_has_everyday_words() {
    use std::{fs, path::Path};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    fn all(dir: &Path, out: &mut Vec<(String, String)>) {
        for f in fs::read_dir(dir).unwrap().map(|f| f.unwrap().path()) {
            if f.is_dir() {
                all(&f, out);
            } else if f.extension().is_some_and(|e| e == "rs") {
                let name = f.with_extension("").to_string_lossy().replace('\\', "/");
                out.push((name, fs::read_to_string(&f).unwrap()));
            }
        }
    }
    let mut files = vec![];
    all(&root.join("bot/src"), &mut files);
    all(&root.join("core/src"), &mut files);
    // The text of `a::b::NAME`: from the file of its module, or of any constant it stands for.
    fn text(files: &[(String, String)], path: &str) -> String {
        let mut parts = path.split("::").collect::<Vec<_>>();
        let find = format!("const {}: &str = ", parts.pop().unwrap());
        let home = parts.pop().unwrap_or("scheduler");
        let krate = if path.starts_with("brim_core") {
            "/core/"
        } else {
            ""
        };
        let at = files.iter().filter(|(f, _)| {
            let f = f.trim_end_matches("/mod");
            f.contains(krate) && f.ends_with(&format!("/{home}"))
        });
        // Constants a module hands on from its own parts or from the core.
        let again = files.iter().filter(|(f, _)| {
            f.contains("/bot/src/antinuke/")
                || f.contains("/core/src/forms/")
                || f.ends_with("/core/src/push/run")
        });
        let value = at
            .chain(again)
            .find_map(|(_, s)| Some(s.split_once(&find)?.1.split_once(';')?.0))
            .unwrap_or_else(|| panic!("{path} not found"));
        match value.strip_prefix('"') {
            Some(v) => v.trim_end_matches('"').into(),
            None => text(files, value),
        }
    }
    let code = &files
        .iter()
        .find(|f| f.0.ends_with("bot/src/scheduler"))
        .unwrap()
        .1;
    let arms = code.split_once("async fn dispatch_a").unwrap().1;
    let arms = arms.split_once("const RECHECKED").unwrap().0;
    let mut kinds: Vec<String> = brim_core::jobs::HEAVY
        .iter()
        .chain(&brim_core::jobs::URGENT)
        .chain(&brim_core::jobs::PROTECT)
        .chain(&["raider_notify", "raider_autolist", crate::datareq::KIND])
        .map(|k| k.to_string())
        .collect();
    for line in arms.lines().map(str::trim) {
        let Some((arm, _)) = line.split_once(" =>") else {
            continue;
        };
        let arm = arm.split(" if ").next().unwrap();
        let arm = arm.trim_start_matches("k @ (").trim_end_matches(')');
        for one in arm.split(" | ") {
            if let Some(k) = one.strip_prefix('"') {
                kinds.push(k.trim_end_matches('"').into());
            } else if one
                .rsplit("::")
                .next()
                .unwrap()
                .chars()
                .all(|c| c.is_uppercase() || c == '_')
                && one.len() > 2
            {
                kinds.push(text(&files, one));
            }
        }
    }
    kinds.sort();
    kinds.dedup();
    assert!(kinds.len() > 85, "read only {}: {kinds:?}", kinds.len());
    let none: Vec<&String> = kinds
        .iter()
        .filter(|k| brim_core::job_words::name(k) == "some work")
        .collect();
    assert!(none.is_empty(), "no words for {none:?}");
    let old: Vec<&str> = brim_core::job_words::WORDS
        .iter()
        .map(|w| w.kind)
        .filter(|k| !kinds.iter().any(|x| x == k))
        .collect();
    assert!(old.is_empty(), "words for no job: {old:?}");
    for k in &kinds {
        let e = anyhow::anyhow!("job payload has no user");
        let post = super::give_up(k, &json!({"user": 6}), &e, 5).lines_text();
        for bad in ["see logs", "by hand", "job payload"] {
            assert!(!post.contains(bad), "{k}: {post}");
        }
        assert!(
            !k.contains('_') || !post.contains(k.as_str()),
            "{k}: {post}"
        );
        assert!(post.contains("an error inside Brim"), "{post}");
    }
}

/// A cause that only staff can end makes no new tries, and the same cause of work for the whole
/// server is one post until the work is done once. Protection still tries again.
#[tokio::test]
async fn a_cause_for_staff_is_told_once_and_not_tried_again() {
    let Some(t) = T::new(272).await else { return };
    let g = t.g(0).get() as i64;
    t.server_config(0, t.owner(), json!({"logging": {"fallback": "88"}}))
        .await;
    t.app
        .log_public
        .lock()
        .unwrap()
        .insert((t.g(0), Id::new(88)), (false, std::time::Instant::now()));
    t.exec("DELETE FROM jobs_given_up WHERE guild_id = $1")
        .await;
    t.set(|m| {
        m.fail_put = true;
        m.members.insert((g as u64, 861), vec![]);
    });
    let missing = || async {
        let ban = t.app.http.create_ban(t.g(0), Id::new(861)).await;
        anyhow::Error::from(ban.unwrap_err())
    };
    let end = |kind: &'static str, n: i32, payload: Value, r: anyhow::Result<()>| {
        let t = &t;
        async move {
            enqueue(t, 0, kind, payload.clone(), -1).await;
            let id = sqlx::query_scalar(
                "UPDATE scheduled_jobs SET attempts = $2 WHERE guild_id = $1 RETURNING id",
            )
            .bind(g)
            .bind(n)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
            let kind = kind.to_string();
            let job = jobs::Job {
                id,
                guild_id: g,
                kind,
                payload,
                attempts: n,
            };
            let lane = jobs::Lane::of(&job.kind);
            super::ended(&t.app, lane, job, r).await;
            let left = t
                .count("SELECT count(*) FROM scheduled_jobs WHERE guild_id = $1")
                .await;
            t.exec("DELETE FROM scheduled_jobs WHERE guild_id = $1")
                .await;
            left
        }
    };
    let said = || t.calls("POST /channels/88/messages");
    let kept = || t.count("SELECT count(*) FROM jobs_given_up WHERE guild_id = $1");
    assert!(crate::http_err::forbidden_any(&missing().await), "the mock");
    for _ in 0..3 {
        assert_eq!(
            end("permit_sync", 1, json!({}), Err(missing().await)).await,
            0
        );
    }
    assert_eq!((said(), kept().await), (1, 1));
    // Another cause is news.
    let last = jobs::MAX_ATTEMPTS;
    assert_eq!(
        end("permit_sync", 1, json!({}), Err(anyhow::anyhow!("no"))).await,
        1
    );
    end("permit_sync", last, json!({}), Err(anyhow::anyhow!("no"))).await;
    assert_eq!((said(), kept().await), (2, 2));
    // It works again: gone from the Overview, and the cause is news when it comes back.
    end("permit_sync", 1, json!({}), Ok(())).await;
    assert_eq!(kept().await, 0);
    end("permit_sync", 1, json!({}), Err(missing().await)).await;
    assert_eq!((said(), kept().await), (3, 1));
    // Two members are two pieces of work, and one that works says nothing of the other.
    for u in [861, 862] {
        end(
            "sticky_restore",
            1,
            json!({"user": u}),
            Err(missing().await),
        )
        .await;
    }
    end("sticky_restore", 1, json!({"user": 863}), Ok(())).await;
    assert_eq!((said(), kept().await), (5, 3));
    // The same member again is news, as staff may have done the first by hand, in the same row; done
    // at last, their row goes.
    let again = json!({"user": 862});
    end("sticky_restore", 1, again.clone(), Err(missing().await)).await;
    assert_eq!((said(), kept().await), (6, 3));
    end("sticky_restore", 1, again, Ok(())).await;
    assert_eq!((said(), kept().await), (6, 2));
    assert_eq!(end("unlock", 1, json!({}), Err(missing().await)).await, 1);
    // What puts something back waits for an outage to end, also at its last try. A refusal counts,
    // and a lock that nobody has begun is given up.
    let down = || Err(sqlx::Error::PoolTimedOut.into());
    let finish = json!({"finish": "Server"});
    for (kind, p) in [
        ("unlock", json!({})),
        ("panic_end", json!({})),
        ("unban", json!({"user": 861})),
        ("lock", finish),
    ] {
        assert_eq!(end(kind, last, p, down()).await, 1, "{kind}");
    }
    assert_eq!((said(), kept().await), (6, 2));
    end("lock", last, json!({"kind": "server"}), down()).await;
    end("unlock", last, json!({}), Err(missing().await)).await;
    assert_eq!((said(), kept().await), (8, 4));
    // The post did not go out: staff do not know it yet. The next one tells them, and then it is known.
    end("permit_sync", 1, json!({}), Ok(())).await;
    for (down, posts) in [(true, 9), (true, 10), (false, 11), (false, 11)] {
        t.set(|m| m.fail_message_5xx = down);
        end("permit_sync", 1, json!({}), Err(missing().await)).await;
        assert_eq!(said(), posts, "down: {down}");
    }
    t.exec("DELETE FROM jobs_given_up WHERE guild_id = $1")
        .await;
    t.cleanup().await;
}

/// A job that runs again after a lost answer sends the same message with the same nonce, so
/// Discord shows it once. Other work, and a command of staff, are messages of their own.
#[tokio::test]
async fn a_job_that_runs_again_does_not_post_twice() {
    let Some(t) = T::on_own_shard(31).await else {
        return;
    };
    let cfg = json!({"logging": {"routes": {"mod_command": "42"}}});
    t.server_config(0, t.owner(), cfg).await;
    t.app
        .log_public
        .lock()
        .unwrap()
        .insert((t.g(0), Id::new(42)), (false, std::time::Instant::now()));
    let nonces = || -> Vec<String> {
        let m = t.mock.lock().unwrap();
        let posts = m.log.iter().filter(|l| l.contains("/channels/42/messages"));
        posts
            .map(|l| {
                let after = l.split_once(r#""enforce_nonce":true,"nonce":""#);
                after.map_or(String::new(), |(_, n)| n.split('"').next().unwrap().into())
            })
            .collect()
    };
    for (id, down) in [(9_100_001, true), (9_100_001, false), (9_100_002, false)] {
        t.set(|m| m.fail_message_5xx = down);
        let job = jobs::Job {
            id,
            guild_id: t.g(0).get() as i64,
            kind: "old_cases_log".into(),
            payload: json!({"count": 3, "days": 30}),
            attempts: 0,
        };
        super::settle(&t.app, jobs::Lane::Light, job).await;
        // The next try writes a later time in the log.
        tokio::time::sleep(std::time::Duration::from_millis(1100)).await;
    }
    let n = nonces();
    assert_eq!(n.len(), 3);
    assert!(!n[0].is_empty());
    assert_eq!(n[0], n[1], "the same work");
    assert_ne!(n[1], n[2], "other work");
    let post = || t.app.http.create_message(Id::new(42)).content("hi");
    for _ in 0..2 {
        post().await.unwrap();
    }
    assert_eq!(nonces()[3..], ["", ""]);
    t.cleanup().await;
}

/// Discord gets the commands at the first start, and again only when they are not the same.
#[tokio::test]
async fn the_commands_are_sent_only_when_they_changed() {
    let Some(t) = T::in_own_database("commands").await else {
        return;
    };
    let sent = || t.calls("/commands [");
    crate::slash::register(&t.app).await.unwrap();
    crate::slash::register(&t.app).await.unwrap();
    assert_eq!(sent(), 1);
    t.exec("UPDATE bot_noted SET detail = 'older' WHERE what = 'commands' AND $1 = $1")
        .await;
    crate::slash::register(&t.app).await.unwrap();
    assert_eq!(sent(), 2);
    t.drop_database().await;
}

/// A load whose log post fails is done: only the post is tried again. A second load would undo what
/// staff changed after the first.
#[tokio::test]
async fn a_failed_log_does_not_load_a_backup_again() {
    let Some(t) = T::new(899).await else { return };
    let g = t.g(0);
    let cfg = json!({"logging": {"fallback": "42"}, "backups": {"enabled": true}});
    t.server_config(0, t.owner(), cfg).await;
    t.app
        .log_public
        .lock()
        .unwrap()
        .insert((g, Id::new(42)), (false, std::time::Instant::now()));
    let guild = g.get() as i64;
    t.set(|m| {
        m.roles.insert(g.get(), vec![(g.get(), false, 0, 0)]);
        m.channels.insert(g.get(), json!([]));
        m.fail_message_5xx = true;
    });
    let code = crate::backup::save(&t.app, g, Some(t.owner()))
        .await
        .unwrap();
    let id: i64 = sqlx::query_scalar("SELECT id FROM backups WHERE guild_id = $1 AND code = $2")
        .bind(guild)
        .bind(&code)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
    let by = t.owner();
    let later = now_secs() + 86_400;
    let waiting = async || -> Vec<(String, Value)> {
        sqlx::query_as("SELECT kind, payload FROM scheduled_jobs WHERE guild_id = $1 AND kind IN ('backup_load', 'load_log')")
            .bind(guild)
            .fetch_all(&t.app.pool)
            .await
            .unwrap()
    };
    let run = async |id: i64, kind: &str, payload: Value| {
        let job = jobs::Job {
            id,
            guild_id: guild,
            kind: kind.into(),
            payload,
            attempts: 1,
        };
        super::settle(&t.app, jobs::Lane::of(kind), job).await;
    };
    for (load, title) in [
        (json!({"id": id, "by": by}), "Server: Backup loaded"),
        (
            json!({"layout": true, "by": by}),
            "Server: Layout not loaded",
        ),
    ] {
        t.set(|m| m.fail_message_5xx = true);
        let row = jobs::enqueue(&t.app.pool, guild, "backup_load", load.clone(), later)
            .await
            .unwrap();
        run(row, "backup_load", load).await;
        let left = waiting().await;
        assert_eq!(left.len(), 1, "{left:?}");
        assert_eq!(left[0].0, "load_log", "the load is not queued again");
        let log: i64 = sqlx::query_scalar(
            "SELECT id FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'load_log'",
        )
        .bind(guild)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        run(log, "load_log", left[0].1.clone()).await;
        assert_eq!(waiting().await.len(), 1, "the post is tried again");
        t.set(|m| m.fail_message_5xx = false);
        run(log, "load_log", left[0].1.clone()).await;
        assert_eq!(waiting().await.len(), 0);
        let log = t.mock.lock().unwrap().log.clone();
        assert!(log.iter().any(|l| l.contains(title)), "{title}: {log:?}");
    }
    t.cleanup().await;
}

/// The disconnects of a voice raid do not wait for its log post.
#[tokio::test]
async fn a_voice_raid_disconnects_before_its_log_is_posted() {
    let Some(t) = T::new(526).await else { return };
    let log = t.g(0).get() + 4;
    let cfg = json!({
        "joinraid": {"voice": {
            "enabled": true, "count": 2, "span_ms": 60_000, "active_ms": 60_000, "action": "Ban"}},
        "logging": {"routes": {"join_raid": log.to_string()}},
    });
    t.server_config(0, t.owner(), cfg).await;
    t.set(|m| {
        m.text_channels.insert(log, (t.g(0).get(), false));
        m.slow = vec![(format!("/channels/{log}/messages"), 30_000)];
        for u in [491, 492] {
            m.members.insert((t.g(0).get(), u), vec![]);
        }
    });
    let voice = |u: u64| -> twilight_model::voice::VoiceState {
        serde_json::from_value(json!({"guild_id": t.g(0).to_string(), "channel_id": "620",
            "user_id": u.to_string(), "session_id": "s", "deaf": false, "mute": false,
            "self_deaf": false, "self_mute": false, "self_stream": false, "self_video": false,
            "suppress": false, "request_to_speak_timestamp": null, "member": null}))
        .unwrap()
    };
    for u in [491, 492] {
        let join = async { Box::pin(crate::voice_raid::on_voice(&t.app, &voice(u), None)).await };
        tokio::time::timeout(std::time::Duration::from_secs(8), join)
            .await
            .expect("the join waited for the log post")
            .unwrap();
    }
    assert_eq!(
        t.calls(&format!(
            "PATCH /guilds/{}/members/491 {{\"channel_id\":null}}",
            t.g(0)
        )),
        1
    );
    t.cleanup().await;
}

/// A timeout appeal of a member who left is not accepted while the timeout may still be on.
#[tokio::test]
async fn a_timeout_appeal_of_a_member_who_left_waits_for_them() {
    let Some(t) = T::new(278).await else { return };
    let g = t.g(0);
    let gi = g.get() as i64;
    t.server_config(0, t.owner(), json!({})).await;
    for sql in [
        "DELETE FROM appeals WHERE guild_id = $1",
        "DELETE FROM cases WHERE guild_id = $1",
        "DELETE FROM action_log WHERE guild_id = $1",
        "DELETE FROM scheduled_jobs WHERE guild_id = $1",
    ] {
        t.exec(sql).await;
    }
    let appeal: i64 = sqlx::query_scalar(
        "INSERT INTO appeals (guild_id, user_id, username, kind, answers) VALUES ($1, 921, 'x', 'timeout', '[]') RETURNING id",
    )
    .bind(gi)
    .fetch_one(&t.app.pool)
    .await
    .unwrap();
    let job = json!({"id": appeal, "by": t.owner()});
    let status = || async {
        sqlx::query_scalar::<_, String>("SELECT status FROM appeals WHERE id = $1")
            .bind(appeal)
            .fetch_one(&t.app.pool)
            .await
            .unwrap()
    };
    crate::appeals::accept_job(&t.app, g, &job).await.unwrap();
    assert_eq!(status().await, "open");
    assert_eq!(
        t.count("SELECT count(*) FROM action_log WHERE guild_id = $1")
            .await,
        0
    );
    // No timeout lasts longer than this with no renewal.
    t.exec("UPDATE appeals SET created_at = now() - interval '29 days' WHERE guild_id = $1")
        .await;
    crate::appeals::accept_job(&t.app, g, &job).await.unwrap();
    assert_eq!(status().await, "accepted");
    t.cleanup().await;
}

/// A lock moved to a channel or role made again stays cut off while Discord does not take it.
#[tokio::test]
async fn a_moved_lock_that_discord_did_not_take_is_finished_later() {
    use crate::test_support::Live;
    let Some(t) = T::new(279).await else { return };
    let (gid, g) = (t.g(0), t.g(0).get());
    t.server_config(0, t.owner(), json!({})).await;
    t.exec("DELETE FROM lock_snapshots WHERE guild_id = $1")
        .await;
    t.exec("DELETE FROM scheduled_jobs WHERE guild_id = $1")
        .await;
    t.set(|m| {
        let mut l = Live::new(g, t.owner(), 0);
        l.role(70, json!({"permissions": "2048", "position": 1}));
        l.channel(50, json!({"name": "general"}));
        l.role(8, json!({"permissions": "8", "position": 5}));
        m.live.insert(g, l);
        // The role reads of a lock come from here.
        let roles = vec![(g, false, 0, 0), (70, false, 2048, 1), (8, false, 8, 5)];
        m.roles.insert(g, roles);
        m.members.insert((g, crate::test_support::ME), vec![8]);
    });
    let channel = Snapshot {
        kind: Some(LockKind::Channel(5)),
        channel_denies: vec![(5, g)],
        ..Default::default()
    };
    let server = Snapshot {
        kind: Some(LockKind::Server),
        role_perms: vec![(7, 2048)],
        masks: vec![(7, 2048)],
        ..Default::default()
    };
    for snap in [&channel, &server] {
        store::save_lock(&t.app.pool, g, snap).await.unwrap();
        store::lock_done(&t.app.pool, g, snap).await.unwrap();
    }
    crate::lockdown::forget_locks(g);
    t.set(|m| m.fail_writes = Some((0, 100, 500)));
    crate::lockdown::relink_roles(&t.app, gid, &[(7, 70)].into()).await;
    crate::lockdown::relink_channels(&t.app, gid, &[(5, 50)].into()).await;
    let cut = store::locking(&t.app.pool, g).await.unwrap();
    assert_eq!(cut.len(), 2, "{cut:?}");
    assert_eq!(pending(&t, 0, "lock").await.len(), 2);
    t.set(|m| m.fail_writes = None);
    crate::lockdown::finish(&t.app, gid).await.unwrap();
    assert!(store::locking(&t.app.pool, g).await.unwrap().is_empty());
    t.exec("DELETE FROM lock_snapshots WHERE guild_id = $1")
        .await;
    crate::lockdown::forget_locks(g);
    t.cleanup().await;
}

/// The Revert button on a `timeout` row ends the timeout, also one longer than Discord's 28 days,
/// and never one that was set since.
#[tokio::test]
async fn a_revert_ends_the_timeout_that_the_command_gave() {
    let Some(t) = T::new(49).await else { return };
    t.server_config(0, t.owner(), json!({})).await;
    let (gid, user) = (t.g(0), t.base + 5);
    let o = Id::new(t.owner());
    bot_on_top(&t, 0);
    t.set(|m| {
        m.members.insert((gid.get(), user), vec![]);
    });
    let timeout = async |secs: i64| {
        commands::apply_dm(
            &t.app,
            gid,
            o,
            (o, &Level::Owner),
            ModKind::Timeout,
            Id::new(user),
            None,
            Some(secs),
            0,
            crate::prefix::Flags::default(),
            None,
        )
        .await
        .unwrap();
        let raw: serde_json::Value = sqlx::query_scalar(
            "SELECT inverse FROM action_log WHERE guild_id = $1 ORDER BY id DESC LIMIT 1",
        )
        .bind(gid.get() as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        serde_json::from_value::<Inverse>(raw).unwrap()
    };
    let timed_out = || {
        let m = t.mock.lock().unwrap();
        m.timeouts.contains_key(&(gid.get(), user))
    };
    for secs in [3_600, 40 * 86_400] {
        let inverse = timeout(secs).await;
        assert!(timed_out());
        crate::antinuke::run_inverse(&t.app, gid, &inverse)
            .await
            .unwrap();
        assert!(!timed_out(), "{secs}");
        assert!(t.take("timeout_renew").await.is_empty(), "{secs}");
    }
    let old = timeout(3_600).await;
    timeout(7_200).await;
    crate::antinuke::run_inverse(&t.app, gid, &old)
        .await
        .unwrap();
    assert!(timed_out(), "a newer timeout stays");
    t.cleanup().await;
}

/// Every inverse a command or a job writes is one a revert can read.
#[test]
fn every_written_inverse_is_known() {
    fn walk(dir: &std::path::Path, out: &mut std::collections::BTreeSet<String>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                let src = std::fs::read_to_string(&p).unwrap();
                for part in src.split("\"op\"").skip(1) {
                    // Gateway payloads have a number here.
                    let Some(v) = part.trim_start_matches([':', ' ']).strip_prefix('"') else {
                        continue;
                    };
                    out.extend(v.split('"').next().map(String::from));
                }
            }
        }
    }
    let mut ops = Default::default();
    walk(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut ops,
    );
    assert!(ops.len() > 4, "{ops:?}");
    for op in ops {
        let read = serde_json::from_value::<Inverse>(json!({"op": op}));
        let err = read.err().map(|e| e.to_string()).unwrap_or_default();
        assert!(!err.contains("unknown variant"), "{op}: {err}");
    }
}

/// A warning edited to hold the count outside its text is still found and brought up to date: no
/// second one is posted.
#[tokio::test]
async fn an_edited_golden_warning_is_updated_not_posted_again() {
    let Some(t) = T::new(875).await else { return };
    let gid = t.g(0);
    let cfg = json!({"catch": {"enabled": true, "channel": "7"}});
    t.server_config(0, t.owner(), cfg).await;
    sqlx::query(
        "INSERT INTO catch_hits (guild_id, action) SELECT $1, 'ban' FROM generate_series(1, 12)",
    )
    .bind(gid.get() as i64)
    .execute(&t.app.pool)
    .await
    .unwrap();
    let edits = [
        // The count in the title.
        (
            json!({"embeds": [{"title": "Caught {caught}", "description": "Keep out"}]}),
            json!({"type": "rich", "title": "Caught 3", "description": "Keep out"}),
        ),
        // No title, the count in the footer.
        (
            json!({"embeds": [{"description": "Keep out", "footer": {"text": "{caught} caught"}}]}),
            json!({"type": "rich", "description": "Keep out", "footer": {"text": "3 caught"}}),
        ),
        // The count in a field.
        (
            json!({"embeds": [{"title": "Golden channel", "fields": [{"name": "Caught", "value": "{caught}"}]}]}),
            json!({"type": "rich", "title": "Golden channel", "fields": [{"name": "Caught", "value": "3"}]}),
        ),
    ];
    for (i, (saved, posted)) in edits.into_iter().enumerate() {
        sqlx::query("INSERT INTO bot_messages (guild_id, key, message, updated_by) VALUES ($1, 'reply.catch.warning', $2, 1) ON CONFLICT (guild_id, key) DO UPDATE SET message = excluded.message")
            .bind(gid.get() as i64)
            .bind(saved)
            .execute(&t.app.pool)
            .await
            .unwrap();
        t.set(|m| {
            m.text_channels.insert(7, (gid.get(), true));
            m.recent = vec![json!({"id": "55", "channel_id": "7", "author": {"id": "1", "username": "b", "discriminator": "0", "avatar": null},
                "content": "", "timestamp": "2026-01-01T00:00:00.000000+00:00", "edited_timestamp": null, "tts": false,
                "mention_everyone": false, "mentions": [], "mention_roles": [], "attachments": [], "components": [],
                "pinned": true, "type": 0, "embeds": [posted]})];
        });
        crate::catch::post_notice(&t.app, gid).await.unwrap();
        assert_eq!(t.calls("PATCH /channels/7/messages/55"), i + 1, "edit {i}");
        assert_eq!(t.calls("POST /channels/7/messages"), 0, "edit {i}");
    }
    t.exec("DELETE FROM catch_hits WHERE guild_id BETWEEN $1 AND $1 + 9")
        .await;
    t.exec("DELETE FROM bot_messages WHERE guild_id = $1").await;
    t.cleanup().await;
}
