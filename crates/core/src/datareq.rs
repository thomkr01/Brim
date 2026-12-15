//! A person's request to see or delete their data: the one path for `/mydata` in a DM and the
//! web page `/my-data`. Both run at once, as the person's own decision; the dashboard's Data
//! requests page keeps the record.
use anyhow::Result;
use serde_json::{json, Map, Value};
use sqlx::PgPool;

use crate::persondata::{self, PLACES};

/// {table.column: [rows]} of every place shown to the person: the one data file, sent by DM and
/// downloaded from the web page. Other people's ids and texts are left out by `persondata`.
pub async fn collect(pool: &PgPool, user: i64) -> Result<Value> {
    let mut out = Map::new();
    for p in PLACES.iter().filter(|p| p.show) {
        let rows: Value = sqlx::query_scalar(sqlx::AssertSqlSafe(persondata::show_sql(p)))
            .bind(user)
            .fetch_one(pool)
            .await?;
        if rows.as_array().is_some_and(|a| a.len() >= 5000) {
            out.insert(
                format!("{}.{} (first 5000 rows only)", p.table, p.col),
                rows,
            );
        } else if rows.as_array().is_some_and(|a| !a.is_empty()) {
            out.insert(format!("{}.{}", p.table, p.col), rows);
        }
    }
    Ok(Value::Object(out))
}

/// {table.column: row count} of a data file, for the record of a request (no content).
pub fn counts_of(data: &Value) -> Value {
    let m = data.as_object().into_iter().flatten();
    Value::Object(
        m.map(|(k, v)| (k.clone(), json!(v.as_array().map_or(0, Vec::len))))
            .collect(),
    )
}

/// What became of a request.
#[derive(Debug, PartialEq, Eq)]
pub enum Asked {
    /// A new request: the bot owner must hear of it.
    New,
    /// The same kind is still open, or was asked in the last day.
    Already,
}

pub const ALREADY: &str = "You already asked for this in the last day.";

/// What a done delete tells the person, in the DM and on the web page.
pub const DELETED: &str = "Brim deleted what it stores about you as a member: cases, notes, reports and appeals (also open ones), tickets, strikes, invites, verification and join records, your stored name and avatar, staff roles Brim gave you (Extra Owner, Trusted Admin, permits), and your dashboard login and 2FA. Your id is also removed from older config versions. A server's newest case and an open ticket stay without your name. Kept, because they keep you blocked: Raider List entries (they have their own appeal), appeal and report blacklists and Ban Sync bans. They are kept under a code made from your Discord ID, not the ID itself, and when you come back to a server where they block you, Brim puts your ID back on them. Kept with your ID until they end: a warning that still counts, a running quarantine, and for 90 days what anti-nuke did to you, so it can be undone. Copies in servers' Discord log channels are the servers' own, and database backups expire within 30 days.";

/// What comes back after a delete while the person stays in a server with Brim.
pub const STILL_A_MEMBER: &str = "In a server with Brim that you are still in, Brim stores new data again: your name and avatar within a day while that server's name and avatar logs are on, and a new record when something happens to you there (a case, a ticket, a verification, an invite). Leave those servers first if nothing must come back.";

/// Stores the request: at most one open request of each kind, and one new one a day (a failed one
/// does not count). It is the person's own decision, so it is approved at once and its job is
/// queued (`by` is the person). `sid` is the web page's login, kept by a delete until the page has
/// shown the result.
pub async fn ask(
    pool: &PgPool,
    user: i64,
    username: &str,
    kind: &str,
    sid: Option<&str>,
) -> Result<Asked> {
    anyhow::ensure!(matches!(kind, "show" | "delete"), "unknown request kind");
    let mut tx = pool.begin().await?;
    let recent: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM data_requests WHERE user_id = $1 AND kind = $2
           AND (status IN ('pending', 'approved')
                OR (status <> 'failed' AND created_at > now() - interval '1 day')))",
    )
    .bind(user)
    .bind(kind)
    .fetch_one(&mut *tx)
    .await?;
    if recent {
        return Ok(Asked::Already);
    }
    let r: Result<i64, sqlx::Error> = sqlx::query_scalar(
        "INSERT INTO data_requests (user_id, username, kind, status, decided_by, decided_at)
         VALUES ($1, $2, $3, 'approved', $1, now()) RETURNING id",
    )
    .bind(user)
    .bind(username)
    .bind(kind)
    .fetch_one(&mut *tx)
    .await;
    // Two presses at once: the open-request index takes one.
    let id = match r {
        Ok(id) => id,
        Err(e)
            if e.as_database_error()
                .is_some_and(|d| d.is_unique_violation()) =>
        {
            return Ok(Asked::Already)
        }
        Err(e) => return Err(e.into()),
    };
    let p = serde_json::json!({"id": id, "by": user.to_string(), "sid": sid});
    crate::jobs::enqueue(
        &mut *tx,
        0,
        "data_request",
        p,
        chrono::Utc::now().timestamp(),
    )
    .await?;
    tx.commit().await?;
    Ok(Asked::New)
}

