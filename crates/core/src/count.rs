//! One count across every copy of Brim (owner decision 2026-11-29, migration 4110). Each copy
//! sends the finished days of `stat_daily_all` once a day to the count Worker
//! (`tools/count-worker`): numbers per day, kind and cause only. Never a server, member, staff or
//! bot id, text or detail row. The bot sends (`count_send.rs`); the owner's dashboard reads the
//! totals of the other copies back (`crates/dashboard/src/count.rs`).
use chrono::NaiveDate;
use sha2::{Digest, Sha256};
use sqlx::PgPool;

/// The address of the count Worker. Empty: nothing is sent and nothing is read.
const URL: &str = "";

/// The Worker's address: `COUNT_URL` (tests only), else the built-in one.
pub fn url() -> Option<String> {
    std::env::var("COUNT_URL")
        .ok()
        .filter(|u| !u.is_empty())
        .or_else(|| Some(URL.to_string()).filter(|u| !u.is_empty()))
        .map(|u| u.trim_end_matches('/').to_string())
}

/// Rows of one page (the Worker's limit).
pub const PAGE_ROWS: usize = 2000;

/// One row as it is sent: day, kind, cause, number, servers.
pub type Row = (NaiveDate, String, String, i64, i64);

pub fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A hash of one day's rows (sorted), to send only the days that changed.
pub fn day_hash(rows: &[Row]) -> Vec<u8> {
    let mut h = Sha256::new();
    for (d, k, f, n, s) in rows {
        h.update(format!("{d}/{k}/{f}/{n}/{s}\n"));
    }
    h.finalize().to_vec()
}

/// The days in pages of at most [`PAGE_ROWS`] rows. A day is never split, so the Worker sees all
/// of a day's levels together.
pub fn pages(days: Vec<(NaiveDate, Vec<Row>)>) -> Vec<Vec<(NaiveDate, Vec<Row>)>> {
    let mut out: Vec<Vec<(NaiveDate, Vec<Row>)>> = vec![];
    let mut size = 0;
    for d in days {
        if out.is_empty() || size + d.1.len() > PAGE_ROWS {
            out.push(vec![]);
            size = 0;
        }
        size += d.1.len();
        out.last_mut().expect("pushed above").push(d);
    }
    out
}

/// The JSON body of one page.
pub fn body(version: &str, page: &[(NaiveDate, Vec<Row>)]) -> String {
    let rows: Vec<serde_json::Value> = page
        .iter()
        .flat_map(|(_, r)| r)
        .map(|(d, k, f, n, s)| serde_json::json!([d.to_string(), k, f, n, s]))
        .collect();
    serde_json::json!({ "version": version, "rows": rows }).to_string()
}

/// The signature of a page with a host key: the key itself is never sent.
pub fn sign(key: &str, id: &str, body: &str) -> String {
    use hmac::{Hmac, KeyInit, Mac};
    let mut m = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("HMAC takes any key size");
    m.update(id.as_bytes());
    m.update(b"\n");
    m.update(body.as_bytes());
    hex(&m.finalize().into_bytes())
}

/// This copy's install id and secret (hex), made on the first call.
pub async fn install(pool: &PgPool) -> sqlx::Result<(String, String)> {
    // gen_random_uuid: 122 random bits each, so no extra crate. Two make the secret.
    let mut tx = pool.begin().await?;
    sqlx::query(
        "INSERT INTO count_install (id) VALUES (decode(replace(gen_random_uuid()::text, '-', ''), 'hex'))
         ON CONFLICT (one) DO NOTHING",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO count_private.install_secret (secret)
         VALUES (decode(replace(gen_random_uuid()::text || gen_random_uuid()::text, '-', ''), 'hex'))
         ON CONFLICT (one) DO NOTHING",
    )
    .execute(&mut *tx)
    .await?;
    let (id, secret): (Vec<u8>, Vec<u8>) = sqlx::query_as(
        "SELECT i.id, s.secret FROM count_install i, count_private.install_secret s",
    )
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok((hex(&id), hex(&secret)))
}

/// The finished days whose rows changed since the Worker last accepted them, oldest first, with
/// their new hash.
pub async fn changed_days(pool: &PgPool) -> sqlx::Result<Vec<(NaiveDate, Vec<u8>, Vec<Row>)>> {
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT day, kind, feature, n, servers::bigint FROM stat_daily_all
         WHERE day >= '2026-01-01' AND n <> 0 ORDER BY day, kind, feature",
    )
    .fetch_all(pool)
    .await?;
    let sent: std::collections::HashMap<NaiveDate, Vec<u8>> =
        sqlx::query_as("SELECT day, hash FROM count_sent")
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect();
    let mut out: Vec<(NaiveDate, Vec<u8>, Vec<Row>)> = vec![];
    for r in rows {
        match out.last_mut() {
            Some(d) if d.0 == r.0 => d.2.push(r),
            _ => out.push((r.0, vec![], vec![r])),
        }
    }
    for d in &mut out {
        d.1 = day_hash(&d.2);
    }
    out.retain(|d| sent.get(&d.0) != Some(&d.1));
    Ok(out)
}

/// Marks the days of a page the Worker accepted.
pub async fn mark_sent(pool: &PgPool, days: &[(NaiveDate, Vec<u8>)]) -> sqlx::Result<()> {
    let (d, h): (Vec<NaiveDate>, Vec<Vec<u8>>) = days.iter().cloned().unzip();
    sqlx::query(
        "INSERT INTO count_sent (day, hash) SELECT * FROM unnest($1::date[], $2::bytea[])
         ON CONFLICT (day) DO UPDATE SET hash = EXCLUDED.hash",
    )
    .bind(d)
    .bind(h)
    .execute(pool)
    .await
    .map(drop)
}

#[cfg(test)]
mod tests;
