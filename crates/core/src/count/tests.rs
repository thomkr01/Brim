use super::*;

async fn pool() -> Option<PgPool> {
    let url = crate::db::test_url().ok()?;
    Some(crate::db::connect(&url).await.unwrap())
}

fn row(d: &str, k: &str, n: i64) -> Row {
    (d.parse().unwrap(), k.into(), "staff".into(), n, 1)
}

#[test]
fn pages_never_split_a_day() {
    let day = |d: &str, n: usize| (d.parse().unwrap(), vec![row(d, "ban", 1); n]);
    let p = pages(vec![
        day("2026-03-01", 1500),
        day("2026-03-02", 600),
        day("2026-03-03", 1),
    ]);
    assert_eq!(p.iter().map(|p| p.len()).collect::<Vec<_>>(), [1, 2]);
    assert!(p
        .iter()
        .all(|p| p.iter().map(|d| d.1.len()).sum::<usize>() <= PAGE_ROWS));
}

#[test]
fn the_body_holds_numbers_only() {
    let p = vec![(
        "2026-03-01".parse().unwrap(),
        vec![row("2026-03-01", "ban", 3)],
    )];
    assert_eq!(
        body("v1.2.3", &p),
        r#"{"rows":[["2026-03-01","ban","staff",3,1]],"version":"v1.2.3"}"#
    );
}

#[test]
fn the_signature_matches_the_worker() {
    // The same value as `hmac("k", "id\nbody")` in tools/count-worker/worker.js (Node's crypto).
    assert_eq!(
        sign("k", "id", "body"),
        "026191eff326c3e391d0e3e6da140fae1e5ea2e66da59a91992c0bc2615409aa"
    );
}

#[tokio::test]
async fn the_install_is_made_once_and_only_changed_days_are_sent() {
    let Some(pool) = pool().await else { return };
    let (id, secret) = install(&pool).await.unwrap();
    assert_eq!((id.len(), secret.len()), (32, 64));
    assert_eq!(install(&pool).await.unwrap(), (id, secret));

    // A kind only this test writes, on a day of its own.
    let day: NaiveDate = "2026-02-03".parse().unwrap();
    let kind = format!("count_test_{}", std::process::id());
    sqlx::query("DELETE FROM stat_daily_all WHERE kind LIKE 'count_test_%'")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("INSERT INTO stat_daily_all (day, kind, feature, n, servers) VALUES ($1, $2, 'staff', 4, 1)")
        .bind(day)
        .bind(&kind)
        .execute(&pool)
        .await
        .unwrap();
    let ours = |d: &[(NaiveDate, Vec<u8>, Vec<Row>)]| d.iter().find(|x| x.0 == day).cloned();
    let first = ours(&changed_days(&pool).await.unwrap()).expect("a new day is sent");
    assert!(first.2.iter().any(|r| r.1 == kind && r.3 == 4));
    mark_sent(&pool, &[(day, first.1.clone())]).await.unwrap();
    assert!(
        ours(&changed_days(&pool).await.unwrap()).is_none(),
        "a sent day is not sent again"
    );
    sqlx::query("UPDATE stat_daily_all SET n = 5 WHERE day = $1 AND kind = $2")
        .bind(day)
        .bind(&kind)
        .execute(&pool)
        .await
        .unwrap();
    assert!(
        ours(&changed_days(&pool).await.unwrap()).is_some(),
        "a changed day is sent again"
    );
    sqlx::query("DELETE FROM stat_daily_all WHERE kind = $1")
        .bind(&kind)
        .execute(&pool)
        .await
        .unwrap();
}
