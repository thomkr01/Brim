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
    for (perms, ok) in [
        (vec!["dashboard_view"], false),
        (vec!["dashboard_view", "mod_stats"], true),
    ] {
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
