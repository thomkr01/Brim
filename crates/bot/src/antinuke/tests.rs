use super::{
    breach,
    contain::{channel_grant, contain_bot, Applied, Contained},
    enforce::dangerous_below_bot,
    guards::{lock_target, Locked},
    hold::hold_exempt,
    inverse,
    permit_roles::{
        fight_count, fight_held, owner_dm_due, owner_only_roles, permit_roles_in,
        take_back_log_due, Fights, OwnerDms, TakeBacks, FIGHT_MAX, TAKE_BACK_LOG_EVERY,
    },
    quarantine::{held, record_quarantine, restore_row, role_list, row_flags, save_row, Kind},
    rank::{newly_above, seed_rank, ABOVE},
    replay_age,
    report::{
        cause, failed_list, nuke_dm, record_nuke, report_log, reported, reported_free, LIST_CAP,
        REPORTED,
    },
    revert::{claim_run, drop_webhooks_of, release, rerun, revert_actor, undone, RevertSummary},
    seed_windows, watched, HOUR,
};
use crate::app::{now_secs, App};
use anyhow::Result;
use brim_antinuke::{Action, Inverse, Verdict};
use brim_core::{permits, sections::BackupsCfg};
use serde_json::json;
use sqlx::types::chrono::DateTime;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use twilight_model::{
    guild::{audit_log::AuditLogEntry, Permissions},
    id::{marker::RoleMarker, Id},
};

#[test]
fn the_rank_baseline_comes_from_the_server_payload() {
    let gid = Id::new(9_123_101);
    let role = |id: u64, position: i64| -> twilight_model::guild::Role {
        serde_json::from_value(json!({"id": id.to_string(), "name": "r", "color": 0,
            "colors": {"primary_color": 0, "secondary_color": null, "tertiary_color": null},
            "hoist": false, "managed": false, "mentionable": false, "permissions": "0",
            "position": position, "flags": 0}))
        .unwrap()
    };
    let roles = [role(9_123_101, 0), role(2, 1), role(3, 2), role(4, 3)];
    seed_rank(gid, &roles, Some(&[Id::new(3)]));
    let above = ABOVE
        .lock()
        .unwrap()
        .get(&gid.get())
        .and_then(|e| e.0.clone());
    assert_eq!(above, Some(vec![4]));
}

#[test]
fn only_roles_new_above_brim_are_named() {
    assert!(
        newly_above(None, &[1, 2]).is_empty(),
        "no earlier count: no alert"
    );
    assert_eq!(newly_above(Some(&[1]), &[1, 2]), vec![2]);
    assert!(newly_above(Some(&[1, 2]), &[1]).is_empty(), "Brim went up");
}

#[tokio::test]
async fn containment_deletes_every_webhook_of_the_nuker_only() {
    let Some(t) = crate::test_support::T::new(905).await else {
        return;
    };
    let mut sum = RevertSummary::default();
    drop_webhooks_of(&t.app, t.g(0), Id::new(424242), &[], &mut sum).await;
    assert_eq!(t.calls("DELETE /webhooks/71 "), 1);
    assert_eq!(
        t.calls("DELETE /webhooks/72 "),
        0,
        "another member's webhook stays"
    );
    assert_eq!((sum.ops, sum.done.len(), sum.failed.len()), (1, 1, 0));
    t.cleanup().await;
}

#[test]
fn a_nuker_left_free_is_reported_once_and_a_stopped_one_again() {
    let (gid, actor) = (Id::new(9_123_001), Id::new(9_123_002));
    let mark = |stopped| {
        REPORTED
            .lock()
            .unwrap()
            .insert((gid.get(), actor.get()), (Instant::now(), stopped))
    };
    assert!(!reported_free(gid, actor));
    mark(false);
    assert!(
        reported_free(gid, actor),
        "a failed containment is not reported again"
    );
    mark(true);
    assert!(
        !reported_free(gid, actor),
        "released and nuking again: a new report"
    );
    assert!(reported(gid, actor));
}

/// R1: past the limit a fight is still reverted, once a minute per (guild, actor, member);
/// the member update path shares that minute.
#[test]
fn a_stopped_fight_still_reverts_once_a_minute() {
    let mut m = Fights::new();
    let (k, t0) = ((1, 2, 3), Instant::now());
    for i in 1..=FIGHT_MAX {
        assert_eq!(fight_count(&mut m, k, t0), (i, true));
    }
    let at = |s| t0 + Duration::from_secs(s);
    assert_eq!(fight_count(&mut m, k, at(1)), (FIGHT_MAX + 1, false));
    assert!(fight_held(&mut m, 1, 3, at(30)));
    assert!(!fight_held(&mut m, 1, 4, at(30)), "another member");
    assert!(!fight_held(&mut m, 1, 3, at(61)), "a minute on: reverted");
    assert!(fight_held(&mut m, 1, 3, at(62)));
    assert!(!fight_count(&mut m, k, at(100)).1);
    assert!(fight_count(&mut m, k, at(122)).1);
    assert!(!fight_count(&mut m, k, at(123)).1);
}

#[test]
fn nuke_dm_caps_lists_and_leaves_empty_sections_out() {
    let quarantined = Contained {
        applied: Applied::Quarantined,
        bot_role: None,
    };
    let mut sum = RevertSummary {
        ops: 3,
        done: vec![],
        failed: vec![],
        reinvite: vec![],
        recreated: 0,
        stripped: 0,
        missing: 0,
    };
    let calm = nuke_dm((Some(7), "abc123"), 42, quarantined, &sum, None);
    assert!(calm.contains("**Undone:** 3 of 3 steps"), "{calm}");
    assert!(calm.contains("Quarantined") && calm.contains("<@42>"));
    assert!(calm.contains("Case `7` (nuke incident `abc123`)"));
    for gone in [
        "Recreated",
        "Could not undo",
        "Cannot be undone",
        "Details:",
    ] {
        assert!(!calm.contains(gone), "{gone} in {calm}");
    }
    // The worst case: long ids everywhere, many failed steps and kicks.
    let big = u64::MAX;
    sum.ops = 200;
    sum.failed = (0..100)
        .map(|_| Inverse::AddRoles {
            user: big,
            roles: vec![1; 300],
        })
        .collect();
    sum.reinvite = vec![big; 100];
    (sum.missing, sum.stripped, sum.recreated) = (50, 50, 999);
    let logs = format!("https://discord.com/channels/{big}/{big}");
    let full = nuke_dm(
        (Some(i32::MAX), "abc123"),
        big,
        quarantined,
        &sum,
        Some(&logs),
    );
    assert!(full.contains("**Undone:** 100 of 200 steps"));
    assert!(full.contains("**Recreated from backup:** 999"));
    assert_eq!(full.matches("Give <@").count(), LIST_CAP, "{full}");
    assert!(full.contains("- and 90 more"));
    assert!(full.contains("re-invite them:") && full.contains(" and 90 more\n"));
    assert!(full.contains("`50` deleted") && full.contains("`50` recreated roles"));
    assert!(full.ends_with(&format!("Details: {logs}")));
    assert!(
        full.chars().count() < 2000,
        "{} chars",
        full.chars().count()
    );
    // The log lists the same failed steps.
    let log = report_log((Some(7), "abc123"), 42, quarantined, "test", &sum).build();
    let text = log.description.unwrap_or_default();
    assert!(text.contains(&failed_list(&sum.failed)), "{text}");
}

