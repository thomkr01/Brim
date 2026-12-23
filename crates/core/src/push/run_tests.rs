use super::*;
use crate::push::channels::{outline, place_steps, Access, Item, Move};
use brim_antinuke::OverwriteImg;

fn ch(id: u64, parent: Option<u64>) -> ChannelImg {
    ChannelImg {
        more: Default::default(),
        id,
        name: format!("c{id}"),
        kind: if parent.is_none() && id >= 100 { 4 } else { 0 },
        parent,
        position: 0,
        topic: None,
        nsfw: false,
        overwrites: vec![],
    }
}

fn role(id: u64) -> RoleImg {
    RoleImg {
        more: Default::default(),
        id,
        name: format!("r{id}"),
        color: 0,
        permissions: 0,
        position: 1,
        hoist: false,
        mentionable: false,
        managed: false,
        bot: false,
    }
}

fn item(f: impl FnOnce(&mut Item)) -> Item {
    let mut it = Item::default();
    f(&mut it);
    it
}

#[test]
fn a_step_is_the_same_call_the_dashboard_made() {
    let made = HashMap::from([("new-1".to_string(), "900".to_string())]);
    let create = Step::Create {
        key: "new-2".into(),
        kind: 0,
        name: "news".into(),
        parent: Some("new-1".into()),
        position: 3,
        overwrites: vec![OverwriteImg {
            target: 7,
            is_role: true,
            allow: 1024,
            deny: 0,
        }],
    };
    let r = request(5, &create, &made).unwrap();
    assert_eq!((r.method, r.path.as_str()), ("POST", "guilds/5/channels"));
    let b = r.body.unwrap();
    assert_eq!(b["parent_id"], "900");
    assert_eq!(b["permission_overwrites"][0]["id"], "7");
    // A category that was not made stops the step, it is never sent without its category.
    assert!(request(5, &create, &HashMap::new()).is_err());
    let moves = Step::Positions(vec![Move {
        id: 10,
        position: 1,
        parent: Some(None),
    }]);
    let r = request(5, &moves, &made).unwrap();
    assert_eq!((r.method, r.path.as_str()), ("PATCH", "guilds/5/channels"));
    assert_eq!(r.body.unwrap()[0]["parent_id"], Value::Null);
    let r = request(5, &Step::RoleDelete { id: 8 }, &made).unwrap();
    assert_eq!(
        (r.method, r.path.as_str(), r.body),
        ("DELETE", "guilds/5/roles/8", None)
    );
}

#[test]
fn a_create_answer_gives_the_new_id_and_an_icon_needs_its_hash() {
    let create = Step::RoleCreate {
        key: "new-4".into(),
        body: json!({"name": "x"}),
    };
    assert_eq!(
        made(&create, &json!({"id": "77"})).unwrap(),
        Some(("new-4".into(), "77".into()))
    );
    assert!(made(&create, &json!({})).is_err());
    let icon = Step::Server(json!({"icon": "data:image/png;base64,AA"}));
    assert!(made(&icon, &json!({"icon": null})).is_err());
    assert_eq!(
        made(&icon, &json!({"icon": "abc"})).unwrap(),
        Some((ICON.into(), "abc".into()))
    );
    assert_eq!(made(&Step::Delete { id: 1 }, &json!({})).unwrap(), None);
}

#[test]
fn a_step_names_every_live_thing_it_needs() {
    let s = Step::Positions(vec![Move {
        id: 10,
        position: 0,
        parent: Some(Some("100".into())),
    }]);
    assert_eq!(needs(&s), vec![10, 100]);
    let s = Step::Create {
        key: "new-1".into(),
        kind: 0,
        name: "a".into(),
        parent: Some("new-0".into()),
        position: 0,
        overwrites: vec![],
    };
    assert!(needs(&s).is_empty());
    let s = Step::Overwrite {
        channel: 10,
        ow: OverwriteImg {
            target: 7,
            is_role: true,
            allow: 0,
            deny: 0,
        },
    };
    assert_eq!(needs(&s), vec![10, 7]);
}