/// The bot owner's DM about a new request. `who` names the person (`people::gone`), `via` says
/// where they asked.
pub fn owner_notice(who: &str, kind: &str, via: &str) -> String {
    let what = match kind {
        "show" => "got a file of",
        _ => "deleted",
    };
    format!(
        "{who} {what} what Brim stores about them, {via}. The Data requests page keeps the record."
    )
}

/// The record of a file the person downloaded from the web page: done at once, with the row
/// counts (no content).
pub async fn record_download(
    pool: &PgPool,
    user: i64,
    username: &str,
    counts: &Value,
) -> Result<()> {
    sqlx::query(
        "INSERT INTO data_requests (user_id, username, kind, status, decided_by, decided_at, done_at, result)
         VALUES ($1, $2, 'show', 'done', $1, now(), now(), $3)",
    )
    .bind(user)
    .bind(username)
    .bind(counts)
    .execute(pool)
    .await?;
    Ok(())
}

/// The person's newest request of each kind: (kind, status, asked at, done at).
pub type Latest = (
    String,
    String,
    chrono::DateTime<chrono::Utc>,
    Option<chrono::DateTime<chrono::Utc>>,
);

pub async fn latest(pool: &PgPool, user: i64) -> Result<Vec<Latest>> {
    Ok(sqlx::query_as(
        "SELECT DISTINCT ON (kind) kind, status, created_at, done_at FROM data_requests
          WHERE user_id = $1 ORDER BY kind, created_at DESC",
    )
    .bind(user)
    .fetch_all(pool)
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One open request of each kind, and a second ask is refused while it is open. Each is
    /// approved by the person and queued at once.
    #[tokio::test]
    async fn one_open_request_of_each_kind() {
        let Ok(url) = crate::db::test_url() else {
            return;
        };
        let pool = crate::db::connect(&url).await.unwrap();
        let user = -9_400_001_i64;
        let clear = || async {
            for sql in [
                "DELETE FROM data_requests WHERE user_id = $1",
                "DELETE FROM scheduled_jobs WHERE kind = 'data_request' AND payload ->> 'by' = $1::text",
            ] {
                sqlx::query(sql).bind(user).execute(&pool).await.unwrap();
            }
        };
        clear().await;
        assert_eq!(
            ask(&pool, user, "u", "delete", Some("s")).await.unwrap(),
            Asked::New
        );
        assert_eq!(
            ask(&pool, user, "u", "delete", None).await.unwrap(),
            Asked::Already
        );
        assert_eq!(
            ask(&pool, user, "u", "show", None).await.unwrap(),
            Asked::New
        );
        assert!(ask(&pool, user, "u", "other", None).await.is_err());
        let l = latest(&pool, user).await.unwrap();
        let states: Vec<_> = l.iter().map(|r| (r.0.as_str(), r.1.as_str())).collect();
        assert_eq!(states, [("delete", "approved"), ("show", "approved")]);
        // Two jobs exist for this user: read the delete job by its request's kind.
        let job: serde_json::Value = sqlx::query_scalar(
            "SELECT j.payload FROM scheduled_jobs j JOIN data_requests r ON r.id = (j.payload ->> 'id')::bigint
             WHERE j.kind = 'data_request' AND j.payload ->> 'by' = $1::text AND r.kind = 'delete'",
        )
        .bind(user)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(job["sid"], "s");
        clear().await;
    }
}
