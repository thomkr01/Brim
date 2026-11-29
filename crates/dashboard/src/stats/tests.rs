use super::*;
use std::time::{Duration as Wait, Instant};

fn d(y: i32, m: u32, day: u32) -> NaiveDate {
    NaiveDate::from_ymd_opt(y, m, day).unwrap()
}

#[test]
fn the_bars_of_each_range() {
    let today = d(2026, 11, 29);
    for (r, owner, want) in [
        ("24h", false, (Step::Hour, 24)),
        ("7d", false, (Step::Hour, 168)),
        ("7d", true, (Step::Day, 7)),
        ("30d", true, (Step::Day, 30)),
        ("365d", false, (Step::Week, 52)),
        ("all", false, (Step::Month, 1)),
    ] {
        assert_eq!(plan(r, owner, None, today).unwrap(), want, "{r}");
    }
    // All: from the month of the first count to this month.
    assert_eq!(
        plan("all", false, Some(d(2025, 12, 31)), today).unwrap(),
        (Step::Month, 12)
    );
    assert!(plan("2d", false, None, today).is_err());
}

#[test]
fn a_day_falls_in_one_bar_and_the_last_bar_holds_today() {
    let today = d(2026, 11, 29);
    assert_eq!(day_bar(Step::Day, 30, today, today), Some(29));
    assert_eq!(day_bar(Step::Day, 30, today, d(2026, 10, 31)), Some(0));
    assert_eq!(day_bar(Step::Day, 30, today, d(2026, 10, 30)), None);
    // A day in the future is in no bar.
    assert_eq!(day_bar(Step::Day, 30, today, d(2026, 11, 30)), None);
    // Weeks end today: the first bar starts 364 days back.
    assert_eq!(first_day(Step::Week, 52, today), d(2025, 12, 1));
    assert_eq!(day_bar(Step::Week, 52, today, d(2025, 12, 1)), Some(0));
    assert_eq!(day_bar(Step::Week, 52, today, d(2025, 11, 30)), None);
    assert_eq!(day_bar(Step::Week, 52, today, d(2026, 11, 22)), Some(50));
    // Months.
    assert_eq!(first_day(Step::Month, 12, today), d(2025, 12, 1));
    assert_eq!(day_bar(Step::Month, 12, today, d(2025, 12, 1)), Some(0));
    assert_eq!(day_bar(Step::Month, 12, today, d(2025, 11, 30)), None);
    assert_eq!(first_day(Step::Month, 1, d(2026, 1, 15)), d(2026, 1, 1));
    assert_eq!(first_day(Step::Month, 2, d(2026, 1, 15)), d(2025, 12, 1));
}

#[test]
fn counts_add_and_a_level_keeps_its_last_value() {
    let rows = vec![
        (0, "ban".into(), "staff".into(), 2),
        (2, "ban".into(), "staff".into(), 1),
        (2, "ban".into(), "automod".into(), 4),
        (0, "members_total".into(), "discord".into(), 10),
        (2, "members_total".into(), "discord".into(), 12),
    ];
    let v = build(Step::Day, 4, 0, rows);
    let ban = &v["kinds"]["ban"];
    assert_eq!(ban["total"], 7);
    assert_eq!(ban["series"], json!([2, 0, 5, 0]));
    assert_eq!(ban["features"], json!({"automod": 4, "staff": 3}));
    let m = &v["kinds"]["members_total"];
    // Bars with no value hold the one before; the total is the last value, not a sum.
    assert_eq!(m["series"], json!([10, 10, 12, 12]));
    assert_eq!(m["total"], 12);
    assert_eq!(m["gauge"], true);
}

fn memo(st: &AppState, path: String, v: serde_json::Value) {
    st.discord
        .memo
        .lock()
        .unwrap()
        .insert(path, (Instant::now() + Wait::from_secs(60), Some(v)));
}