#[test]
fn a_change_whose_target_was_deleted_is_cancelled_with_what_needs_it() {
    let mut d = Draft::default();
    // Renamed, but deleted by hand meanwhile.
    d.items
        .insert("11".into(), item(|i| i.name = Some("old".into())));
    // A delete of a channel that is gone already: done, not cancelled.
    d.items.insert("12".into(), item(|i| i.delete = true));
    // A new channel in a deleted category.
    d.items.insert(
        "new-1".into(),
        item(|i| {
            i.kind = Some(0);
            i.name = Some("news".into());
            i.parent = Some(Some("100".into()));
        }),
    );
    // Access for a deleted role.
    d.items.insert(
        "13".into(),
        item(|i| {
            i.access = Some(Access {
                roles: vec!["70".into()],
                ..Default::default()
            })
        }),
    );
    // Still fine.
    d.items
        .insert("14".into(), item(|i| i.name = Some("kept".into())));
    d.roles.insert("71".into(), Default::default());
    d.role_order = Some(vec!["71".into(), "72".into()]);
    let live = [ch(13, None), ch(14, None)];
    let roles = [role(72)];
    let names = HashMap::from([(11, "general".to_string()), (100, "Info".to_string())]);
    let out = cancel_gone(&mut d, &live, &roles, &names);
    assert_eq!(d.items.keys().collect::<Vec<_>>(), ["14"]);
    assert!(d.roles.is_empty());
    assert_eq!(d.role_order, Some(vec!["72".into()]));
    assert_eq!(out.len(), 4, "{out:?}");
    assert!(out.iter().any(|o| o == "#general was deleted in Discord"));
    assert!(out
        .iter()
        .any(|o| o.contains("#news: its category Info was deleted")));
    assert!(out.iter().any(|o| o.contains("the role @70")));
}

#[test]
fn a_made_channel_is_found_again_by_name_kind_category_and_time() {
    let mut d = Draft::default();
    d.items.insert(
        "new-0".into(),
        item(|i| {
            i.kind = Some(0);
            i.name = Some("news".into());
            i.parent = Some(Some("100".into()));
        }),
    );
    // Discord's first second; an id made 5000 ms after it.
    const E: i64 = 1_420_070_400_000;
    let id = 5000u64 << 22;
    let mut c = ch(id, Some(100));
    c.name = "news".into();
    let old = ch(1 << 22, Some(100));
    assert_eq!(
        adopt(&d, "new-0", E + 4000, &[c.clone(), old.clone()], &[]),
        Some(id)
    );
    // Made before the press: not ours.
    assert_eq!(adopt(&d, "new-0", E + 6000, &[c.clone()], &[]), None);
    // Two that fit: none is taken.
    let mut c2 = c.clone();
    c2.id += 1;
    assert_eq!(adopt(&d, "new-0", E + 4000, &[c, c2], &[]), None);
}

#[test]
fn a_finished_push_leaves_only_the_changes_made_after_the_press() {
    let mut sent = Draft::default();
    sent.items
        .insert("1".into(), item(|i| i.name = Some("a".into())));
    sent.items
        .insert("2".into(), item(|i| i.name = Some("b".into())));
    sent.next = 4;
    let mut live = sent.clone();
    live.next = 2;
    // Edited again after the press, and a new change.
    live.items
        .insert("2".into(), item(|i| i.name = Some("c".into())));
    live.items.insert("3".into(), item(|i| i.delete = true));
    minus(&mut live, &sent);
    assert_eq!(live.items.keys().collect::<Vec<_>>(), ["2", "3"]);
    assert_eq!(live.next, 4);
}

mod db {
    use super::*;

    async fn setup(offset: i64) -> Option<(PgPool, i64)> {
        let url = crate::db::test_url().ok()?;
        let pool = crate::db::connect(&url).await.unwrap();
        let gid = 7_100_000_000 + std::process::id() as i64 * 10 + offset;
        sqlx::query("DELETE FROM channel_drafts WHERE guild_id = $1")
            .bind(gid)
            .execute(&pool)
            .await
            .unwrap();
        Some((pool, gid))
    }

    /// The draft and its push job: `end_lost` of a test beside it ends a push without one.
    async fn draft(pool: &PgPool, gid: i64, d: &Draft) {
        sqlx::query("DELETE FROM scheduled_jobs WHERE guild_id = $1")
            .bind(gid)
            .execute(pool)
            .await
            .unwrap();
        crate::jobs::enqueue(pool, gid, KIND, json!({}), 4_000_000_000)
            .await
            .unwrap();
        sqlx::query("INSERT INTO channel_drafts (guild_id, draft, updated_by) VALUES ($1, $2, 1)")
            .bind(gid)
            .bind(sqlx::types::Json(d))
            .execute(pool)
            .await
            .unwrap();
    }

