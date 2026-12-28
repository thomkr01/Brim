//! Tests of `modcmds` (own file to keep modcmds.rs under 1000 lines).
use super::*;
use crate::prefix::parse;

fn pf(s: &str, resolved: Option<u64>) -> Result<ModCmd, String> {
    from_prefix(&parse(s).unwrap(), resolved)
}

#[test]
fn prefix_parsing() {
    let big = 123_456_789_012_345_678u64;
    assert_eq!(
        pf(&format!("unban {big}"), None),
        Ok(ModCmd::Unban { user: big })
    );
    assert!(pf("unban", None).is_err());
    assert_eq!(
        pf("untimeout bob", Some(5_000_000)),
        Ok(ModCmd::Untimeout { user: 5_000_000 })
    );
    assert_eq!(pf("unwarn 7", None), Ok(ModCmd::Unwarn { case: 7 }));
    assert_eq!(
        pf(&format!("purge 50 {big}"), None),
        Ok(ModCmd::Purge {
            count: 50,
            user: Some(big),
            from: None,
            filters: vec![],
            own: vec![],
            before: None
        })
    );
    assert!(pf("purge 5000", None).is_err());
    assert_eq!(
        pf("slowmode 10s", None),
        Ok(ModCmd::Slowmode {
            secs: 10,
            channels: vec![]
        })
    );
    assert_eq!(
        pf("slowmode off", None),
        Ok(ModCmd::Slowmode {
            secs: 0,
            channels: vec![]
        })
    );
    assert!(pf("slowmode 7h", None).is_err());
    assert_eq!(
        pf("sm <#5000000> <#6000000> 1h", None),
        Ok(ModCmd::Slowmode {
            secs: 3600,
            channels: vec![5_000_000, 6_000_000]
        })
    );
    assert_eq!(
        pf("cases modify 3 ?r typo", None),
        Ok(ModCmd::CasesEdit {
            case: 3,
            reason: "typo".into()
        })
    );
    assert_eq!(
        pf("cases 3", None),
        Ok(ModCmd::CasesView {
            case: Some(3),
            user: None,
            by: None,
            kind: None
        })
    );
    assert_eq!(
        pf("cases", None),
        Ok(ModCmd::CasesView {
            case: None,
            user: None,
            by: None,
            kind: None
        })
    );
    assert_eq!(
        pf("editc 3 fixed typo", None),
        Ok(ModCmd::CasesEdit {
            case: 3,
            reason: "fixed typo".into()
        })
    );
    assert!(pf("editreason 3", None).is_err());
    assert_eq!(
        pf("caseoff 4", None),
        Ok(ModCmd::CaseSet {
            case: 4,
            active: false
        })
    );
    assert_eq!(
        pf("opencase 4", None),
        Ok(ModCmd::CaseSet {
            case: 4,
            active: true
        })
    );
    assert_eq!(
        pf("clearwarns 5000000", None),
        Ok(ModCmd::ClearWarns { user: 5_000_000 })
    );
}

#[test]
fn multi_target_and_purge_aliases() {
    let cmd = ModCmd::Unban { user: 1 };
    assert_eq!(cmd.with_user(2), Some(ModCmd::Unban { user: 2 }));
    assert_eq!(
        ModCmd::Slowmode {
            secs: 1,
            channels: vec![]
        }
        .with_user(2),
        None
    );
    let big = 123_456_789_012_345_678u64;
    let c = pf(&format!("bc 20 {big}"), None).unwrap();
    let ModCmd::Purge { filters, .. } = c else {
        panic!()
    };
    assert_eq!(filters, vec![purge::Filter::Bots]);
    assert_eq!(
        purge::Filter::parse("-sus", None),
        Ok(purge::Filter::Suspicious)
    );
    assert_eq!(purge::Filter::parse("@", None), Ok(purge::Filter::Mentions));
    assert_eq!(
        purge::Filter::parse("=", Some("Hi")),
        Ok(purge::Filter::Equals("hi".into()))
    );
}