#[test]
fn one_nuke_run_per_actor_and_late_actions_rerun_it() {
    let mut runs = HashMap::new();
    let k = (1, 2);
    let first = claim_run(&mut runs, k).unwrap();
    assert!(claim_run(&mut runs, k).is_none()); // a second event while it runs
    assert!(claim_run(&mut runs, (1, 3)).is_some()); // another actor runs on its own
    assert!(rerun(&mut runs, k)); // that event is reverted once more
    assert!(!rerun(&mut runs, k)); // nothing new: the claim is freed
    let second = claim_run(&mut runs, k).unwrap(); // so a later action starts a new run
                                                   // The first run frees its claim after `jobs::finish`: the second run's claim stays.
    release(&mut runs, k, first);
    assert!(claim_run(&mut runs, k).is_none());
    release(&mut runs, k, second);
    assert!(claim_run(&mut runs, k).is_some());
}

#[test]
fn quarantine_keeps_only_the_quarantine_role_and_managed_roles() {
    let id = |n| Id::<RoleMarker>::new(n);
    let got = role_list(Some(id(9)), &[id(1), id(2), id(3)], |r| {
        [id(2), id(7)].contains(r)
    });
    assert_eq!(got, vec![id(9), id(2)]);
    assert!(role_list(None, &[id(1)], |_| false).is_empty());
}

#[test]
fn held_means_only_what_quarantine_leaves() {
    let id = |n| Id::<RoleMarker>::new(n);
    let (q, managed) = (Some(id(9)), [id(2)]);
    assert!(held(&[id(9), id(2)], q, &managed));
    assert!(held(&[id(9)], q, &managed));
    assert!(
        !held(&[id(9), id(1)], q, &managed),
        "a role given back by hand"
    );
    assert!(
        !held(&[id(2)], q, &managed),
        "the quarantine role taken off"
    );
    assert!(!held(&[], q, &managed));
    // No (or a deleted) quarantine role: stripped to managed roles is held.
    assert!(held(&[id(2)], None, &managed));
    assert!(!held(&[id(1)], None, &managed));
}

/// Runs only when DATABASE_URL points at a scratch Postgres.
#[tokio::test]
async fn quarantine_rows_keep_their_kind_and_saved_roles() {
    let Ok(url) = brim_core::db::test_url() else {
        return;
    };
    let pool = brim_core::db::connect(&url).await.unwrap();
    let key = (6_200_000_000 + std::process::id() as i64, 42);
    let row = |u: i64| {
        let pool = &pool;
        async move {
            sqlx::query_as::<_, (Vec<i64>, bool)>(
                "SELECT saved_roles, on_join FROM quarantines WHERE guild_id = $1 AND user_id = $2",
            )
            .bind(key.0)
            .bind(u)
            .fetch_optional(pool)
            .await
            .unwrap()
        }
    };
    let (long_ago, later) = (
        DateTime::from_timestamp(1, 0),
        DateTime::from_timestamp(4e9 as i64, 0),
    );
    // A join quarantine; a real one on top of it wins and keeps the saved list.
    let first = save_row(&pool, key, (&[], true, None)).await.unwrap();
    assert!(first.inserted && first.old.is_none());
    let real = save_row(&pool, key, (&[9], false, None)).await.unwrap();
    assert_eq!(row(42).await, Some((vec![], false)));
    // A failed role change puts the join quarantine back.
    restore_row(&pool, key, real).await.unwrap();
    assert_eq!(row(42).await, Some((vec![], true)));
    // A join quarantine never turns a real one back into a join one.
    save_row(&pool, key, (&[], false, None)).await.unwrap();
    save_row(&pool, key, (&[], true, None)).await.unwrap();
    assert_eq!(row(42).await, Some((vec![], false)));
    // Holding other roles in a membership from after the quarantine (a rejoin with
    // autoroles): the saved list stays.
    save_row(&pool, key, (&[7], false, later)).await.unwrap();
    assert_eq!(row(42).await, Some((vec![], false)));
    // Released by hand in the same membership, then quarantined again: today's roles.
    let again = save_row(&pool, key, (&[7, 8], false, long_ago))
        .await
        .unwrap();
    assert_eq!(row(42).await, Some((vec![7, 8], false)));
    // A quarantine written meanwhile is not undone by a failed one.
    sqlx::query("UPDATE quarantines SET saved_roles = '{5}' WHERE guild_id = $1")
        .bind(key.0)
        .execute(&pool)
        .await
        .unwrap();
    restore_row(&pool, key, again).await.unwrap();
    assert_eq!(row(42).await, Some((vec![5], false)));
    // A failed first quarantine leaves no row, unless another wrote it meanwhile.
    let k2 = (key.0, 43);
    let made = save_row(&pool, k2, (&[1], false, None)).await.unwrap();
    restore_row(&pool, k2, made).await.unwrap();
    assert_eq!(row(43).await, None);
    let made = save_row(&pool, k2, (&[1], true, None)).await.unwrap();
    save_row(&pool, k2, (&[1], false, None)).await.unwrap();
    restore_row(&pool, k2, made).await.unwrap();
    assert_eq!(
        row(43).await,
        Some((vec![1], false)),
        "a real one is never deleted"
    );
    // An identical write meanwhile is a new version too: the failed one leaves it.
    let first = save_row(&pool, k2, (&[1], false, None)).await.unwrap();
    save_row(&pool, k2, (&[1], false, None)).await.unwrap();
    restore_row(&pool, k2, first).await.unwrap();
    assert_eq!(row(43).await, Some((vec![1], false)));
    sqlx::query("DELETE FROM quarantines WHERE guild_id = $1")
        .bind(key.0)
        .execute(&pool)
        .await
        .unwrap();
}