    /// A push job pressed by `by` with its 2FA at `twofa_at`.
    async fn job(pool: &PgPool, gid: i64, by: i64, twofa_at: i64) -> i64 {
        let p = json!({"by": by.to_string(), "twofa_at": twofa_at});
        crate::jobs::enqueue(pool, gid, KIND, p, 4_000_000_000)
            .await
            .unwrap()
    }

    async fn live(pool: &PgPool, gid: i64) -> Draft {
        let v: Value = sqlx::query_scalar("SELECT draft FROM channel_drafts WHERE guild_id = $1")
            .bind(gid)
            .fetch_one(pool)
            .await
            .unwrap();
        serde_json::from_value(v).unwrap()
    }

    #[tokio::test]
    async fn a_queued_push_takes_the_draft_once_and_a_stop_is_not_undone() {
        let Some((pool, gid)) = setup(1).await else {
            return;
        };
        let mut d = Draft::default();
        d.items.insert(
            "new-0".into(),
            item(|i| {
                i.kind = Some(0);
                i.name = Some("a".into())
            }),
        );
        draft(&pool, gid, &d).await;
        // A cancelled job takes nothing.
        assert!(take(&pool, gid, -1).await.unwrap().is_none());
        assert!(!pushing(&pool, gid).await.unwrap());
        let j9 = job(&pool, gid, 5, 1_000).await;
        let p = take(&pool, gid, j9).await.unwrap().unwrap();
        assert_eq!((&p.payload["by"], p.mine), (&json!("5"), true));
        let s = sending(&pool, gid).await.unwrap().unwrap();
        assert_eq!((s.sent.clone(), s.by, s.twofa_at), (d.clone(), 5, 1_000));
        // An edit after the press goes to the live draft only.
        update(&pool, gid, |_, live| {
            live.items
                .insert("7".into(), item(|i| i.name = Some("x".into())));
            true
        })
        .await
        .unwrap();
        // The made channel takes its id in both copies.
        assert!(swap(&pool, gid, "new-0", "600").await.unwrap());
        let s = sending(&pool, gid).await.unwrap().unwrap();
        assert!(s.sent.items.contains_key("600") && s.sent.next == 1);
        assert!(live(&pool, gid).await.items.contains_key("600"));
        // Done: what was sent leaves the live draft, the later edit stays.
        end(&pool, gid, true, json!({"phase": "done"}))
            .await
            .unwrap();
        assert!(sending(&pool, gid).await.unwrap().is_none());
        assert_eq!(
            live(&pool, gid).await.items.keys().collect::<Vec<_>>(),
            ["7"]
        );
        // A second look of the same job takes nothing again (a Stop stays a Stop).
        assert!(take(&pool, gid, j9).await.unwrap().is_some());
        assert!(!pushing(&pool, gid).await.unwrap());
        // The next job takes the rest.
        let j10 = job(&pool, gid, 6, 2_000).await;
        take(&pool, gid, j10).await.unwrap();
        assert!(pushing(&pool, gid).await.unwrap());
        // Stopped: nothing is sent, every change stays.
        end(&pool, gid, false, json!({"phase": "stopped"}))
            .await
            .unwrap();
        assert!(!swap(&pool, gid, "x", "1").await.unwrap());
        assert_eq!(
            live(&pool, gid).await.items.keys().collect::<Vec<_>>(),
            ["7"]
        );
        // A step that ended starts the job's failed tries again from none.
        sqlx::query("UPDATE scheduled_jobs SET attempts = 3 WHERE id = $1")
            .bind(j10)
            .execute(&pool)
            .await
            .unwrap();
        progressed(&pool, j10).await.unwrap();
        let tries: i32 = sqlx::query_scalar("SELECT attempts FROM scheduled_jobs WHERE id = $1")
            .bind(j10)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(tries, 0);
        // A late write of the bot after a Stop does not hide it.
        set_state(&pool, gid, json!({"phase": "paused"}))
            .await
            .unwrap();
        let phase: Option<String> = sqlx::query_scalar(
            "SELECT push_state->>'phase' FROM channel_drafts WHERE guild_id = $1",
        )
        .bind(gid)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(phase.as_deref(), Some("stopped"));
    }