#[test]
fn note_prefix() {
    let big = 123_456_789_012_345_678u64;
    assert_eq!(
        pf(&format!("note add {big} ?r rude in vc"), None),
        Ok(ModCmd::NoteAdd {
            user: big,
            text: "rude in vc".into()
        })
    );
    assert!(pf(&format!("note add {big}"), None).is_err()); // text required
    assert_eq!(
        pf("note remove q413p9", None),
        Ok(ModCmd::NoteRemove {
            id: "q413p9".into(),
            user: None
        })
    );
    // Ids the parser reads as a duration or a number keep their typed form.
    assert_eq!(
        word_after("t!note Remove 12345M", "remove").as_deref(),
        Some("12345m")
    );
    assert_eq!(word_after("t!note remove", "remove"), None);
    assert_eq!(
        pf(&format!("note {big}"), None),
        Ok(ModCmd::NoteList {
            user: Some(big),
            id: None,
            by: None
        })
    );
    assert_eq!(
        ModCmd::NoteList {
            user: None,
            id: None,
            by: None
        }
        .perm(),
        "notes_view"
    );
}

#[test]
fn dehoist_alias() {
    assert_eq!(
        pf("dehoist 5000000", None),
        Ok(ModCmd::Sanitize { user: 5_000_000 })
    );
}

#[test]
fn a_server_wide_note_sweep_always_asks() {
    let all = ModCmd::NoteSweep {
        user: None,
        by: None,
    };
    assert!(all.asks_confirm(false) && all.asks_confirm(true));
    let one = ModCmd::NoteSweep {
        user: Some(5),
        by: None,
    };
    assert!(!one.asks_confirm(false) && one.asks_confirm(true));
    let by = ModCmd::NoteSweep {
        user: None,
        by: Some(5),
    };
    assert!(!by.asks_confirm(false));
    assert!(!ModCmd::NoteRemove {
        id: "a".into(),
        user: None
    }
    .asks_confirm(true));
}

#[test]
fn note_logs_show_the_change() {
    use crate::modview::note_log;
    use brim_core::notes::{NoteAction, NoteLog};
    let text = |n: &NoteLog| serde_json::to_string(&note_log(n).build()).unwrap();
    let modify = NoteLog {
        action: NoteAction::Modify,
        id: Some("1d300v".into()),
        user: Some(7),
        by: 8,
        text: Some("new words".into()),
        old: Some("old words".into()),
        ..NoteLog::default()
    };
    let t = text(&modify);
    assert!(t.contains("Note Modified") && t.contains("1d300v"), "{t}");
    assert!(
        t.contains("- old words") && t.contains("+ new words"),
        "{t}"
    );
    let sweep = NoteLog {
        action: NoteAction::Sweep,
        by: 8,
        count: Some(3),
        ..NoteLog::default()
    };
    let t = text(&sweep);
    assert!(
        t.contains("Whole server") && t.contains("Notes Removed") && t.contains('3'),
        "{t}"
    );
}

/// Closing or reopening a warn case changes warn points, so `cases` alone is not enough for it.
/// Runs only when DATABASE_URL points at a scratch Postgres.
#[tokio::test]
async fn a_warn_case_is_closed_only_with_the_warn_permit() {
    let Some(t) = crate::test_support::T::new(988).await else {
        return;
    };
    t.server_config(0, t.owner(), serde_json::json!({})).await;
    t.exec("INSERT INTO cases (guild_id, case_no, kind, user_id, mod_id, points) VALUES ($1, 1, 'warn', 5, 6, 3), ($1, 2, 'kick', 5, 6, 0)")
        .await;
    let with = |perms: &[&str]| permits::Level::Custom {
        rank: 1,
        perms: perms.iter().map(|p| p.to_string()).collect(),
        whitelist: vec![],
        limits: Default::default(),
    };
    let set = |level: permits::Level, case: i32, active: bool| {
        let t = &t;
        async move {
            let cmd = ModCmd::CaseSet { case, active };
            let (by, ch) = ((Id::new(9), &level), Id::new(88));
            let r = run(
                &t.app,
                t.g(0),
                Id::new(t.owner()),
                by,
                ch,
                cmd,
                (None, None),
                false,
            );
            Box::pin(r).await.unwrap().text
        }
    };
    let points = || cases::warn_points(&t.app.pool, t.g(0).get() as i64, 5);
    t.exec("UPDATE cases SET expires_at = now() + interval '1 day' WHERE guild_id = $1 AND kind = 'warn'")
        .await;
    // `timeout` implies `cases`, but neither reaches the warn points.
    for perms in [&["cases"][..], &["timeout"]] {
        let text = set(with(perms), 1, false).await;
        assert!(text.ends_with("needs the `warn` permit"), "{text}");
    }
    assert_eq!(points().await.unwrap(), 3);
    assert_eq!(set(with(&["cases"]), 2, false).await, "Case #2 closed");
    assert_eq!(set(with(&["warn"]), 1, false).await, "Case #1 closed");
    assert_eq!(points().await.unwrap(), 0);
    // Reopening gives the points back, which is a warn.
    let text = set(with(&["cases"]), 1, true).await;
    assert!(text.ends_with("needs the `warn` permit"), "{text}");
    assert_eq!(points().await.unwrap(), 0);
    t.cleanup().await;
}

