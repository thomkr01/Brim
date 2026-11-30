//! Sends this copy's numbers to the one count once a day (owner decision 2026-11-29). What is
//! sent and why: `brim_core::count`, README "What Brim sends". Always on: there is no switch.
use brim_core::count;
use sqlx::PgPool;
use std::sync::atomic::{AtomicBool, Ordering};

/// The host key file of the owner's own machines (`docker-compose.yml` mounts the folder). On any
/// other machine it is missing and the sends are not verified.
const HOST_KEY: &str = "/run/brim-count/host.key";

/// Called each hour after `stats::fold`. Sends at most once a day, at a random minute of the hour,
/// so many copies never send at the same moment.
pub fn hourly(pool: &PgPool) {
    static BUSY: AtomicBool = AtomicBool::new(false);
    let Some(url) = count::url() else { return };
    if BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    // Freed also when the task panics (pitfalls/jobs-concurrency.md).
    struct Free;
    impl Drop for Free {
        fn drop(&mut self) {
            BUSY.store(false, Ordering::Release);
        }
    }
    let pool = pool.clone();
    tokio::spawn(async move {
        let _free = Free;
        let due: Option<bool> = sqlx::query_scalar(
            "SELECT last_sent_at IS NULL OR last_sent_at < now() - interval '23 hours' FROM count_install",
        )
        .fetch_optional(&pool)
        .await
        .unwrap_or(Some(false));
        if due.unwrap_or(true) {
            // The test address (e2e) sends at once.
            if std::env::var("COUNT_URL").is_err() {
                tokio::time::sleep(std::time::Duration::from_secs(rand::random_range(0..3000)))
                    .await;
            }
            if let Err(e) = send(&pool, &url).await {
                tracing::info!(error = %e, "sending the counts failed, trying again in an hour");
            }
        }
    });
}