/// Runs the bot steps with fake calls; `fail` names the call that errors.
async fn bot_run(role: Result<Option<u8>>, fail: &str) -> (Contained, Vec<&'static str>) {
    let calls = std::cell::RefCell::new(vec![]);
    let call = |name: &'static str| {
        calls.borrow_mut().push(name);
        if name == fail {
            anyhow::bail!("{name} failed")
        }
        Ok(())
    };
    let done = contain_bot(
        role,
        |_| std::future::ready(call("clear")),
        || std::future::ready(call("quarantine")),
        || std::future::ready(call("kick")),
    )
    .await
    .unwrap();
    (done, calls.into_inner())
}

#[tokio::test]
async fn a_bot_is_kicked_only_when_clearing_or_quarantine_fails() {
    let c = |applied, bot_role| Contained { applied, bot_role };
    assert_eq!(
        bot_run(Ok(Some(1)), "").await,
        (
            c(Applied::Quarantined, Some(true)),
            vec!["clear", "quarantine"]
        )
    );
    assert_eq!(
        bot_run(Ok(None), "").await,
        (c(Applied::Quarantined, None), vec!["quarantine"])
    );
    assert_eq!(
        bot_run(Ok(Some(1)), "clear").await,
        (c(Applied::Kicked, Some(false)), vec!["clear", "kick"])
    );
    assert_eq!(
        bot_run(Ok(Some(1)), "quarantine").await,
        (
            c(Applied::Kicked, Some(true)),
            vec!["clear", "quarantine", "kick"]
        )
    );
    // The bot's role could not be read: it may still hold it, so it is kicked.
    assert_eq!(
        bot_run(Err(anyhow::anyhow!("rate limited")), "").await,
        (c(Applied::Kicked, None), vec!["kick"])
    );
}

#[test]
fn only_dangerous_roles_below_the_bot_are_taken() {
    let id = |n| Id::<RoleMarker>::new(n);
    let mention = brim_antinuke::MENTION_EVERYONE;
    let perms = HashMap::from([
        (id(1), 1 << 3),
        (id(2), 1 << 10),
        (id(3), 1 << 3),
        (id(5), mention),
        (id(6), mention | (1 << 2)),
    ]);
    let positions = HashMap::from([(id(1), 2), (id(2), 3), (id(3), 9), (id(5), 1), (id(6), 4)]);
    let member = [1, 2, 3, 4, 5, 6].map(id);
    let taken = |everyone| dangerous_below_bot(&member, &perms, everyone, &positions, 5);
    assert_eq!(taken(0), [1, 5, 6].map(id));
    // Every member may mention everyone: a colour role with only that gives nothing more.
    assert_eq!(taken(mention | (1 << 10)), [1, 6].map(id));
}

/// An unban is banned again, a timeout ended, a rename put back; a deleted invite or event
/// is counted on its card but has nothing to undo.
#[test]
fn unbans_timeouts_and_renames_have_an_undo() {
    let entry = |kind: u16, changes: serde_json::Value| -> AuditLogEntry {
        serde_json::from_value(json!({"action_type": kind, "changes": changes,
            "id": "1", "user_id": "2", "target_id": "3"}))
        .unwrap()
    };
    let unban = entry(23, json!([]));
    assert_eq!(watched(&unban), Some(Action::Unban));
    assert_eq!(
        inverse(Action::Unban, &unban),
        vec![Inverse::Ban {
            user: 3,
            until: None
        }]
    );
    let t = entry(
        24,
        json!([{"key": "communication_disabled_until", "new_value": "2030-01-01T00:00:00+00:00"}]),
    );
    assert_eq!(watched(&t), Some(Action::Timeout));
    assert_eq!(
        inverse(Action::Timeout, &t),
        vec![Inverse::EndTimeout {
            user: 3,
            until: 1_893_456_000
        }]
    );
    let renamed = entry(
        31,
        json!([{"key": "name", "old_value": "mods", "new_value": "nuked"}]),
    );
    let back = Inverse::Rename {
        id: 3,
        role: true,
        name: "mods".into(),
        from: "nuked".into(),
    };
    assert_eq!(inverse(Action::RoleUpdate, &renamed), vec![back]);
    let channel = entry(
        11,
        json!([{"key": "name", "old_value": "general", "new_value": "x"}]),
    );
    assert!(matches!(
        &inverse(Action::ChannelUpdate, &channel)[..],
        [Inverse::Rename { role: false, .. }]
    ));
    let topic = entry(
        11,
        json!([{"key": "topic", "old_value": "a", "new_value": "b"}]),
    );
    assert!(
        inverse(Action::ChannelUpdate, &topic).is_empty(),
        "only a rename is undone"
    );
    for (kind, action) in [
        (42, Action::ChannelUpdate),
        (102, Action::ScheduledEventCreate),
    ] {
        let gone = entry(kind, json!([]));
        assert_eq!(watched(&gone), Some(action));
        assert!(inverse(action, &gone).is_empty());
    }
}

/// The dashboard's Rule coverage table reads `Action::undo`; it must say what `inverse` does.
#[test]
fn undo_matches_inverse() {
    let e: AuditLogEntry = serde_json::from_value(json!({
        "action_type": 1, "changes": [{"key": "name", "old_value": "a", "new_value": "b"},
            {"key": "communication_disabled_until", "new_value": "2030-01-01T00:00:00+00:00"}],
        "id": "1", "user_id": "2", "target_id": "3"
    }))
    .unwrap();
    for a in Action::ALL {
        let undone = inverse(a, &e)
            .iter()
            .any(|i| !matches!(i, Inverse::Reinvite { .. }));
        let want = a.undo() == brim_antinuke::Undo::Yes;
        assert_eq!(undone, want, "{a:?}");
    }
}