/// Warnings, strikes and notes are Brim's own records: a member ranked above Brim can have them
/// changed. A permit still protects.
#[tokio::test]
async fn records_of_a_member_above_brim_can_be_changed() {
    let Some(t) = crate::test_support::T::new(792).await else {
        return;
    };
    t.server_config(0, t.owner(), serde_json::json!({})).await;
    t.cache_channels(0, &[]);
    let (g, user) = (t.g(0).get(), t.base + 5);
    {
        let mut all = t.app.guilds.lock().unwrap();
        let mut info = (*all[&t.g(0)]).clone();
        info.roles.insert(Id::new(77), 20);
        all.insert(t.g(0), std::sync::Arc::new(info));
    }
    t.set(|m| {
        m.members.insert((g, user), vec![77]);
    });
    let me = permits::Level::Owner;
    let note = ModCmd::NoteAdd {
        user,
        text: "a short note".into(),
    };
    for cmd in [
        note,
        ModCmd::ClearWarns { user },
        ModCmd::ClearStrikes { user },
    ] {
        let (by, ch) = ((Id::new(t.owner()), &me), Id::new(88));
        let r = run(
            &t.app,
            t.g(0),
            Id::new(t.owner()),
            by,
            ch,
            cmd,
            (None, None),
            false,
        );
        let text = Box::pin(r).await.unwrap().text;
        assert!(!text.contains("above"), "{text}");
    }
    let notes = "SELECT count(*) FROM notes WHERE guild_id = $1";
    assert_eq!(t.count(notes).await, 1);
    t.exec("DELETE FROM notes WHERE guild_id = $1").await;
    t.cleanup().await;
}

/// A note about a moderator: chat takes and refuses what the dashboard does.
#[tokio::test]
async fn a_note_follows_the_record_rule_and_not_the_permit_protection() {
    let Some(t) = crate::test_support::T::new(795).await else {
        return;
    };
    t.server_config(0, t.owner(), serde_json::json!({})).await;
    t.cache_channels(0, &[]);
    let (g, me, mate, admin) = (t.g(0).get(), t.base + 5, t.base + 6, t.base + 7);
    t.set(|m| {
        for u in [me, mate, admin] {
            m.members.insert((g, u), vec![]);
        }
    });
    t.exec("INSERT INTO permits (id, guild_id, name, perms) VALUES ($1 + 7, $1, 'Helpers', '{notes_manage,notes_view}')")
        .await;
    for sql in [
        format!("INSERT INTO trusted_admins (guild_id, user_id) VALUES ($1, {admin})"),
        format!(
            "INSERT INTO permit_members (permit_id, guild_id, user_id) VALUES ($1 + 7, $1, {mate})"
        ),
    ] {
        t.exec(Box::leak(sql.into_boxed_str())).await;
    }
    let owner = Id::new(t.owner());
    let level = t.app.level(t.g(0), owner, Id::new(mate)).await.unwrap();
    assert!(!level.immune() && level.has("notes_manage"), "{level:?}");
    let run_as = |cmd: ModCmd| {
        let (t, level) = (&t, &level);
        async move {
            let by = (Id::new(me), level);
            let r = run(
                &t.app,
                t.g(0),
                owner,
                by,
                Id::new(88),
                cmd,
                (None, None),
                false,
            );
            Box::pin(r).await.unwrap().text
        }
    };
    let note = |user| ModCmd::NoteAdd {
        user,
        text: "a short note".into(),
    };
    let own = run_as(note(me)).await;
    assert!(own.contains("about you"), "{own}");
    let immune = run_as(note(admin)).await;
    assert!(immune.contains("is immune"), "{immune}");
    let notes = "SELECT count(*) FROM notes WHERE guild_id = $1";
    assert_eq!(t.count(notes).await, 0);
    run_as(note(mate)).await;
    assert_eq!(t.count(notes).await, 1);
    let sweep = |user| ModCmd::NoteSweep {
        user: Some(user),
        by: None,
    };
    assert!(run_as(sweep(me)).await.contains("about you"));
    run_as(sweep(mate)).await;
    assert_eq!(t.count(notes).await, 0);
    for table in ["permit_members", "permits", "trusted_admins"] {
        t.exec(Box::leak(
            format!("DELETE FROM {table} WHERE guild_id = $1").into_boxed_str(),
        ))
        .await;
    }
    t.cleanup().await;
}

