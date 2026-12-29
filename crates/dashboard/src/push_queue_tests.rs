use super::*;
use brim_core::push::channels::Item;
use sqlx::PgPool;

async fn setup(offset: i64) -> Option<(PgPool, i64)> {
    let url = brim_core::db::test_url().ok()?;
    let db = brim_core::db::connect(&url).await.unwrap();
    let g = 9_800_000_000 + std::process::id() as i64 * 10 + offset;
    for sql in [
        "DELETE FROM channel_drafts WHERE guild_id = $1",
        "DELETE FROM scheduled_jobs WHERE guild_id = $1",
        "DELETE FROM dash_session WHERE step_up_guild = $1",
    ] {
        sqlx::query(sql).bind(g).execute(&db).await.unwrap();
    }
    Some((db, g))
}

fn draft(keys: &[&str]) -> Draft {
    let mut d = Draft::default();
    for k in keys {
        let it = Item {
            name: Some(format!("n{k}")),
            ..Default::default()
        };
        d.items.insert(k.to_string(), it);
    }
    d
}

async fn store(db: &PgPool, g: i64, d: &Draft) {
    sqlx::query(
        "INSERT INTO channel_drafts (guild_id, draft, updated_by) VALUES ($1, $2, 1)
         ON CONFLICT (guild_id) DO UPDATE SET draft = $2",
    )
    .bind(g)
    .bind(sqlx::types::Json(d))
    .execute(db)
    .await
    .unwrap();
}

async fn jobs(db: &PgPool, g: i64) -> Vec<Value> {
    sqlx::query_scalar("SELECT payload FROM scheduled_jobs WHERE guild_id = $1 ORDER BY id")
        .bind(g)
        .fetch_all(db)
        .await
        .unwrap()
}

/// A session of `user` whose 2FA step-up for `g` was `ago` seconds ago.
async fn stepped_up(db: &PgPool, g: i64, user: i64, ago: i64) {
    sqlx::query(
        "INSERT INTO dash_session (id, user_id, username, access_token, csrf, expires_at, step_up_until, step_up_guild)
         VALUES ($1, $2, 'u', '', '', now() + interval '1 day', now() + make_interval(secs => $3), $4)",
    )
    .bind(format!("t{g}-{user}"))
    .bind(user)
    .bind((crate::auth::STEP_UP_MINUTES * 60 - ago) as f64)
    .bind(g)
    .execute(db)
    .await
    .unwrap();
}

async fn press_as(db: &PgPool, g: i64, user: i64, twofa: i64, live: &Draft) -> Pressed {
    let mut tx = db.begin().await.unwrap();
    let r = press(&mut tx, g, user, twofa, live).await.unwrap();
    tx.commit().await.unwrap();
    r
}

async fn edit_as(db: &PgPool, g: i64, user: i64, live: &Draft) -> Option<&'static str> {
    store(db, g, live).await;
    let mut tx = db.begin().await.unwrap();
    let r = edited(&mut tx, g, user, live).await.unwrap();
    tx.commit().await.unwrap();
    r
}

#[tokio::test]
async fn presses_merge_into_one_waiting_push_and_a_press_that_adds_nothing_does_nothing() {
    let Some((db, g)) = setup(1).await else {
        return;
    };
    let d = draft(&["1"]);
    // An Extra Owner edits, the Owner presses: both are checked when it starts.
    assert_eq!(edit_as(&db, g, 7, &d).await, None);
    assert!(
        jobs(&db, g).await.is_empty(),
        "an edit alone queues nothing"
    );
    assert_eq!(press_as(&db, g, 5, 1_000, &d).await, Pressed::Pushing);
    assert_eq!(
        jobs(&db, g).await,
        [json!({"by": "5", "also": ["7"], "twofa_at": 1_000})]
    );
    // The same press again adds nothing.
    assert_eq!(press_as(&db, g, 5, 1_000, &d).await, Pressed::Nothing);
    // Another presser joins the waiting push: one job, their 2FA covers what they saw.
    assert_eq!(press_as(&db, g, 6, 2_000, &d).await, Pressed::Joined);
    assert_eq!(
        jobs(&db, g).await,
        [json!({"by": "6", "also": ["5", "7"], "twofa_at": 2_000})]
    );
    // An edit while it waits joins it, with the editor's 2FA (none on record: 0, so the push
    // asks for 2FA when it starts).
    let d2 = draft(&["1", "2"]);
    edit_as(&db, g, 8, &d2).await;
    assert_eq!(
        jobs(&db, g).await,
        [json!({"by": "6", "also": ["5", "7", "8"], "twofa_at": 0})]
    );
    let page = page(&db, g, &d2).await.unwrap();
    assert_eq!(page["waiting"]["by"], json!(["6", "5", "7", "8"]));
    assert_eq!(
        (page["running"].as_bool(), page["queued"].as_u64()),
        (Some(false), Some(2))
    );
    // Cancel: the push goes, the changes stay.
    let mut tx = db.begin().await.unwrap();
    assert!(cancel(&mut tx, g).await.unwrap());
    tx.commit().await.unwrap();
    assert!(jobs(&db, g).await.is_empty());
    // A waiting push left with no change goes by itself.
    press_as(&db, g, 5, 1_000, &d2).await;
    edit_as(&db, g, 5, &Draft::default()).await;
    assert!(jobs(&db, g).await.is_empty());
}