/// security review (option A): only an Owner or Extra Owner, or a `quarantine` permit, may give a
/// quarantined member roles back; a Trusted Admin only for a join quarantine.
#[test]
fn a_trusted_admin_is_held_by_a_quarantine() {
    use permits::Level;
    let permit = |w: &str| Level::Custom {
        rank: 1,
        perms: vec![],
        whitelist: vec![w.into()],
        limits: Default::default(),
    };
    for (l, quarantine, join) in [
        (Level::Owner, true, true),
        (Level::ExtraOwner, true, true),
        (Level::TrustedAdmin, false, true),
        (permit("quarantine"), true, true),
        (permit("automod"), false, false),
        (Level::None, false, false),
    ] {
        assert_eq!(hold_exempt(&l, false), quarantine, "{l:?}");
        assert_eq!(hold_exempt(&l, true), join, "{l:?}");
    }
}

#[test]
fn timeouts_and_role_renames_are_watched_other_updates_not() {
    let entry = |t: u16, changes: serde_json::Value| -> AuditLogEntry {
        serde_json::from_value(json!({
            "action_type": t, "changes": changes, "id": "1", "user_id": "2", "target_id": "3"
        }))
        .unwrap()
    };
    let timeout =
        json!([{"key": "communication_disabled_until", "new_value": "2030-01-01T00:00:00+00:00"}]);
    let lifted =
        json!([{"key": "communication_disabled_until", "old_value": "2030-01-01T00:00:00+00:00"}]);
    let rename = json!([{"key": "name", "old_value": "a", "new_value": "b"}]);
    assert_eq!(watched(&entry(24, timeout)), Some(Action::Timeout));
    assert_eq!(watched(&entry(24, lifted)), None);
    assert_eq!(watched(&entry(31, rename)), Some(Action::RoleUpdate));
    assert_eq!(watched(&entry(31, json!([]))), None);
    assert_eq!(watched(&entry(23, json!([]))), Some(Action::Unban));
    // A role taken from a member counts (heat only) and is given back; a role given does not.
    let taken = entry(
        25,
        json!([{"key": "$remove", "new_value": [{"id": "9", "name": "r"}]}]),
    );
    assert_eq!(watched(&taken), Some(Action::RoleRemove));
    assert_eq!(
        inverse(Action::RoleRemove, &taken),
        [Inverse::AddRoles {
            user: 3,
            roles: vec![9]
        }]
    );
    let given = json!([{"key": "$add", "new_value": [{"id": "9", "name": "r"}]}]);
    assert_eq!(watched(&entry(25, given)), None);
}

#[test]
fn new_triggers_are_watched_and_undone() {
    let entry = |t: u16, changes: serde_json::Value| -> AuditLogEntry {
        serde_json::from_value(json!({
            "action_type": t, "changes": changes, "id": "1", "user_id": "2", "target_id": "3"
        }))
        .unwrap()
    };
    for (t, a, inv) in [
        (
            80,
            Action::IntegrationCreate,
            vec![Inverse::DeleteIntegration { id: 3 }],
        ),
        (82, Action::IntegrationDelete, vec![]),
        (
            60,
            Action::EmojiCreate,
            vec![Inverse::DeleteEmoji { id: 3 }],
        ),
        (
            90,
            Action::StickerCreate,
            vec![Inverse::DeleteSticker { id: 3 }],
        ),
        (
            100,
            Action::ScheduledEventCreate,
            vec![Inverse::DeleteScheduledEvent { id: 3 }],
        ),
        (132, Action::SoundboardDelete, vec![]),
        (112, Action::ThreadDelete, vec![]),
    ] {
        let e = entry(t, json!([]));
        assert_eq!(watched(&e), Some(a), "{t}");
        assert_eq!(inverse(a, &e), inv, "{t}");
    }
    // Soundboard create and update are not watched. Voice moves and disconnects are counted
    // only by `voice_nuke`, so a merged entry is never counted by two paths.
    for t in [130, 26, 27] {
        assert_eq!(watched(&entry(t, json!([]))), None, "{t}");
    }
    let hash = "0123456789abcdef0123456789abcdef";
    let both = entry(
        1,
        json!([{"key": "name", "old_value": "Home", "new_value": "Nuked"},
               {"key": "icon_hash", "old_value": hash, "new_value": format!("a_{hash}")}]),
    );
    assert_eq!(watched(&both), Some(Action::GuildUpdate));
    assert_eq!(
        inverse(Action::GuildUpdate, &both),
        vec![
            Inverse::GuildName {
                name: "Home".into(),
                from: Some("Nuked".into()),
            },
            Inverse::GuildIcon {
                hash: Some(hash.into()),
                from: Some(Some(format!("a_{hash}"))),
            }
        ]
    );
    // An icon added where there was none is removed again.
    let added = entry(1, json!([{"key": "icon_hash", "new_value": hash}]));
    assert_eq!(
        inverse(Action::GuildUpdate, &added),
        vec![Inverse::GuildIcon {
            hash: None,
            from: Some(Some(hash.into())),
        }]
    );
    // Other server settings (here the vanity URL) are not this card.
    let vanity = entry(
        1,
        json!([{"key": "vanity_url_code", "old_value": "a", "new_value": "b"}]),
    );
    assert_eq!(watched(&vanity), None);
}