#[test]
fn note_length_entry_names_the_limits() {
    let m = brim_logging::botmsg::render("reply.note.length", None, &[]);
    let want = format!("A note must be {NOTE_MIN} to {NOTE_MAX} characters long");
    assert_eq!(m["content"], want.as_str());
    assert_eq!(
        cases::CASE_TEXT_MAX,
        1000,
        "the case and proof limit replies say 1,000"
    );
}

/// A dashboard Unban runs the `unban` command for the staff member who pressed it: the owner's
/// unban lifts the ban and makes the case; a member with no permit lifts nothing.
#[tokio::test]
async fn a_dashboard_unban_runs_the_command_as_the_staff_member() {
    let Some(t) = crate::test_support::T::new(130).await else {
        return;
    };
    t.server_config(0, t.owner(), serde_json::json!({})).await;
    let user = t.base + 5;
    t.ban(0, user, "spam");
    let job =
        |by: u64| json!({"by": by, "user": user, "what": "unban", "reason": "appeal by mail"});
    lift_job(&t.app, t.g(0), &job(t.base + 7)).await.unwrap();
    assert!(t.banned(0, user).is_some(), "no permit, no unban");
    lift_job(&t.app, t.g(0), &job(t.owner())).await.unwrap();
    assert!(t.banned(0, user).is_none());
    let cases = t
        .count("SELECT count(*) FROM cases WHERE guild_id = $1 AND kind = 'unban'")
        .await;
    assert_eq!(cases, 1);
    let bad = json!({"by": t.owner(), "user": user, "what": "ban"});
    assert!(lift_job(&t.app, t.g(0), &bad).await.is_err());
    t.cleanup().await;
}