    #[tokio::test]
    async fn a_push_without_its_job_ends_with_its_changes_kept() {
        let Some((pool, gid)) = setup(2).await else {
            return;
        };
        let mut d = Draft::default();
        d.items
            .insert("7".into(), item(|i| i.name = Some("x".into())));
        draft(&pool, gid, &d).await;
        let j = job(&pool, gid, 5, 1_000).await;
        take(&pool, gid, j).await.unwrap();
        assert!(pushing(&pool, gid).await.unwrap());
        sqlx::query("DELETE FROM scheduled_jobs WHERE guild_id = $1")
            .bind(gid)
            .execute(&pool)
            .await
            .unwrap();
        end_lost(&pool).await.unwrap();
        assert!(!pushing(&pool, gid).await.unwrap());
        assert_eq!(live(&pool, gid).await, d);
    }

    #[tokio::test]
    async fn a_channel_made_during_a_stop_keeps_its_id() {
        let Some((pool, gid)) = setup(3).await else {
            return;
        };
        let mut d = Draft::default();
        d.items.insert(
            "new-0".into(),
            item(|i| {
                i.kind = Some(0);
                i.name = Some("a".into())
            }),
        );
        draft(&pool, gid, &d).await;
        let j = job(&pool, gid, 5, 1_000).await;
        take(&pool, gid, j).await.unwrap();
        end(&pool, gid, false, json!({"phase": "stopped"}))
            .await
            .unwrap();
        // Discord answered after the Stop: the live draft still takes the id.
        assert!(!swap(&pool, gid, "new-0", "600").await.unwrap());
        let l = live(&pool, gid).await;
        assert!(l.items.contains_key("600") && l.next == 1, "{l:?}");
    }
}

#[test]
fn the_role_order_uses_discords_own_positions() {
    let made = HashMap::from([("new-1".to_string(), "40".to_string())]);
    // Sorted, with roles 30 and 20 of other bots that the draft does not name.
    let raw = HashMap::from([(1, 0), (90, 9), (10, 5), (20, 4), (30, 2), (40, 1)]);
    let want = ["new-1".to_string(), "10".into(), "30".into()];
    let r = role_order(1, &want, &made, &raw, &[90]).unwrap();
    assert_eq!((r.method, r.path.as_str()), ("PATCH", "guilds/1/roles"));
    // Lowest first, each on a place of its own.
    assert_eq!(
        r.body.unwrap(),
        json!([{"id": "30", "position": 1}, {"id": "20", "position": 2},
               {"id": "10", "position": 3}, {"id": "40", "position": 4}])
    );
    let now = ["10".to_string(), "20".into()];
    assert_eq!(role_order(1, &now, &made, &raw, &[90]), None);
    // Never sorted: every role shares position 1, so Brim's own role 5 is in the list too.
    let new = HashMap::from([(1, 0), (5, 1), (10, 1), (40, 1)]);
    let r = role_order(1, &want, &made, &new, &[5]).unwrap();
    assert_eq!(
        r.body.unwrap(),
        json!([{"id": "10", "position": 1}, {"id": "40", "position": 2}, {"id": "5", "position": 3}])
    );
}

#[test]
fn a_position_list_changes_one_category() {
    let to = |id: u64, parent: Option<&str>| Move {
        id,
        position: id as i64,
        parent: parent.map(|p| Some(p.into())),
    };
    let steps = place_steps(vec![
        to(10, Some("2")),
        to(11, None),
        to(12, Some("2")),
        to(13, Some("3")),
    ]);
    let lists: Vec<&Vec<Move>> = steps
        .iter()
        .map(|s| match s {
            Step::Positions(m) => m,
            _ => panic!("{s:?}"),
        })
        .collect();
    assert_eq!(lists.len(), 3);
    for l in &lists {
        assert_eq!(l.iter().filter(|m| m.parent.is_some()).count(), 1, "{l:?}");
    }
    assert_eq!(lists[2].len(), 4, "the last list holds every place");
    assert!(
        outline(&steps, &[]).contains(" 4 move(s)"),
        "{}",
        outline(&steps, &[])
    );
}