/// Runs only when DATABASE_URL points at a scratch Postgres. A row the revert did not read
/// (here one without an inverse, as an action logged while it ran) stays unreverted.
#[tokio::test]
async fn revert_marks_only_the_rows_it_read() {
    let Ok(url) = brim_core::db::test_url() else {
        return;
    };
    let pool = brim_core::db::connect(&url).await.unwrap();
    let app = App::new(
        twilight_http::Client::new(String::new()),
        twilight_http::Client::new(String::new()),
        pool,
        brim_automod::discord_api::Api::new(""),
        Id::new(1),
    );
    let gid = Id::new(6_400_000_000 + std::process::id() as u64);
    let actor = Id::new(42);
    for (action, inv) in [
        ("Kick", Some(json!(Inverse::Reinvite { user: 7 }))),
        ("ChannelUpdate", None),
    ] {
        sqlx::query("INSERT INTO action_log (guild_id, actor_id, action, target_id, inverse) VALUES ($1,$2,$3,7,$4)")
            .bind(gid.get() as i64)
            .bind(actor.get() as i64)
            .bind(action)
            .bind(inv)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    let sum = revert_actor(&app, gid, actor, now_secs() - 60, None)
        .await
        .unwrap();
    assert_eq!(sum.reinvite, vec![7]);
    let left: Vec<(String,)> = sqlx::query_as(
        "SELECT action FROM action_log WHERE guild_id=$1 AND NOT reverted ORDER BY id",
    )
    .bind(gid.get() as i64)
    .fetch_all(&app.pool)
    .await
    .unwrap();
    assert_eq!(left, vec![("ChannelUpdate".to_string(),)]);
}

/// Runs only when DATABASE_URL points at a scratch Postgres. Reverting the bot (`/revert
/// actor:@Brim`) never lifts its quarantines or gives a nuking bot its role back.
#[tokio::test]
async fn reverting_the_bot_keeps_its_containments() {
    let Ok(url) = brim_core::db::test_url() else {
        return;
    };
    let pool = brim_core::db::connect(&url).await.unwrap();
    let app = App::new(
        twilight_http::Client::new(String::new()),
        twilight_http::Client::new(String::new()),
        pool,
        brim_automod::discord_api::Api::new(""),
        Id::new(1),
    );
    let gid = Id::new(6_460_000_000 + std::process::id() as u64);
    for (action, inv) in [
        ("quarantine", json!(Inverse::Unquarantine { user: 7 })),
        (
            "bot_role_cleared",
            json!(Inverse::RolePerms { id: 8, perms: 8 }),
        ),
        ("Kick", json!(Inverse::Reinvite { user: 9 })),
    ] {
        sqlx::query("INSERT INTO action_log (guild_id, actor_id, action, target_id, inverse) VALUES ($1,1,$2,7,$3)")
            .bind(gid.get() as i64)
            .bind(action)
            .bind(inv)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    let sum = revert_actor(&app, gid, app.me, now_secs() - 60, None)
        .await
        .unwrap();
    assert_eq!((sum.ops, sum.failed.len(), sum.reinvite), (0, 0, vec![9]));
    let left: Vec<(String,)> = sqlx::query_as(
        "SELECT action FROM action_log WHERE guild_id=$1 AND NOT reverted ORDER BY id",
    )
    .bind(gid.get() as i64)
    .fetch_all(&app.pool)
    .await
    .unwrap();
    let left: Vec<_> = left.into_iter().map(|r| r.0).collect();
    assert_eq!(left, ["quarantine", "bot_role_cleared"]);
    sqlx::query("DELETE FROM action_log WHERE guild_id=$1")
        .bind(gid.get() as i64)
        .execute(&app.pool)
        .await
        .unwrap();
}

/// Runs only when DATABASE_URL points at a scratch Postgres. A restart keeps the anti-nuke
/// window, the permit command limit and heat panic (N3).
#[tokio::test]
async fn windows_survive_a_restart() {
    let Ok(url) = brim_core::db::test_url() else {
        return;
    };
    let pool = brim_core::db::connect(&url).await.unwrap();
    let app = App::new(
        twilight_http::Client::new(String::new()),
        twilight_http::Client::new(String::new()),
        pool,
        brim_automod::discord_api::Api::new(""),
        Id::new(1),
    );
    let g = 6_480_000_000 + std::process::id() as i64;
    // A merged entry counted twice, a second inverse row of one entry, and a case row.
    for (action, n) in [("Ban", 2), ("Ban", 0), ("ban", 1)] {
        sqlx::query(
            "INSERT INTO action_log (guild_id, actor_id, action, counted) VALUES ($1,42,$2,$3)",
        )
        .bind(g)
        .bind(action)
        .bind(n)
        .execute(&app.pool)
        .await
        .unwrap();
    }
    sqlx::query("INSERT INTO command_uses (guild_id, actor_id, action) VALUES ($1, $1, 'ban')")
        .bind(g)
        .execute(&app.pool)
        .await
        .unwrap();
    // A row from before 4005 has no guild: skipped, not counted anywhere.
    sqlx::query("INSERT INTO command_uses (actor_id, action) VALUES ($1, 'kick')")
        .bind(g)
        .execute(&app.pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO heat_panic (guild_id, raiders, until) VALUES ($1, '{42}', $2)")
        .bind(g)
        .bind(now_secs() + 60)
        .execute(&app.pool)
        .await
        .unwrap();
    seed_windows(&app).await.unwrap();
    let limit = brim_antinuke::Limit {
        per_minute: 3,
        per_hour: 10,
    };
    let v = {
        let mut an = app.antinuke.lock().unwrap();
        an.limits = HashMap::from([(Action::Ban, limit)]);
        an.on_action(g as u64, 42, Action::Kick, false, Instant::now())
    };
    assert!(
        matches!(v, Verdict::Quarantine(c) if c.minute == 3),
        "{v:?}"
    );
    let one = permits::Limit {
        per_min: 1,
        per_hour: 5,
    };
    let allowed = app
        .rate_limiter
        .lock()
        .unwrap()
        .allow(g, g, "ban", one, Instant::now());
    assert!(!allowed, "the use before the restart counts");
    {
        let mut rl = app.rate_limiter.lock().unwrap();
        let now = Instant::now();
        assert!(rl.allow(g + 1, g, "ban", one, now), "another server's use");
        assert!(
            rl.allow(g, g, "kick", one, now),
            "an old row without a guild"
        );
    }
    assert!(crate::panic::is_raider(
        &app,
        Id::new(g as u64),
        Id::new(42)
    ));
    for t in ["action_log", "heat_panic"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {t} WHERE guild_id = $1"
        )))
        .bind(g)
        .execute(&app.pool)
        .await
        .unwrap();
    }
    sqlx::query("DELETE FROM command_uses WHERE actor_id = $1")
        .bind(g)
        .execute(&app.pool)
        .await
        .unwrap();
}

