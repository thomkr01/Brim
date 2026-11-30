use super::*;

fn r(n: u64) -> Id<RoleMarker> {
    Id::new(n)
}

fn item(n: u64) -> Item {
    Item {
        role: r(n),
        label: String::new(),
        description: String::new(),
        emoji: String::new(),
    }
}

fn menu(style: Style, roles: &[u64]) -> Menu {
    Menu {
        style,
        items: roles.iter().map(|n| item(*n)).collect(),
        ..Menu::default()
    }
}

fn have(roles: &[u64]) -> HashSet<Id<RoleMarker>> {
    roles.iter().map(|n| r(*n)).collect()
}

fn ids(c: &[Id<RoleMarker>]) -> Vec<u64> {
    c.iter().map(|r| r.get()).collect()
}

#[test]
fn a_list_gives_the_ticked_and_takes_the_unticked() {
    let m = menu(Style::Button, &[1, 2, 3]);
    let c = plan(&m, &have(&[1, 9]), How::List(&[r(2), r(3)])).unwrap();
    assert_eq!((ids(&c.add), ids(&c.remove)), (vec![2, 3], vec![1]));
    // A role of another menu is never touched.
    assert!(!ids(&c.remove).contains(&9));
}

#[test]
fn a_list_with_nothing_changed_changes_nothing() {
    let m = menu(Style::Button, &[1, 2]);
    let c = plan(&m, &have(&[1]), How::List(&[r(1)])).unwrap();
    assert_eq!(c, Change::default());
}

#[test]
fn a_role_not_on_the_menu_is_ignored() {
    let m = menu(Style::Button, &[1]);
    let c = plan(&m, &have(&[]), How::List(&[r(5)])).unwrap();
    assert_eq!(c, Change::default());
    let c = plan(&m, &have(&[]), How::Add(r(5))).unwrap();
    assert_eq!(c, Change::default());
}

#[test]
fn one_keeps_the_newest_pick_and_takes_the_old() {
    let mut m = menu(Style::Button, &[1, 2, 3]);
    m.pick = Pick::One;
    let c = plan(&m, &have(&[1]), How::List(&[r(1), r(3)])).unwrap();
    assert_eq!((ids(&c.add), ids(&c.remove)), (vec![3], vec![1]));
    let c = plan(&m, &have(&[1]), How::Add(r(2))).unwrap();
    assert_eq!((ids(&c.add), ids(&c.remove)), (vec![2], vec![1]));
}

#[test]
fn one_with_two_held_by_an_older_menu_keeps_one() {
    let mut m = menu(Style::Button, &[1, 2, 3]);
    m.pick = Pick::One;
    let c = plan(&m, &have(&[1, 2]), How::List(&[r(1), r(2)])).unwrap();
    assert_eq!((ids(&c.add), ids(&c.remove)), (vec![], vec![2]));
}

#[test]
fn a_drop_down_switches_each_pick() {
    let m = menu(Style::Menu, &[1, 2, 3]);
    let c = plan(&m, &have(&[1]), How::Toggle(&[r(1), r(2)])).unwrap();
    assert_eq!((ids(&c.add), ids(&c.remove)), (vec![2], vec![1]));
}

#[test]
fn a_reaction_gives_and_its_removal_takes() {
    let m = menu(Style::Reaction, &[1, 2]);
    let c = plan(&m, &have(&[]), How::Add(r(2))).unwrap();
    assert_eq!(ids(&c.add), vec![2]);
    let c = plan(&m, &have(&[2]), How::Remove(r(2))).unwrap();
    assert_eq!(ids(&c.remove), vec![2]);
}

#[test]
fn the_number_limit_refuses_more_but_never_taking() {
    let mut m = menu(Style::Button, &[1, 2, 3]);
    m.max = 2;
    assert_eq!(plan(&m, &have(&[1, 2]), How::Add(r(3))), Err(Limit(2)));
    assert_eq!(
        plan(&m, &have(&[]), How::List(&[r(1), r(2), r(3)])),
        Err(Limit(2))
    );
    // At the limit, swapping one for another is fine.
    let c = plan(&m, &have(&[1, 2]), How::List(&[r(1), r(3)])).unwrap();
    assert_eq!((ids(&c.add), ids(&c.remove)), (vec![3], vec![2]));
    // Over the limit (the owner lowered it): taking works.
    let c = plan(&m, &have(&[1, 2, 3]), How::List(&[r(1)])).unwrap();
    assert_eq!(ids(&c.remove), vec![2, 3]);
}

#[test]
fn add_only_never_takes_and_remove_only_never_gives() {
    let mut m = menu(Style::Button, &[1, 2]);
    m.mode = Mode::Add;
    let c = plan(&m, &have(&[1]), How::List(&[r(2)])).unwrap();
    assert_eq!((ids(&c.add), ids(&c.remove)), (vec![2], vec![]));
    m.mode = Mode::Remove;
    let c = plan(&m, &have(&[1]), How::List(&[r(2)])).unwrap();
    assert_eq!((ids(&c.add), ids(&c.remove)), (vec![], vec![1]));
}

