//! Prometheus text metrics on `METRICS_ADDR` (off when unset; bind it to localhost or a private network).
use crate::app::{now_secs, App};
use anyhow::Result;
use std::sync::{
    atomic::{AtomicU64, Ordering::Relaxed},
    Arc,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

pub static EVENTS: AtomicU64 = AtomicU64::new(0);
pub static EVENT_ERRORS: AtomicU64 = AtomicU64::new(0);
pub static GATEWAY_ERRORS: AtomicU64 = AtomicU64::new(0);
pub static JOBS_DONE: AtomicU64 = AtomicU64::new(0);
pub static JOBS_FAILED: AtomicU64 = AtomicU64::new(0);
/// Event handlers running right now; shutdown waits for it to reach zero.
pub static IN_FLIGHT: AtomicU64 = AtomicU64::new(0);
/// Unix seconds at boot, for uptime.
pub static STARTED: AtomicU64 = AtomicU64::new(0);
/// Average gateway heartbeat latency, updated as events arrive.
pub static LATENCY_MS: AtomicU64 = AtomicU64::new(0);

fn render(gauges: &[(&str, u64)]) -> String {
    let counters = [
        ("events_total", &EVENTS),
        ("event_errors_total", &EVENT_ERRORS),
        ("gateway_errors_total", &GATEWAY_ERRORS),
        ("jobs_done_total", &JOBS_DONE),
        ("jobs_failed_total", &JOBS_FAILED),
        // 401, 403 and 429 answers: Discord blocks the bot past 10,000 in 10 minutes.
        ("discord_invalid_total", &crate::discord_health::INVALID),
    ];
    let mut out = String::new();
    for (name, v) in counters {
        out.push_str(&format!(
            "# TYPE brim_{name} counter\nbrim_{name} {}\n",
            v.load(Relaxed)
        ));
    }
    for (name, v) in gauges {
        out.push_str(&format!("# TYPE brim_{name} gauge\nbrim_{name} {v}\n"));
    }
    out
}

async fn snapshot(app: &App) -> String {
    let backlog = brim_core::jobs::backlog(&app.pool).await.unwrap_or(0);
    let now_ms = now_secs() * 1000;
    let raids = app
        .raids
        .lock()
        .unwrap()
        .values()
        .filter(|r| r.active(now_ms))
        .count();
    render(&[
        ("jobs_backlog", backlog as u64),
        ("panic_active", app.panic_runs.lock().unwrap().len() as u64),
        ("raids_active", raids as u64),
        ("events_in_flight", IN_FLIGHT.load(Relaxed)),
        ("discord_invalid_10m", crate::discord_health::in_window()),
    ])
}

/// One log line every 10 minutes with the counters, so the log shows the bot is alive and how it is doing.
/// When Brim was last up before this process (unix secs, 0 when unknown), read at startup.
pub static LAST_UP: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// Reads [`LAST_UP`]; run before the gateway starts, so every GuildCreate sees it.
pub async fn load_seen(pool: &sqlx::PgPool) {
    match sqlx::query_scalar::<_, i64>("SELECT extract(epoch FROM at)::bigint FROM bot_seen")
        .fetch_optional(pool)
        .await
    {
        Ok(at) => LAST_UP.store(at.unwrap_or(0), Relaxed),
        Err(e) => tracing::warn!(?e, "reading when the bot was last up failed"),
    }
}

/// Writes the time every minute (after [`load_seen`]).
pub async fn keep_seen(pool: sqlx::PgPool) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(60));
    loop {
        tick.tick().await;
        let r = sqlx::query(
            "INSERT INTO bot_seen (at) VALUES (now()) ON CONFLICT (id) DO UPDATE SET at = now()",
        )
        .execute(&pool)
        .await;
        if let Err(e) = r {
            tracing::warn!(?e, "writing when the bot was up failed");
        }
    }
}

pub async fn heartbeat() {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(600));
    tick.tick().await; // the first tick is immediate; the startup line covers that moment
    loop {
        tick.tick().await;
        tracing::info!(
            uptime_s = now_secs() as u64 - STARTED.load(Relaxed),
            latency_ms = LATENCY_MS.load(Relaxed),
            events = EVENTS.load(Relaxed),
            event_errors = EVENT_ERRORS.load(Relaxed),
            gateway_errors = GATEWAY_ERRORS.load(Relaxed),
            jobs_done = JOBS_DONE.load(Relaxed),
            jobs_failed = JOBS_FAILED.load(Relaxed),
            discord_invalid_10m = crate::discord_health::in_window(),
            "alive"
        );
    }
}

/// Answers every request on the port with the metrics, whatever the path.
pub async fn serve(app: Arc<App>, addr: String) -> Result<()> {
    let l = TcpListener::bind(&addr).await?;
    tracing::info!(%addr, "metrics listening");
    // At most a few answers at once: each one runs database queries.
    let slots = Arc::new(tokio::sync::Semaphore::new(4));
    loop {
        let mut sock = match l.accept().await {
            Ok((sock, _)) => sock,
            // A full file table (EMFILE) passes; it must not end the endpoint for good.
            Err(e) => {
                tracing::warn!(?e, "metrics accept failed");
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                continue;
            }
        };
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let app = app.clone();
        crate::stop::spawn(async move {
            let _slot = slot;
            // Read the request first so closing with unread bytes does not reset the reply.
            let _ = tokio::time::timeout(
                std::time::Duration::from_secs(5),
                sock.read(&mut [0u8; 1024]),
            )
            .await;
            let body = snapshot(&app).await;
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain; version=0.0.4\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = sock.write_all(head.as_bytes()).await;
            let _ = sock.write_all(body.as_bytes()).await;
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn renders_counters_and_gauges() {
        super::EVENTS.fetch_add(2, super::Relaxed);
        let t = super::render(&[("panic_active", 1)]);
        assert!(t.contains("# TYPE brim_events_total counter\n"));
        assert!(t.contains("brim_panic_active 1\n"));
    }
}