/// Runs only when DATABASE_URL points at a scratch Postgres.
#[tokio::test]
async fn only_roles_with_a_permit_are_guarded() {
    let Ok(url) = brim_core::db::test_url() else {
        return;
    };
    let pool = brim_core::db::connect(&url).await.unwrap();
    let g = 6_490_000_000 + std::process::id() as i64;
    let (id,): (i64,) = sqlx::query_as(
        "INSERT INTO permits (guild_id, name, rank, perms) VALUES ($1, 'Mods', 1, '{ban}') RETURNING id",
    )
    .bind(g)
    .fetch_one(&pool)
    .await
    .unwrap();
    let (weak,): (i64,) = sqlx::query_as(
        "INSERT INTO permits (guild_id, name, rank, whitelist) VALUES ($1, 'Links', 1, '{links}') RETURNING id",
    )
    .bind(g)
    .fetch_one(&pool)
    .await
    .unwrap();
    // The D16 attack: one narrow anti-nuke whitelist is enough to guard the role.
    let (narrow,): (i64,) = sqlx::query_as(
        "INSERT INTO permits (guild_id, name, rank, whitelist) VALUES ($1, 'Deleters', 1, '{wl_channel_delete}') RETURNING id",
    )
    .bind(g)
    .fetch_one(&pool)
    .await
    .unwrap();
    for (p, r) in [(id, 7), (weak, 8), (weak, 7), (narrow, 9)] {
        sqlx::query("INSERT INTO permit_roles (permit_id, guild_id, role_id) VALUES ($1, $2, $3)")
            .bind(p)
            .bind(g)
            .bind(r)
            .execute(&pool)
            .await
            .unwrap();
    }
    // A level role (Trusted Admin, Owner) is always guarded.
    sqlx::query(
        "INSERT INTO level_roles (guild_id, level, role_id) VALUES ($1, 'trusted_admin', 6)",
    )
    .bind(g)
    .execute(&pool)
    .await
    .unwrap();
    let mut got = permit_roles_in(&pool, g, &[5, 6, 7, 8, 9]).await.unwrap();
    got.sort();
    // 7 is guarded through its ban permit; 8 carries only a link whitelist.
    assert_eq!(got, vec![(6, true), (7, true), (8, false), (9, true)]);
    // Only 9's permit has an anti-nuke whitelist: a Trusted Admin may not hand that one out.
    assert_eq!(owner_only_roles(&pool, g, &got).await.unwrap(), vec![9]);
    assert!(permit_roles_in(&pool, g + 1, &[7])
        .await
        .unwrap()
        .is_empty());
    sqlx::query("DELETE FROM permits WHERE guild_id = $1")
        .bind(g)
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("DELETE FROM level_roles WHERE guild_id = $1")
        .bind(g)
        .execute(&pool)
        .await
        .unwrap();
}

/// Review 11-14 (G): one take-back log per (guild, actor, role set) per 10 minutes, the next
/// one counting the repeats.
#[test]
fn take_back_logs_are_throttled_with_a_count() {
    let mut m = TakeBacks::new();
    let t0 = Instant::now();
    let key = || (1, 2, vec![3]);
    assert_eq!(take_back_log_due(&mut m, key(), t0), Some(None));
    assert_eq!(take_back_log_due(&mut m, key(), t0), None);
    assert_eq!(take_back_log_due(&mut m, (1, 2, vec![4]), t0), Some(None));
    assert_eq!(
        take_back_log_due(&mut m, key(), t0 + Duration::from_secs(1)),
        None
    );
    let later = t0 + TAKE_BACK_LOG_EVERY;
    assert_eq!(take_back_log_due(&mut m, key(), later), Some(Some((2, t0))));
    assert_eq!(take_back_log_due(&mut m, key(), later), None);
}

/// Q6: the owner is DMed once, at the fifth take-back by one (guild, actor), whatever roles.
#[test]
fn the_owner_dm_comes_once_after_five_take_backs() {
    let mut m = OwnerDms::default();
    let due: Vec<bool> = (0..7).map(|_| owner_dm_due(&mut m, (1, 2))).collect();
    assert_eq!(due, [false, false, false, false, true, false, false]);
    assert!(!owner_dm_due(&mut m, (1, 3)), "another actor counts alone");
    // The size cap clears the counts, never the sent ones.
    m.counts.extend((0..10_001).map(|i| ((9, i), 1)));
    assert!(!owner_dm_due(&mut m, (9, 0)));
    assert!((0..5).all(|_| !owner_dm_due(&mut m, (1, 2))), "never again");
}

#[test]
fn only_a_replayed_entry_has_an_age() {
    // An entry from 2015: live, it still counts now (a fast host clock changes nothing).
    assert_eq!(replay_age(1 << 22, false), Duration::ZERO);
    assert!(replay_age(1 << 22, true) > HOUR);
}

#[test]
fn an_unread_config_never_changes_the_quarantine_row() {
    assert_eq!(row_flags(Kind::Real, true, true), (false, true));
    assert_eq!(row_flags(Kind::Real, false, true), (false, false));
    assert_eq!(row_flags(Kind::Deadline, true, true), (false, false));
    assert_eq!(row_flags(Kind::Deadline, false, true), (true, false));
    assert_eq!(row_flags(Kind::Again(true), false, true), (true, false));
}