#[test]
fn most_is_what_the_list_may_tick() {
    let mut m = menu(Style::Button, &[1, 2, 3]);
    assert_eq!(m.most(), 3);
    m.max = 2;
    assert_eq!(m.most(), 2);
    m.pick = Pick::One;
    assert_eq!(m.most(), 1);
}

#[test]
fn the_checks_follow_discord_limits() {
    let ok = menu(Style::Button, &[1, 2]);
    assert_eq!(check(std::slice::from_ref(&ok)), Ok(()));
    assert!(check(&[]).is_err());
    assert!(check(&vec![ok.clone(); 6]).is_err());
    let big = menu(Style::Button, &(1..=26).collect::<Vec<_>>());
    assert!(check(&[big]).is_err());
    assert!(check(&[menu(Style::Button, &[1, 1])]).is_err());
    // A reaction menu has an emoji for each role, no two the same, 20 at most, and is alone.
    let mut rx = menu(Style::Reaction, &[1, 2]);
    assert!(check(&[rx.clone()]).is_err());
    rx.items[0].emoji = "🔔".into();
    rx.items[1].emoji = "🔔".into();
    assert!(check(&[rx.clone()]).is_err());
    rx.items[1].emoji = "🎮".into();
    assert_eq!(check(&[rx.clone()]), Ok(()));
    assert!(check(&[rx, ok.clone()]).is_err());
    let mut many = menu(Style::Reaction, &(1..=21).collect::<Vec<_>>());
    for (n, i) in many.items.iter_mut().enumerate() {
        i.emoji = format!("<:e{n}:{}>", n + 100);
    }
    assert!(check(&[many]).is_err());
    let mut one = ok.clone();
    one.pick = Pick::One;
    one.mode = Mode::Add;
    assert!(check(&[one]).is_err());
    let mut lim = ok;
    lim.max = 3;
    assert!(check(&[lim]).is_err());
}

#[test]
fn a_role_the_settings_tie_is_refused() {
    let f = Facts {
        managed: false,
        rank: 1,
        perms: 0,
        channel: false,
    };
    let mut tied = Tied::default();
    tied.0.insert(5, Why::Verification);
    let d = 1u64 << 3;
    let no = |role: u64, f: Option<&Facts>| refusal(100, role, f, 10, &tied, d);
    assert_eq!(no(4, Some(&f)), None);
    assert_eq!(no(5, Some(&f)), Some(Why::Verification));
    assert_eq!(no(4, None), Some(Why::Gone));
    assert_eq!(no(100, Some(&f)), Some(Why::Everyone));
    assert_eq!(
        no(4, Some(&Facts { managed: true, ..f })),
        Some(Why::Managed)
    );
    assert_eq!(no(4, Some(&Facts { rank: 10, ..f })), Some(Why::Above));
    assert_eq!(no(4, Some(&Facts { perms: d, ..f })), Some(Why::Dangerous));
    assert_eq!(
        no(4, Some(&Facts { channel: true, ..f })),
        Some(Why::Channel)
    );
}

#[test]
fn the_roles_variable_lists_mention_emoji_and_description() {
    let mut m = menu(Style::Button, &[1, 2]);
    m.items[0].description = "Game news".into();
    m.items[1].emoji = "🎮".into();
    assert_eq!(roles_text(&[m]), "<@&1> Game news\n🎮 <@&2>");
}

async fn pool(offset: i64) -> Option<(PgPool, i64)> {
    let url = crate::db::test_url().ok()?;
    let pool = crate::db::connect(&url).await.unwrap();
    let gid = 7_400_000_000 + std::process::id() as i64 * 10 + offset;
    for q in [
        "DELETE FROM reaction_posts WHERE guild_id = $1",
        "DELETE FROM rr_dropped_roles WHERE guild_id = $1",
        "DELETE FROM rr_made_roles WHERE guild_id = $1",
    ] {
        sqlx::query(q).bind(gid).execute(&pool).await.unwrap();
    }
    Some((pool, gid))
}

#[tokio::test]
async fn a_post_saves_and_a_dropped_role_is_remembered() {
    let Some((pool, gid)) = pool(0).await else {
        return;
    };
    let two = [menu(Style::Button, &[1, 2])];
    let id = save(&pool, gid, None, "Colours", None, &two)
        .await
        .unwrap()
        .unwrap();
    assert!(save(&pool, gid, None, " ", None, &two)
        .await
        .unwrap()
        .is_err());
    // Taking role 2 off the post remembers it; role 1 stays.
    let one = [menu(Style::Button, &[1])];
    save(&pool, gid, Some(id), "Colours", None, &one)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(dropped(&pool, gid).await.unwrap(), vec![2]);
    // It comes back on a menu: no longer left over.
    save(&pool, gid, Some(id), "Colours", None, &two)
        .await
        .unwrap()
        .unwrap();
    assert!(dropped(&pool, gid).await.unwrap().is_empty());
    // A role on a second post is not dropped when the first one loses it.
    let b = save(
        &pool,
        gid,
        None,
        "Pings",
        None,
        &[menu(Style::Button, &[2])],
    )
    .await
    .unwrap()
    .unwrap();
    save(&pool, gid, Some(id), "Colours", None, &one)
        .await
        .unwrap()
        .unwrap();
    assert!(dropped(&pool, gid).await.unwrap().is_empty());
    assert!(delete(&pool, gid, b).await.unwrap());
    assert_eq!(dropped(&pool, gid).await.unwrap(), vec![2]);
    assert!(!delete(&pool, gid, b).await.unwrap());
    // The message of the post finds it, and another server does not.
    record_post(&pool, gid, id, 5, 77).await.unwrap();
    assert!(at_message(&pool, gid, 77).await.unwrap().is_some());
    assert!(at_message(&pool, gid + 1, 77).await.unwrap().is_none());
    mark_gone(&pool, gid, &[77]).await.unwrap();
    assert!(at_message(&pool, gid, 77).await.unwrap().is_none());
    delete(&pool, gid, id).await.unwrap();
}