#[tokio::test]
async fn an_edit_during_a_push_queues_the_next_only_with_fresh_2fa_and_stop_ends_both() {
    let Some((db, g)) = setup(2).await else {
        return;
    };
    let d = draft(&["1"]);
    store(&db, g, &d).await;
    press_as(&db, g, 5, chrono::Utc::now().timestamp(), &d).await;
    let job: i64 = sqlx::query_scalar("SELECT id FROM scheduled_jobs WHERE guild_id = $1")
        .bind(g)
        .fetch_one(&db)
        .await
        .unwrap();
    // The bot starts it.
    assert!(run::take(&db, g, job).await.unwrap().unwrap().mine);
    // Nothing new: a press does nothing.
    assert_eq!(press_as(&db, g, 5, 1, &d).await, Pressed::Nothing);
    // An edit by someone with no 2FA in the last hour stays a change for Push.
    let d2 = draft(&["1", "2"]);
    assert_eq!(edit_as(&db, g, 7, &d2).await, None);
    assert_eq!(jobs(&db, g).await.len(), 1);
    // With a fresh 2FA it becomes the next push, which holds every editor since the press.
    stepped_up(&db, g, 7, 60).await;
    stepped_up(&db, g, 8, 120).await;
    let d3 = draft(&["1", "2", "3"]);
    assert!(edit_as(&db, g, 8, &d3).await.is_some());
    let all = jobs(&db, g).await;
    assert_eq!(all.len(), 2);
    assert_eq!(
        (&all[1]["by"], &all[1]["also"]),
        (&json!("8"), &json!(["7"]))
    );
    let t = all[1]["twofa_at"].as_i64().unwrap();
    let now = chrono::Utc::now().timestamp();
    assert!((now - 125..=now - 115).contains(&t), "the oldest 2FA: {t}");
    let p = page(&db, g, &d3).await.unwrap();
    assert_eq!(
        (p["running"].as_bool(), p["queued"].as_u64()),
        (Some(true), Some(2))
    );
    assert_eq!(p["sending"]["items"], json!(["1"]));
    // The running push is held for later and the next one is claimed meanwhile: it is not its
    // push, so it waits and takes nothing.
    let next: i64 = sqlx::query_scalar("SELECT max(id) FROM scheduled_jobs WHERE guild_id = $1")
        .bind(g)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(!run::take(&db, g, next).await.unwrap().unwrap().mine);
    assert_eq!(run::sending(&db, g).await.unwrap().unwrap().sent, d);
    // Stop: nothing more goes out, the next push goes too, every change stays.
    let mut tx = db.begin().await.unwrap();
    assert!(stop(&mut tx, g, "Alex").await.unwrap());
    tx.commit().await.unwrap();
    assert!(!run::pushing(&db, g).await.unwrap());
    assert!(
        jobs(&db, g).await.is_empty(),
        "the stopped job and the next one go"
    );
    assert!(run::take(&db, g, job).await.unwrap().is_none());
    assert!(!run::pushing(&db, g).await.unwrap(), "a stop stays a stop");
    let p = page(&db, g, &d3).await.unwrap();
    assert_eq!(
        (&p["phase"], &p["why"]),
        (&json!("stopped"), &json!("stopped by Alex"))
    );
}

#[tokio::test]
async fn a_press_holds_only_the_people_who_edited_since_the_last_press() {
    let Some((db, g)) = setup(3).await else {
        return;
    };
    let d = draft(&["1"]);
    store(&db, g, &d).await;
    // 7 edited, then 5 pressed: that press sent 7's change, who has left since.
    sqlx::query(
        "UPDATE channel_drafts SET push_state = jsonb_build_object(
           'editors', jsonb_build_object('7', 100, '8', 300), 'pressed_at', 200::bigint)
         WHERE guild_id = $1",
    )
    .bind(g)
    .execute(&db)
    .await
    .unwrap();
    press_as(&db, g, 5, chrono::Utc::now().timestamp(), &d).await;
    assert_eq!(jobs(&db, g).await[0]["also"], json!(["8"]));
}

/// The Save of Edit in Discord names its saver; an Owner who joins the waiting push keeps that
/// mark, so the bot still lets the saver through below Owner, and what a Discard makes again.
#[tokio::test]
async fn a_press_that_joins_the_save_of_edit_in_discord_keeps_its_saver() {
    let Some((db, g)) = setup(9).await else {
        return;
    };
    let d = draft(&["1"]);
    store(&db, g, &d).await;
    press_as(&db, g, 5, 1_000, &d).await;
    sqlx::query(r#"UPDATE scheduled_jobs SET payload = payload || '{"discord_edit": "5", "remade": {"1": "new-0"}}' WHERE guild_id = $1"#)
        .bind(g)
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(press_as(&db, g, 6, 2_000, &d).await, Pressed::Joined);
    assert_eq!(
        jobs(&db, g).await,
        [
            json!({"by": "6", "also": ["5"], "twofa_at": 2_000, "discord_edit": "5",
            "remade": {"1": "new-0"}})
        ]
    );
    edit_as(&db, g, 8, &draft(&["1", "2"])).await;
    assert_eq!(jobs(&db, g).await[0]["discord_edit"], json!("5"));
}