#[test]
fn changes_to_locked_targets_are_found() {
    use brim_automod::lockdown::SILENCE;
    // A Role lock saved role 5 with 2048 | 8 (Send, Administrator) and took Administrator;
    // a channel lock on 9 saved its overwrite of role 5 as allow 64, deny 1024.
    let lock: brim_automod::lockdown::Snapshot = serde_json::from_value(json!({
        "kind": "Role", "role_perms": [[5, 2056]], "channel_denies": [[9, 5]],
        "join_lock": false, "invites_paused": false, "prior": [[9, 5, 64 | 2048, 1024]]
    }))
    .unwrap();
    let entry = |t: u16, target: &str, changes: serde_json::Value| -> AuditLogEntry {
        serde_json::from_value(json!({
            "action_type": t, "changes": changes, "id": "1", "user_id": "2",
            "target_id": target, "options": {"id": "5", "type": "0"}
        }))
        .unwrap()
    };
    // M1: two quick edits each set back to the lock's value, never to the first edit.
    for (old, new) in [("2048", "2056"), ("2056", "2064")] {
        let perms = json!([{"key": "permissions", "old_value": old, "new_value": new}]);
        assert_eq!(
            lock_target(&entry(31, "5", perms), std::slice::from_ref(&lock)),
            Some(Locked::Role {
                id: 5,
                to: Permissions::from_bits_retain(2048)
            })
        );
    }
    let perms = json!([{"key": "permissions", "old_value": "0", "new_value": "2048"}]);
    assert_eq!(
        lock_target(&entry(31, "6", perms), std::slice::from_ref(&lock)),
        None
    );
    // A channel-only lock saved Administrator (8) and takes none; staff removed it, then
    // someone changed the role: the set-back must not give Administrator back.
    let server: brim_automod::lockdown::Snapshot = serde_json::from_value(json!({
        "kind": "Server", "role_perms": [[5, 2056]], "channel_denies": [],
        "join_lock": false, "invites_paused": false
    }))
    .unwrap();
    let perms = json!([{"key": "permissions", "old_value": "0", "new_value": "2048"}]);
    assert_eq!(
        lock_target(&entry(31, "5", perms), std::slice::from_ref(&server)),
        Some(Locked::Role {
            id: 5,
            to: Permissions::empty()
        })
    );
    let want = Some(Locked::Overwrite {
        channel: 9,
        role: 5,
        allow: Permissions::from_bits_retain((64 | 2048) & !SILENCE),
        deny: Permissions::from_bits_retain(1024 | SILENCE),
    });
    for (old, new) in [("3072", "64"), ("64", "0")] {
        let deny = json!([{"key": "deny", "old_value": old, "new_value": new}]);
        assert_eq!(
            lock_target(&entry(14, "9", deny), std::slice::from_ref(&lock)),
            want
        );
    }
    let deny = json!([{"key": "deny", "old_value": "2048", "new_value": "0"}]);
    assert_eq!(
        lock_target(&entry(15, "9", deny.clone()), std::slice::from_ref(&lock)),
        want,
        "a deleted overwrite is written again"
    );
    assert_eq!(
        lock_target(&entry(14, "8", deny.clone()), std::slice::from_ref(&lock)),
        None
    );
    assert_eq!(lock_target(&entry(14, "9", deny), &[]), None, "no lock");
    // The lock saved allow Manage Channels (16); staff took it away since. A set-back must
    // not give it back, unless the entry's old allow still had it.
    let mut managed = lock.clone();
    let mut shown = lock.clone();
    shown.shown = vec![(9, 5, 2048)];
    let deny = json!([{"key": "deny", "old_value": "0", "new_value": "2048"}]);
    assert_eq!(lock_target(&entry(14, "9", deny), &[shown]), None, "staff");
    managed.prior = vec![(9, 5, 16 | 65536, 1024)];
    let allow_of = |old: &str| match lock_target(
        &entry(
            14,
            "9",
            json!([{"key": "allow", "old_value": old, "new_value": "8256"}]),
        ),
        std::slice::from_ref(&managed),
    ) {
        Some(Locked::Overwrite { allow, .. }) => allow.bits(),
        other => panic!("{other:?}"),
    };
    assert_eq!(allow_of("65536"), 65536 & !SILENCE);
    // A combined lock took Ban Members (4) from a staff role and gave it Send in Threads: the
    // set-back leaves its own Send.
    let threads = 1u64 << 38;
    let all: brim_automod::lockdown::Snapshot = serde_json::from_value(json!({
        "kind": "All", "role_perms": [[5, 2052]], "masks": [[5, 4]], "given": [[5, threads]],
        "channel_denies": [], "join_lock": true, "invites_paused": false
    }))
    .unwrap();
    let perms = json!([{"key": "permissions", "old_value": "2048", "new_value": "2052"}]);
    assert_eq!(
        lock_target(&entry(31, "5", perms), std::slice::from_ref(&all)),
        Some(Locked::Role {
            id: 5,
            to: Permissions::from_bits_retain(2048 | threads)
        })
    );
    // A blind lock hid the channel: it stays hidden.
    let blind: brim_automod::lockdown::Snapshot = serde_json::from_value(json!({
        "kind": "Blind", "role_perms": [], "channel_denies": [[9, 5]],
        "prior": [[9, 5, 1024, 0]], "denied": [[9, 5, SILENCE | 1024]],
        "join_lock": false, "invites_paused": false
    }))
    .unwrap();
    let deny = json!([{"key": "deny", "old_value": "3072", "new_value": "0"}]);
    assert_eq!(
        lock_target(&entry(14, "9", deny), std::slice::from_ref(&blind)),
        Some(Locked::Overwrite {
            channel: 9,
            role: 5,
            allow: Permissions::empty(),
            deny: Permissions::from_bits_retain(SILENCE | 1024),
        })
    );
    assert_eq!(allow_of("65552"), 65552 & !SILENCE);
}

#[test]
fn channel_access_of_a_quarantined_member_is_found() {
    use twilight_model::channel::permission_overwrite::{
        PermissionOverwrite as Ow, PermissionOverwriteType as K,
    };
    let ow = |id: u64, kind, allow: u64, deny: u64| Ow {
        allow: Permissions::from_bits_retain(allow),
        deny: Permissions::from_bits_retain(deny),
        id: Id::new(id),
        kind,
    };
    let p = Permissions::from_bits_retain;
    // Their own allow, a managed role's allow, and an unrelated role's.
    let ows = [
        ow(7, K::Member, 1024, 2),
        ow(3, K::Role, 2048, 0),
        ow(4, K::Role, 8, 0),
    ];
    assert_eq!(
        channel_grant(&ows, 7, &[3]),
        Some((p(1024 | 2048), Some((p(1024), p(2)))))
    );
    assert_eq!(channel_grant(&ows[2..], 7, &[3]), None);
    assert_eq!(channel_grant(&ows[1..], 7, &[3]), Some((p(2048), None)));
    // A member overwrite that only denies grants nothing.
    assert_eq!(channel_grant(&[ow(7, K::Member, 0, 1024)], 7, &[]), None);
}

#[test]
fn full_heat_contains_like_a_limit() {
    let c = brim_antinuke::Counts { minute: 3, hour: 3 };
    let allow = Verdict::Allow(c);
    assert_eq!(breach(&allow, false, Action::Ban), None);
    assert_eq!(
        breach(&allow, true, Action::Ban).as_deref(),
        Some("anti-nuke heat reached 100%")
    );
    assert!(breach(&Verdict::Quarantine(c), true, Action::Ban)
        .unwrap()
        .starts_with("Ban limit reached"));
}