/// `verify` that releases a member the Raider List quarantined records it, so the list leaves
/// them alone on their next join.
#[tokio::test]
async fn verify_of_a_listed_member_keeps_the_list_off_them() {
    let Some(t) = crate::test_support::T::new(523).await else {
        return;
    };
    t.server_config(0, t.owner(), serde_json::json!({})).await;
    let (g, user) = (t.g(0).get() as i64, t.base + 6);
    t.set(|m| {
        let bot_and_base = vec![(g as u64, false, 0, 0), (100, false, 8, 10)];
        m.roles.insert(g as u64, bot_and_base);
        m.members
            .insert((g as u64, crate::test_support::ME), vec![100]);
        m.members.insert((g as u64, user), vec![]);
    });
    t.app.invalidate_guild(t.g(0));
    for sql in [
        "INSERT INTO quarantines (guild_id, user_id, saved_roles) VALUES ($1, $2, '{}')",
        "INSERT INTO raider_actions (guild_id, user_id, action) VALUES ($1, $2, 'quarantine')",
    ] {
        sqlx::query(sql)
            .bind(g)
            .bind(user as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
    }
    let level = permits::Level::Owner;
    let r = run(
        &t.app,
        t.g(0),
        Id::new(t.owner()),
        (Id::new(t.owner()), &level),
        Id::new(88),
        ModCmd::Verify { user },
        (None, None),
        false,
    );
    let done = Box::pin(r).await.unwrap();
    // The default result embed drops the first line, so the explanation is not on it.
    let shown = result_embed_text("verify", done);
    assert!(shown.contains("so no role was added"), "{shown}");
    assert!(shown.contains("Released from quarantine"), "{shown}");
    assert!(crate::raiders::allowed(&t.app, t.g(0), user).await.unwrap());
    let case = "SELECT count(*) FROM cases WHERE guild_id = $1 AND kind = 'unquarantine'";
    assert_eq!(t.count(case).await, 1, "the release is on record");
    t.cleanup().await;
}

fn result_embed_text(kind: &str, done: reply::Applied) -> String {
    let embeds = reply::result_embeds(kind, &[done], Default::default(), None, 9);
    embeds[0].description.clone().unwrap()
}

/// A bot that cannot be quarantined is kicked: the result embed says so.
#[tokio::test]
async fn a_bot_kicked_in_place_of_a_quarantine_is_named_in_the_result() {
    let Some(t) = crate::test_support::T::new(785).await else {
        return;
    };
    t.server_config(0, t.owner(), json!({})).await;
    let (g, user) = (t.g(0).get(), t.base + 6);
    t.set(|m| {
        let bot_and_base = vec![(g, false, 0, 0), (100, false, 8, 10)];
        m.roles.insert(g, bot_and_base);
        m.members.insert((g, crate::test_support::ME), vec![100]);
        m.members.insert((g, user), vec![]);
        m.bots.push(user);
        m.fail_role_add = true;
        m.fail_member_edit = true;
    });
    t.app.invalidate_guild(t.g(0));
    let level = permits::Level::Owner;
    let r = run(
        &t.app,
        t.g(0),
        Id::new(t.owner()),
        (Id::new(t.owner()), &level),
        Id::new(88),
        ModCmd::Quarantine { user },
        (None, None),
        false,
    );
    let shown = result_embed_text("quarantine", Box::pin(r).await.unwrap());
    let both = "could not be quarantined, so it was kicked";
    assert!(shown.contains(both), "{shown}");
    t.cleanup().await;
}

/// An edit that changes nothing is no staff work, as on the dashboard.
#[tokio::test]
async fn only_a_real_case_edit_counts_in_the_stats() {
    let Some(t) = crate::test_support::T::new(815).await else {
        return;
    };
    let (gid, g) = (t.g(0), t.g(0).get() as i64);
    t.server_config(0, t.owner(), json!({})).await;
    let warn = cases::NewCase {
        guild_id: g,
        kind: "warn",
        user_id: 5,
        mod_id: 6,
        reason: Some("spam"),
        points: 1,
        duration_s: None,
        proof: None,
        inverse: None,
        feature: "staff",
    };
    let no = cases::create(&t.app.pool, warn).await.unwrap();
    let by = Id::new(t.owner());
    let edits = async || {
        t.count("SELECT count(*) FROM mod_actions WHERE guild_id = $1 AND kind = 'case_edit'")
            .await
    };
    for (reason, active, n) in [
        (Some("spam"), None, 0),
        (None, Some(true), 0),
        (Some("ads"), None, 1),
        (None, Some(false), 2),
        (None, Some(false), 2),
    ] {
        case_edit(&t.app, gid, by, no, reason.map(String::from), active)
            .await
            .unwrap();
        assert_eq!(edits().await, n, "{reason:?} {active:?}");
    }
    for i in 0..cases::PROOFS_MAX {
        let text = format!("https://example.com/{i}");
        let link = (cases::proof_kind(&text), text.as_str());
        cases::add_proof(&t.app.pool, g, no, link, (6, None), None)
            .await
            .unwrap();
    }
    let full = proof_add(&t.app, gid, by, no, ("one more", None), Some(5)).await;
    full.unwrap();
    assert_eq!(edits().await, 2, "no proof was added");
    t.exec("DELETE FROM mod_actions WHERE guild_id = $1").await;
    t.cleanup().await;
}

/// Long reasons and proofs still fit one message; one case shows its whole reason.
#[tokio::test]
async fn case_and_proof_lists_fit_one_message() {
    let Some(t) = crate::test_support::T::new(123).await else {
        return;
    };
    let gid = t.g(0);
    let g = gid.get() as i64;
    t.server_config(0, t.owner(), serde_json::json!({})).await;
    t.exec("INSERT INTO cases (guild_id, case_no, kind, user_id, mod_id, points, reason) SELECT $1, n, 'warn', 5, 6, 0, repeat('x', 1000) FROM generate_series(1, 10) n")
        .await;
    t.exec("INSERT INTO case_proofs (guild_id, case_no, kind, body, verified, added_by) SELECT $1, 1, 'text', repeat('y', 900), false, 6 FROM generate_series(1, 4)")
        .await;
    let list = crate::modview::view_cases(&t.app, g, None, Some(5), None, None, 0)
        .await
        .unwrap();
    assert!(
        list.chars().count() <= 2000 && list.contains("`#1`"),
        "{list}"
    );
    let one = crate::modview::view_cases(&t.app, g, Some(1), None, None, None, 0)
        .await
        .unwrap();
    assert!(one.contains(&"x".repeat(1000)));
    let proofs = super::proof_list(&t.app, gid, 1).await.unwrap().text;
    assert!(proofs.chars().count() <= 2000, "{proofs}");
    assert!(proofs.ends_with("...and 2 more"), "{proofs}");
    t.cleanup().await;
}

/// A channel that refuses does not hide the slowmode set on the others: case, log and a reply
/// that names it.
#[tokio::test]
async fn a_part_failed_slowmode_keeps_its_case() {
    let Some(t) = crate::test_support::T::new(124).await else {
        return;
    };
    let gid = t.g(0);
    t.server_config(0, t.owner(), serde_json::json!({})).await;
    t.set(|m| {
        let mut live = crate::test_support::Live::new(gid.get(), t.owner(), 0);
        live.channel(t.base + 1, serde_json::json!({}))
            .channel(t.base + 2, serde_json::json!({}));
        m.live.insert(gid.get(), live);
        m.fail_writes = Some((1, 10, 403));
    });
    let cmd = ModCmd::Slowmode {
        secs: 10,
        channels: vec![t.base + 1, t.base + 2],
    };
    let done = run(
        &t.app,
        gid,
        Id::new(t.owner()),
        (Id::new(t.owner()), &permits::Level::Owner),
        Id::new(t.base + 1),
        cmd,
        (None, None),
        false,
    )
    .await
    .unwrap();
    assert_eq!(done.case, Some(1));
    let not = format!("Not set in <#{}>", t.base + 2);
    assert!(done.text.contains(&not), "{}", done.text);
    let note: String = sqlx::query_scalar("SELECT reason FROM cases WHERE guild_id = $1")
        .bind(gid.get() as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
    assert_eq!(note, format!("10s in <#{}>", t.base + 1));
    t.cleanup().await;
}

/// A warn that reaches a ban does not pass a `ban` command that the server narrowed.
#[tokio::test]
async fn a_warn_point_ban_follows_the_command_settings() {
    let Some(t) = crate::test_support::T::new(128).await else {
        return;
    };
    let gid = t.g(0);
    let cfg = serde_json::json!({"commands": {"ban": {"only": "owner"}},
        "misc": {"auto_warn_actions": true, "warn_actions": [{"points": 1, "action": "ban"}]}});
    t.server_config(0, t.owner(), cfg).await;
    let warn = cases::NewCase {
        guild_id: gid.get() as i64,
        kind: "warn",
        user_id: 5,
        mod_id: 6,
        reason: None,
        points: 1,
        duration_s: None,
        proof: None,
        inverse: None,
        feature: "staff",
    };
    cases::create(&t.app.pool, warn).await.unwrap();
    let actor = permits::Level::Custom {
        rank: 1,
        perms: ["warn", "ban"].map(String::from).into(),
        whitelist: vec![],
        limits: Default::default(),
    };
    let cfg = t.app.cfg(gid.get()).await.unwrap();
    let by = Some((Id::new(6), &actor));
    let (text, _) = commands::apply_warn_actions(&t.app, &cfg.misc, gid, Id::new(5), 1, by)
        .await
        .unwrap()
        .unwrap();
    assert!(text.contains("can use `ban`"), "{text}");
    assert_eq!(t.calls("/bans/"), 0);
    t.cleanup().await;
}