/// Runs only on a scratch Postgres. Who sees a server's counts, and that the owner route is for
/// the bot owner only.
#[tokio::test]
async fn access_and_counts() {
    let Some((st, mut s, g)) = crate::api::g3_handler_tests::setup(20_400_000_000).await else {
        return;
    };
    let other = g + 1;
    // Rows of an earlier failed run.
    for x in [g, other] {
        brim_core::db::purge_guild(&st.db, x).await.unwrap();
    }
    brim_core::stats::record(
        &mut st.db.acquire().await.unwrap(),
        g,
        "ban",
        "zz_mine",
        3,
        Some(5),
    )
    .await
    .unwrap();
    brim_core::stats::record(
        &mut st.db.acquire().await.unwrap(),
        other,
        "ban",
        "zz_other",
        9,
        None,
    )
    .await
    .unwrap();
    let q = |r: &str| {
        Query(Q {
            range: Some(r.into()),
            guild: None,
            kind: None,
            feature: None,
        })
    };

    // The server's owner (user 7) sees its own counts only.
    let v = server(State(st.clone()), s.clone(), Path(g), q("24h"))
        .await
        .unwrap()
        .0;
    assert_eq!(v["kinds"]["ban"]["features"], json!({"zz_mine": 3}));
    assert_eq!(v["step"], "hour");
    assert_eq!(
        v["kinds"]["ban"]["series"]
            .as_array()
            .unwrap()
            .last()
            .unwrap(),
        3
    );
    let v = server(State(st.clone()), s.clone(), Path(g), q("all"))
        .await
        .unwrap()
        .0;
    assert_eq!(v["kinds"]["ban"]["total"], 3);
    // A kind split by its cause: each cause is a series, a level cannot be split.
    brim_core::stats::record(
        &mut st.db.acquire().await.unwrap(),
        g,
        "ban",
        "zz_two",
        2,
        None,
    )
    .await
    .unwrap();
    brim_core::stats::record(
        &mut st.db.acquire().await.unwrap(),
        g,
        "kick",
        "zz_mine",
        1,
        None,
    )
    .await
    .unwrap();
    for r in ["24h", "30d"] {
        let split = Query(Q {
            range: Some(r.into()),
            guild: None,
            kind: Some("ban".into()),
            feature: None,
        });
        let v = server(State(st.clone()), s.clone(), Path(g), split)
            .await
            .unwrap()
            .0;
        let names: Vec<_> = v["kinds"].as_object().unwrap().keys().cloned().collect();
        assert_eq!(names, ["zz_mine", "zz_two"], "{r}");
        assert_eq!(v["kinds"]["zz_two"]["total"], 2);
    }
    let level = Query(Q {
        range: None,
        guild: None,
        kind: Some("members_total".into()),
        feature: None,
    });
    assert!(server(State(st.clone()), s.clone(), Path(g), level)
        .await
        .is_err());
    let r = recent(State(st.clone()), s.clone(), Path(g))
        .await
        .unwrap()
        .0;
    // Newest first: the kick, then the two bans, the first one with its case.
    assert_eq!(r[0]["kind"], "kick");
    assert_eq!(r[2]["case_no"], 5);
    assert_eq!(r.as_array().unwrap().len(), 3);
    assert!(server(State(st.clone()), s.clone(), Path(g), q("5d"))
        .await
        .is_err());

    // Staff of server A asks for server B: refused (user 8 is no member of `other`).
    s.user_id = 8;
    memo(&st, format!("/guilds/{g}/members/8"), json!({"roles": []}));
    for (perms, ok) in [(vec![], false), (vec!["dashboard_view"], true)] {
        sqlx::query("delete from permits where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        sqlx::query("with p as (insert into permits (guild_id, name, rank, perms) values ($1, 'P', 1, $2) returning id)
                     insert into permit_members (permit_id, guild_id, user_id) select id, $1, 8 from p")
            .bind(g).bind(&perms).execute(&st.db).await.unwrap();
        let r = server(State(st.clone()), s.clone(), Path(g), q("30d")).await;
        assert_eq!(r.is_ok(), ok, "{perms:?}");
        let r = recent(State(st.clone()), s.clone(), Path(g)).await;
        assert_eq!(r.is_ok(), ok, "{perms:?}");
        let r = server(State(st.clone()), s.clone(), Path(other), q("30d")).await;
        assert!(r.is_err(), "another server: {perms:?}");
        assert!(recent(State(st.clone()), s.clone(), Path(other))
            .await
            .is_err());
    }

    // The owner route: the bot owner only.
    memo(
        &st,
        "/applications/@me".into(),
        json!({"owner": {"id": "7"}}),
    );
    assert!(owner(State(st.clone()), s.clone(), q("30d")).await.is_err());
    s.user_id = 7;
    let v = owner(State(st.clone()), s.clone(), q("30d"))
        .await
        .unwrap()
        .0;
    // Other servers' rows may be in it too: at least these.
    let f = &v["kinds"]["ban"]["features"];
    assert!(
        f["zz_mine"].as_i64() >= Some(3) && f["zz_other"].as_i64() >= Some(9),
        "{v}"
    );
    assert!(v["top"]["servers"].as_array().unwrap().len() <= 20);
    let v = owner(
        State(st.clone()),
        s.clone(),
        Query(Q {
            range: Some("24h".into()),
            guild: Some(other),
            kind: None,
            feature: None,
        }),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(v["kinds"]["ban"]["features"], json!({"zz_other": 9}));
    assert!(v.get("top").is_none());
    for r in ["24h", "all"] {
        let _ = owner(State(st.clone()), s.clone(), q(r)).await.unwrap();
    }
    brim_core::db::purge_guild(&st.db, g).await.unwrap();
    brim_core::db::purge_guild(&st.db, other).await.unwrap();
}

fn card(id: &str) -> serde_json::Value {
    json!({"id": id, "title": "Bans", "topic": "ban", "shown": "split", "graph": "pie", "range": "30d"})
}

#[test]
fn a_layout_has_the_right_shape_and_size() {
    let ok = |v: serde_json::Value| check_layout(&v).is_ok();
    assert!(ok(json!({})));
    assert!(ok(
        json!({"custom": [card("a")], "order": ["a", "all_actions"], "hidden": ["forms"]})
    ));
    let mut with_cause = card("b");
    with_cause["cause"] = json!("automod");
    assert!(ok(json!({"custom": [with_cause]})));
    // Not an object, an unknown field, a bad id, a repeated id.
    assert!(!ok(json!([])));
    assert!(!ok(json!({"extra": 1})));
    assert!(!ok(json!({"order": ["Bad Id"]})));
    assert!(!ok(json!({"hidden": [5]})));
    assert!(!ok(json!({"custom": [card("a"), card("a")]})));
    // A card field out of its list, a title that is empty or long, an extra card field.
    for (k, v) in [
        ("graph", json!("radar")),
        ("shown", json!("both")),
        ("range", json!("2d")),
        ("title", json!("  ")),
        ("title", json!("x".repeat(61))),
        ("topic", json!("Ban!")),
        ("cause", json!(5)),
        ("note", json!("hi")),
    ] {
        let mut c = card("a");
        c[k] = v;
        assert!(!ok(json!({"custom": [c]})), "{k}");
    }
    // At most 24 cards of the person's own, and a size cap.
    let many =
        |n: usize| json!({"custom": (0..n).map(|i| card(&format!("c{i}"))).collect::<Vec<_>>()});
    assert!(ok(many(24)));
    assert!(!ok(many(25)));
    let long = vec!["abcdefghij_abcdefghij_abcdefghij_abcdefg"; 100];
    assert!(ok(json!({"order": long})));
    assert!(!ok(json!({"order": long, "hidden": long})));
}

/// Runs only on a scratch Postgres. Who reads and who changes the layout, that a server never
/// reads another's, the purge, the batch and the cause filter.
#[tokio::test]
async fn layout_batch_and_cause_filter() {
    let Some((st, mut s, g)) = crate::api::g3_handler_tests::setup(20_400_100_000).await else {
        return;
    };
    let other = g + 1;
    for x in [g, other] {
        brim_core::db::purge_guild(&st.db, x).await.unwrap();
    }
    let rec = |guild: i64, kind: &'static str, f: &'static str, n: i64| {
        let st = st.clone();
        async move {
            brim_core::stats::record(&mut st.db.acquire().await.unwrap(), guild, kind, f, n, None)
                .await
                .unwrap();
        }
    };
    rec(g, "ban", "automod", 4).await;
    rec(g, "kick", "automod", 2).await;
    rec(g, "ban", "staff", 1).await;
    rec(other, "ban", "automod", 50).await;

    // The cause filter: one series per kind; with a kind too, one plain sum.
    let by = |kind: Option<&str>, feature: Option<&str>, r: &str| {
        Query(Q {
            range: Some(r.into()),
            guild: None,
            kind: kind.map(Into::into),
            feature: feature.map(Into::into),
        })
    };
    for r in ["24h", "30d"] {
        let v = server(
            State(st.clone()),
            s.clone(),
            Path(g),
            by(None, Some("automod"), r),
        )
        .await
        .unwrap()
        .0;
        let kinds: Vec<_> = v["kinds"].as_object().unwrap().keys().cloned().collect();
        assert_eq!(kinds, ["ban", "kick"], "{r}");
        assert_eq!(v["kinds"]["ban"]["total"], 4, "{r}");
        let v = server(
            State(st.clone()),
            s.clone(),
            Path(g),
            by(Some("ban"), Some("automod"), r),
        )
        .await
        .unwrap()
        .0;
        assert_eq!(v["kinds"]["automod"]["total"], 4, "{r}");
        assert_eq!(v["kinds"].as_object().unwrap().len(), 1, "{r}");
    }

    // The batch: one answer per card in order, a bad range is that card's error only, and `ever`
    // lists this server's kinds, not another's.
    let ask = |cards: serde_json::Value| {
        Json(serde_json::from_value::<Ask>(json!({"cards": cards})).unwrap())
    };
    let v = batch(
        State(st.clone()),
        s.clone(),
        Path(g),
        ask(json!([
            {"range": "30d", "feature": "automod"},
            {"range": "2d"},
            {"range": "all", "kind": "ban"},
        ])),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(v["cards"][0]["kinds"]["ban"]["total"], 4);
    assert!(v["cards"][1]["error"].is_string());
    assert_eq!(v["cards"][2]["kinds"]["automod"]["total"], 4);
    assert_eq!(v["ever"], json!(["ban", "kick"]));
    let too_many = ask(json!((0..=BATCH).map(|_| json!({})).collect::<Vec<_>>()));
    assert!(batch(State(st.clone()), s.clone(), Path(g), too_many)
        .await
        .is_err());

    // The layout: the server's owner changes it; nothing saved reads `{}`.
    let l = layout(State(st.clone()), s.clone(), Path(g))
        .await
        .unwrap()
        .0;
    assert_eq!(l, json!({}));
    let mine = json!({"custom": [card("a")], "hidden": ["forms"]});
    let _ = save_layout(State(st.clone()), s.clone(), Path(g), Json(mine.clone()))
        .await
        .unwrap();
    assert_eq!(
        layout(State(st.clone()), s.clone(), Path(g))
            .await
            .unwrap()
            .0,
        mine
    );
    // A bad layout is refused and the saved one stays.
    assert!(
        save_layout(State(st.clone()), s.clone(), Path(g), Json(json!({"x": 1})))
            .await
            .is_err()
    );
    assert_eq!(
        layout(State(st.clone()), s.clone(), Path(g))
            .await
            .unwrap()
            .0,
        mine
    );

    // Staff of this server: a Dashboard View permit reads but cannot change, an Edit permit too;
    // nobody reads or changes another server's layout.
    s.user_id = 8;
    memo(&st, format!("/guilds/{g}/members/8"), json!({"roles": []}));
    for perms in [
        vec!["dashboard_view"],
        vec!["dashboard_view", "dashboard_edit"],
    ] {
        sqlx::query("delete from permits where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        sqlx::query("with p as (insert into permits (guild_id, name, rank, perms) values ($1, 'P', 1, $2) returning id)
                     insert into permit_members (permit_id, guild_id, user_id) select id, $1, 8 from p")
            .bind(g).bind(&perms).execute(&st.db).await.unwrap();
        assert_eq!(
            layout(State(st.clone()), s.clone(), Path(g))
                .await
                .unwrap()
                .0,
            mine,
            "{perms:?}"
        );
        assert!(
            save_layout(State(st.clone()), s.clone(), Path(g), Json(json!({})))
                .await
                .is_err(),
            "{perms:?}"
        );
        assert!(
            reset_layout(State(st.clone()), s.clone(), Path(g))
                .await
                .is_err(),
            "{perms:?}"
        );
        assert!(
            layout(State(st.clone()), s.clone(), Path(other))
                .await
                .is_err(),
            "{perms:?}"
        );
        assert!(
            save_layout(State(st.clone()), s.clone(), Path(other), Json(json!({})))
                .await
                .is_err()
        );
        assert!(
            batch(State(st.clone()), s.clone(), Path(other), ask(json!([{}])))
                .await
                .is_err()
        );
        assert!(owner_layout(State(st.clone()), s.clone()).await.is_err());
    }
    sqlx::query("delete from permits where guild_id = $1")
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
    // No permit at all: nothing is read.
    assert!(layout(State(st.clone()), s.clone(), Path(g)).await.is_err());

    // Back to the server's owner: reset removes the row; the purge removes it too.
    s.user_id = 7;
    let _ = save_layout(State(st.clone()), s.clone(), Path(g), Json(mine.clone()))
        .await
        .unwrap();
    let _ = reset_layout(State(st.clone()), s.clone(), Path(g))
        .await
        .unwrap();
    assert_eq!(
        layout(State(st.clone()), s.clone(), Path(g))
            .await
            .unwrap()
            .0,
        json!({})
    );
    let _ = save_layout(State(st.clone()), s.clone(), Path(g), Json(mine.clone()))
        .await
        .unwrap();
    brim_core::db::purge_guild(&st.db, g).await.unwrap();
    let left: i64 = sqlx::query_scalar("select count(*) from stat_layout where guild_id = $1")
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
    assert_eq!(left, 0);

    // The bot owner's page (scope 0): the bot owner only.
    memo(
        &st,
        "/applications/@me".into(),
        json!({"owner": {"id": "7"}}),
    );
    let one = json!({"custom": [card("o")]});
    s.user_id = 9;
    assert!(
        owner_save_layout(State(st.clone()), s.clone(), Json(one.clone()))
            .await
            .is_err()
    );
    s.user_id = 7;
    let _ = owner_save_layout(State(st.clone()), s.clone(), Json(one.clone()))
        .await
        .unwrap();
    assert_eq!(
        owner_layout(State(st.clone()), s.clone()).await.unwrap().0,
        one
    );
    // The owner's batch: the bot owner only; all servers or one; a bad range is that card's error.
    let ask_all = |guild: Option<i64>, cards: serde_json::Value| {
        Json(serde_json::from_value::<OwnerAsk>(json!({"guild": guild, "cards": cards})).unwrap())
    };
    s.user_id = 9;
    assert!(
        owner_batch(State(st.clone()), s.clone(), ask_all(None, json!([{}])))
            .await
            .is_err()
    );
    s.user_id = 7;
    rec(g, "ban", "staff", 2).await;
    let v = owner_batch(
        State(st.clone()),
        s.clone(),
        ask_all(None, json!([{"range": "30d"}, {"range": "2d"}])),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(v["cards"].as_array().unwrap().len(), 2);
    assert!(v["cards"][0]["kinds"].is_object());
    assert!(v["cards"][1]["error"].is_string());
    assert!(v["top"]["servers"].is_array());
    let v = owner_batch(
        State(st.clone()),
        s.clone(),
        ask_all(Some(g), json!([{"range": "all", "kind": "ban"}])),
    )
    .await
    .unwrap()
    .0;
    assert_eq!(v["cards"][0]["kinds"]["staff"]["total"], 2);
    assert_eq!(v["ever"], json!(["ban"]));
    // One server's view has no "most active" list.
    assert!(v["top"].is_null());
    let too_many = ask_all(
        None,
        json!((0..=BATCH).map(|_| json!({})).collect::<Vec<_>>()),
    );
    assert!(owner_batch(State(st.clone()), s.clone(), too_many)
        .await
        .is_err());
    let _ = owner_reset_layout(State(st.clone()), s.clone())
        .await
        .unwrap();
    assert_eq!(
        owner_layout(State(st.clone()), s.clone()).await.unwrap().0,
        json!({})
    );
    brim_core::db::purge_guild(&st.db, other).await.unwrap();
}

/// The other copies (migration 4110): the verified ones add to this copy's totals, the other
/// ones are a view of their own and never mix in.
#[tokio::test]
async fn verified_and_other_copies_stay_apart() {
    let Some((st, _s, _g)) = crate::api::g3_handler_tests::setup(20_410_000_000).await else {
        return;
    };
    let day = Utc::now().date_naive() - Duration::days(2);
    let f = format!("zz_copy_{}", std::process::id());
    sqlx::query("delete from count_mirror where feature like 'zz_copy_%'")
        .execute(&st.db)
        .await
        .unwrap();
    for (grp, n) in [("verified", 4), ("other", 11)] {
        sqlx::query(
            "insert into count_mirror (grp, day, kind, feature, n, servers) values ($1, $2, 'ban', $3, $4, 1)",
        )
        .bind(grp)
        .bind(day)
        .bind(&f)
        .bind(n)
        .execute(&st.db)
        .await
        .unwrap();
    }
    let read = |other: bool| {
        let (st, f) = (st.clone(), f.clone());
        async move {
            let v = counts(&st, None, other, "30d", Pick::of(Some("ban"), None))
                .await
                .unwrap();
            v["kinds"][f.as_str()]["total"].as_i64()
        }
    };
    assert_eq!(read(false).await, Some(4));
    assert_eq!(read(true).await, Some(11));
    // One server's counts never hold another copy's numbers.
    let v = counts(&st, Some(20_410_000_000), true, "30d", Pick::default())
        .await
        .unwrap();
    assert!(!v.to_string().contains(&f));
    sqlx::query("delete from count_mirror where feature = $1")
        .bind(&f)
        .execute(&st.db)
        .await
        .unwrap();
}