#[test]
fn only_carried_out_ops_count_as_undone() {
    let ban = Inverse::Unban { user: 7 };
    let chan = Inverse::DeleteChannel { id: 5 };
    let name = |n: &str| Inverse::GuildName {
        name: n.into(),
        from: Some("x".into()),
    };
    let settled = Inverse::GuildName {
        name: "orig".into(),
        from: None,
    };
    let ops = [ban.clone(), settled.clone()];
    assert!(undone(&ban, &ops, &[]));
    assert!(!undone(&ban, &ops, std::slice::from_ref(&ban)), "failed");
    assert!(!undone(&chan, &ops, &[]), "filtered out");
    assert!(
        undone(&name("a"), &ops, &[]),
        "merged into the settled rename"
    );
    assert!(!undone(&name("a"), &ops, &[settled]));
    assert!(undone(&Inverse::Reinvite { user: 7 }, &[], &[]));
}

/// Runs only when DATABASE_URL points at a scratch Postgres. A filtered op and a deleted
/// channel that no backup can bring back stay unreverted, for a later `/revert`.
#[tokio::test]
async fn revert_leaves_what_it_did_not_undo() {
    let Ok(url) = brim_core::db::test_url() else {
        return;
    };
    let pool = brim_core::db::connect(&url).await.unwrap();
    let app = App::new(
        twilight_http::Client::new(String::new()),
        twilight_http::Client::new(String::new()),
        pool,
        brim_automod::discord_api::Api::new(""),
        Id::new(1),
    );
    let gid = Id::new(6_450_000_000 + std::process::id() as u64);
    let actor = Id::new(42);
    for (action, inv) in [
        (
            "ChannelCreate",
            Some(json!(Inverse::DeleteChannel { id: 9 })),
        ),
        ("ChannelDelete", None),
        ("Kick", Some(json!(Inverse::Reinvite { user: 7 }))),
    ] {
        sqlx::query("INSERT INTO action_log (guild_id, actor_id, action, target_id, inverse) VALUES ($1,$2,$3,9,$4)")
            .bind(gid.get() as i64)
            .bind(actor.get() as i64)
            .bind(action)
            .bind(inv)
            .execute(&app.pool)
            .await
            .unwrap();
    }
    let off = BackupsCfg {
        restore: false,
        ..Default::default()
    };
    let sum = revert_actor(&app, gid, actor, now_secs() - 60, Some(&off))
        .await
        .unwrap();
    assert_eq!((sum.ops, sum.failed.len(), sum.recreated), (0, 0, 0));
    let left: Vec<(String,)> = sqlx::query_as(
        "SELECT action FROM action_log WHERE guild_id=$1 AND NOT reverted ORDER BY id",
    )
    .bind(gid.get() as i64)
    .fetch_all(&app.pool)
    .await
    .unwrap();
    let left: Vec<_> = left.into_iter().map(|r| r.0).collect();
    assert_eq!(left, ["ChannelCreate", "ChannelDelete"]);
    sqlx::query("DELETE FROM action_log WHERE guild_id=$1")
        .bind(gid.get() as i64)
        .execute(&app.pool)
        .await
        .unwrap();
}

#[test]
fn a_nuke_counts_under_the_limit_it_hit() {
    let c = brim_antinuke::Counts { minute: 3, hour: 3 };
    let why = breach(&Verdict::Quarantine(c), false, Action::ChannelDelete);
    assert_eq!(cause(&why.unwrap()), "channel_delete");
    let hot = breach(&Verdict::Allow(c), true, Action::Ban);
    assert_eq!(cause(&hot.unwrap()), "heat");
    assert_eq!(cause("touched a quarantined member"), "guard");
    assert_eq!(
        cause("banned <@5>, who holds (Rate limit reached)"),
        "guard"
    );
}

/// Runs only when DATABASE_URL points at a scratch Postgres.
#[tokio::test]
async fn nuke_case_grows_and_is_saved() {
    let Ok(url) = brim_core::db::test_url() else {
        return;
    };
    let pool = brim_core::db::connect(&url).await.unwrap();
    let app = App::new(
        twilight_http::Client::new(String::new()),
        twilight_http::Client::new(String::new()),
        pool,
        brim_automod::discord_api::Api::new(""),
        Id::new(1),
    );
    let gid = Id::new(6_000_000_000 + std::process::id() as u64);
    let first = record_nuke(
        &app,
        gid,
        Id::new(10),
        &[Inverse::DeleteChannel { id: 5 }],
        true,
    )
    .await;
    first.1.unwrap();
    let first = first.0;
    let second = record_nuke(&app, gid, Id::new(11), &[Inverse::Unban { user: 7 }], false).await;
    second.1.unwrap();
    let second = second.0;
    assert_eq!(first, second);
    let (data,): (serde_json::Value,) =
        sqlx::query_as("SELECT data FROM nuke_incidents WHERE guild_id=$1 AND case_id=$2")
            .bind(gid.get() as i64)
            .bind(&first)
            .fetch_one(&app.pool)
            .await
            .unwrap();
    assert_eq!(data["quarantined"], serde_json::json!([10]));
    assert_eq!(data["failed"], serde_json::json!([11]));
    assert_eq!(data["reverted"].as_array().unwrap().len(), 2);
    sqlx::query("DELETE FROM nuke_incidents WHERE guild_id=$1")
        .bind(gid.get() as i64)
        .execute(&app.pool)
        .await
        .unwrap();
}

/// Runs only when DATABASE_URL points at a scratch Postgres.
#[tokio::test]
async fn quarantine_record_inverse_roundtrips() {
    let Ok(url) = brim_core::db::test_url() else {
        return;
    };
    let pool = brim_core::db::connect(&url).await.unwrap();
    let app = App::new(
        twilight_http::Client::new(String::new()),
        twilight_http::Client::new(String::new()),
        pool,
        brim_automod::discord_api::Api::new(""),
        Id::new(1),
    );
    let gid = Id::new(6_100_000_000 + std::process::id() as u64);
    record_quarantine(&app, gid, Id::new(42)).await.unwrap();
    let (actor, inv): (i64, serde_json::Value) = sqlx::query_as(
        "SELECT actor_id, inverse FROM action_log WHERE guild_id=$1 AND action='quarantine'",
    )
    .bind(gid.get() as i64)
    .fetch_one(&app.pool)
    .await
    .unwrap();
    assert_eq!(actor, 1);
    assert_eq!(
        serde_json::from_value::<Inverse>(inv).unwrap(),
        Inverse::Unquarantine { user: 42 }
    );
    sqlx::query("DELETE FROM action_log WHERE guild_id=$1")
        .bind(gid.get() as i64)
        .execute(&app.pool)
        .await
        .unwrap();
}