/// Sends every changed day, page by page. A day counts as sent only once the Worker accepted it.
pub async fn send(pool: &PgPool, url: &str) -> anyhow::Result<()> {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    let client = CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("a plain client builds")
    });
    let (id, secret) = count::install(pool).await?;
    let version = std::env::var("BRIM_VERSION").unwrap_or_else(|_| "dev".into());
    let mark = std::env::var("BRIM_MARK").unwrap_or_default();
    let host_key = std::env::var("COUNT_HOST_KEY_FILE").unwrap_or_else(|_| HOST_KEY.into());
    // No file: an other copy. A file that cannot be read is a setup fault: say so in the log.
    let host_key = match std::fs::read_to_string(&host_key) {
        Ok(k) => Some(k.trim().to_string()).filter(|k| !k.is_empty()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            tracing::warn!(error = %e, file = %host_key, "the host key cannot be read: this copy sends as an other copy");
            None
        }
    };
    let days = count::changed_days(pool).await?;
    let hashes: std::collections::HashMap<_, _> = days.iter().map(|d| (d.0, d.1.clone())).collect();
    let mut last = None;
    for page in count::pages(days.into_iter().map(|(d, _, r)| (d, r)).collect()) {
        let body = count::body(&version, &page);
        let mut req = client
            .post(format!("{url}/in"))
            .header("content-type", "application/json")
            .header("x-brim-install", &id)
            .header("x-brim-secret", &secret)
            .header("x-brim-mark", &mark);
        if let Some(k) = &host_key {
            req = req.header("x-brim-sig", count::sign(k, &id, &body));
        }
        let r = req.body(body.clone()).send().await?;
        let s = r.status();
        // 400: the Worker refuses these days for good (a rule). They are marked as sent, so the
        // days after them still go; they go again once their numbers change.
        if !s.is_success() && s != reqwest::StatusCode::BAD_REQUEST {
            anyhow::bail!(
                "the count Worker answered {s}: {}",
                r.text().await.unwrap_or_default()
            );
        }
        if s == reqwest::StatusCode::BAD_REQUEST {
            let reason = r.text().await.unwrap_or_default();
            tracing::warn!(%reason, "the count Worker refused some days");
        } else {
            last = Some(body);
        }
        let sent: Vec<_> = page.iter().map(|(d, _)| (*d, hashes[d].clone())).collect();
        count::mark_sent(pool, &sent).await?;
    }
    // Also with nothing new: the day is done, and the page shows when this copy last sent.
    sqlx::query(
        "UPDATE count_install SET last_sent_at = now(), last_body = coalesce($1::jsonb, last_body)",
    )
    .bind(last)
    .execute(pool)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in Worker that keeps the pages it got, answering with `status`.
    async fn stand_in(status: u16) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let got = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let keep = got.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let mut buf = vec![0; 1 << 22];
                let mut n = 0;
                // Headers, then the body by its length.
                loop {
                    n += s.read(&mut buf[n..]).await.unwrap();
                    let text = String::from_utf8_lossy(&buf[..n]).to_string();
                    if let Some(end) = text.find("\r\n\r\n") {
                        let len: usize = text
                            .lines()
                            .find_map(|l| {
                                l.to_lowercase()
                                    .strip_prefix("content-length: ")
                                    .map(|v| v.trim().parse().unwrap())
                            })
                            .unwrap_or(0);
                        if n >= end + 4 + len {
                            keep.lock().unwrap().push(text);
                            break;
                        }
                    }
                }
                let _ = s
                    .write_all(format!("HTTP/1.1 {status} X\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}").as_bytes())
                    .await;
            }
        });
        (url, got)
    }

    async fn pool() -> Option<PgPool> {
        let url = brim_core::db::test_url().ok()?;
        Some(brim_core::db::connect(&url).await.unwrap())
    }

    /// One test for both cases: they share the one install row of the test database.
    #[tokio::test]
    async fn a_refused_page_is_sent_again_and_an_accepted_one_is_not() {
        let Some(pool) = pool().await else { return };
        let day: sqlx::types::chrono::NaiveDate = "2026-02-05".parse().unwrap();
        let kind = format!("count_send_test_{}", std::process::id());
        sqlx::query("DELETE FROM stat_daily_all WHERE kind LIKE 'count_send_test_%'")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query("INSERT INTO stat_daily_all (day, kind, feature, n, servers) VALUES ($1, $2, 'staff', 3, 1)")
            .bind(day)
            .bind(&kind)
            .execute(&pool)
            .await
            .unwrap();
        let has = |pages: &[String]| pages.iter().any(|p| p.contains(&kind));

        let (url, got) = stand_in(503).await;
        assert!(send(&pool, &url).await.is_err());
        assert!(has(&got.lock().unwrap()));
        let (url, got) = stand_in(200).await;
        send(&pool, &url).await.unwrap();
        let pages = got.lock().unwrap().clone();
        assert!(has(&pages), "the refused day is sent again");
        let page = pages.iter().find(|p| p.contains(&kind)).unwrap();
        assert!(page.contains("x-brim-install: "));
        // Numbers only: no server id, no member id.
        assert!(!page.to_lowercase().contains("guild"));
        let (url, got) = stand_in(200).await;
        send(&pool, &url).await.unwrap();
        assert!(
            !has(&got.lock().unwrap()),
            "an accepted day is not sent again"
        );
        // A day the Worker refuses for good does not stop the days after it.
        sqlx::query("UPDATE stat_daily_all SET n = 4 WHERE kind = $1")
            .bind(&kind)
            .execute(&pool)
            .await
            .unwrap();
        let (url, got) = stand_in(400).await;
        send(&pool, &url).await.unwrap();
        assert!(has(&got.lock().unwrap()));
        let (url, got) = stand_in(200).await;
        send(&pool, &url).await.unwrap();
        assert!(
            !has(&got.lock().unwrap()),
            "a refused day waits until it changes"
        );
        sqlx::query("DELETE FROM stat_daily_all WHERE kind = $1")
            .bind(&kind)
            .execute(&pool)
            .await
            .unwrap();
    }
}