#[tokio::test]
async fn the_post_limit_holds() {
    let Some((pool, gid)) = pool(1).await else {
        return;
    };
    let m = [menu(Style::Button, &[1])];
    for n in 0..MAX_POSTS {
        save(&pool, gid, None, &format!("p{n}"), None, &m)
            .await
            .unwrap()
            .unwrap();
    }
    assert!(save(&pool, gid, None, "more", None, &m)
        .await
        .unwrap()
        .is_err());
    sqlx::query("DELETE FROM reaction_posts WHERE guild_id = $1")
        .bind(gid)
        .execute(&pool)
        .await
        .unwrap();
}

#[tokio::test]
async fn taking_a_role_off_every_post_changes_the_posts_that_held_it() {
    let Some((pool, gid)) = pool(2).await else {
        return;
    };
    let a = save(&pool, gid, None, "a", None, &[menu(Style::Button, &[1, 2])])
        .await
        .unwrap()
        .unwrap();
    save(&pool, gid, None, "b", None, &[menu(Style::Button, &[3])])
        .await
        .unwrap()
        .unwrap();
    let changed = take_off(&pool, gid, 2).await.unwrap();
    assert_eq!(changed.len(), 1);
    assert_eq!(changed[0].id, a);
    assert_eq!(
        offered(&pool, gid).await.unwrap(),
        [1, 3].into_iter().collect()
    );
    assert_eq!(dropped(&pool, gid).await.unwrap(), vec![2]);
    sqlx::query("DELETE FROM reaction_posts WHERE guild_id = $1")
        .bind(gid)
        .execute(&pool)
        .await
        .unwrap();
}

#[test]
fn the_post_has_a_row_for_each_button_and_drop_down() {
    let mut a = menu(Style::Button, &[1, 2]);
    a.label = "Colours".into();
    let b = menu(Style::Menu, &[3]);
    let m = post_message(None, &[a, b]);
    let rows = m["components"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0]["components"][0]["custom_id"], "rr:o:0");
    assert_eq!(rows[0]["components"][0]["label"], "Colours");
    assert_eq!(rows[1]["components"][0]["custom_id"], "rr:m:1");
    assert_eq!(rows[1]["components"][0]["options"][0]["value"], "3");
    // Role mentions in the text never ping.
    assert_eq!(m["allowed_mentions"]["parse"], serde_json::json!([]));
    // The default text lists the roles.
    assert!(m["embeds"][0]["description"]
        .as_str()
        .unwrap()
        .contains("<@&1>"));
}

#[test]
fn a_reaction_post_has_no_rows_and_the_list_ticks_what_is_held() {
    let mut rx = menu(Style::Reaction, &[1]);
    rx.items[0].emoji = "🔔".into();
    assert!(post_message(None, &[rx])
        .get("components")
        .unwrap()
        .as_array()
        .unwrap()
        .is_empty());
    let mut m = menu(Style::Button, &[1, 2, 3]);
    m.pick = Pick::One;
    let row = list_row(&m, 0, 77, &have(&[2]));
    let s = &row["components"][0];
    assert_eq!(s["custom_id"], "rr:l:77:0");
    assert_eq!(s["max_values"], 1);
    assert_eq!(s["options"][1]["default"], true);
    assert_eq!(s["options"][0]["default"], false);
}

#[tokio::test]
async fn forgetting_picks_clears_one_role_or_the_whole_post() {
    let Some((pool, gid)) = pool(3).await else {
        return;
    };
    let id = save(&pool, gid, None, "p", None, &[menu(Style::Button, &[1, 2])])
        .await
        .unwrap()
        .unwrap();
    for role in [1, 2] {
        pick(&pool, id, gid, 7, role).await.unwrap();
    }
    forget_picks(&pool, id, Some(1)).await.unwrap();
    assert!(picked(&pool, id, 1).await.unwrap().is_empty());
    assert_eq!(picked(&pool, id, 2).await.unwrap().len(), 1);
    forget_picks(&pool, id, None).await.unwrap();
    assert!(picked(&pool, id, 2).await.unwrap().is_empty());
    sqlx::query("DELETE FROM reaction_posts WHERE guild_id = $1")
        .bind(gid)
        .execute(&pool)
        .await
        .unwrap();
}
