//! What the bot and the dashboard leave each other of Discord's limits. They use one token, so
//! Discord counts their calls together, but each runs without the other.
use anyhow::{Context, Result};
use serde_json::{json, Value};
use sqlx::postgres::PgListener;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::UnboundedReceiver;
use twilight_http_ratelimiting::{
    pace::{Held, Rules},
    Endpoint, Method, RateLimiter,
};

/// Discord takes 50 calls of a bot in a second. The bot's part, and what its normal work leaves
/// free for people who wait and for what protects a server.
pub const BOT_CALLS: u16 = 40;
const BOT_FREE: u16 = 12;
/// The dashboard's part.
pub const DASHBOARD_CALLS: u16 = 10;
/// The bot and the dashboard together read the channel list of a server 10 times a minute. The
/// dashboard leaves the last ones to the bot: a lock can need one.
pub const CHANNEL_READS_LEFT: u16 = 3;

const SIGNAL: &str = "discord_waits";
/// The `kind` of a wait of every call.
const ALL: &str = "all";

/// The bot's limiter.
pub fn bot() -> RateLimiter {
    RateLimiter::with_rules(BOT_CALLS, Rules::free(BOT_FREE))
}

/// The dashboard's limiter, with this many calls a second.
pub fn dashboard(calls: u16) -> RateLimiter {
    let leave = |e: &Endpoint| match e.path.split('/').collect::<Vec<_>>()[..] {
        ["guilds", _, "channels"] if e.method == Method::Get => CHANNEL_READS_LEFT,
        _ => 0,
    };
    RateLimiter::with_rules(calls, Rules { free: 0, leave })
}

/// Tells the other program of the waits that Discord asks this one for, and keeps to those of the
/// other. Without the database each keeps to its own. Never returns.
pub async fn share(pool: sqlx::PgPool, limiter: RateLimiter) {
    let mut own = limiter.watch();
    let mut untold = None;
    // Each process hears its own signals too.
    let me = format!("{:016x}", rand_id());
    loop {
        if let Err(e) = share_once(&pool, &limiter, (&mut own, &mut untold), &me).await {
            tracing::warn!(?e, "sharing Discord's waits stopped, retrying");
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

fn rand_id() -> u64 {
    use std::hash::{BuildHasher, RandomState};
    RandomState::new().hash_one(std::process::id())
}

async fn share_once(
    pool: &sqlx::PgPool,
    limiter: &RateLimiter,
    (own, untold): (&mut UnboundedReceiver<Held>, &mut Option<Held>),
    me: &str,
) -> Result<()> {
    let mut l = PgListener::connect_with(pool).await?;
    l.listen(SIGNAL).await?;
    load(pool, limiter).await?;
    loop {
        // It stays when the database is away, and goes first after that.
        if let Some(held) = &*untold {
            tell(pool, held, me).await?;
            *untold = None;
        }
        tokio::select! {
            held = own.recv() => *untold = Some(held.context("the limiter ended")?),
            said = l.try_recv() => match said? {
                Some(n) => {
                    let v: Value = serde_json::from_str(n.payload()).unwrap_or_default();
                    if v["from"] != me {
                        hear(limiter, &v);
                    }
                }
                // The connection dropped and came back: a signal may be lost.
                None => load(pool, limiter).await?,
            },
        }
    }
}

/// Takes over the waits that hold now, also this program's own from before a restart.
async fn load(pool: &sqlx::PgPool, limiter: &RateLimiter) -> Result<()> {
    let rows: Vec<(String, String, bool, i64)> = sqlx::query_as(
        "SELECT kind, bucket, answers, (EXTRACT(EPOCH FROM until - now()) * 1000)::BIGINT
         FROM discord_waits WHERE until > now()",
    )
    .fetch_all(pool)
    .await?;
    for (kind, bucket, answers, ms) in rows {
        hear(
            limiter,
            &json!({"kind": kind, "bucket": bucket, "answers": answers, "ms": ms}),
        );
    }
    Ok(())
}

async fn tell(pool: &sqlx::PgPool, held: &Held, me: &str) -> Result<()> {
    let (kind, bucket) = match &held.kind {
        Some((e, bucket)) => (
            format!("{} {}", e.method.name(), e.path),
            String::from_utf8_lossy(bucket).into_owned(),
        ),
        None => (ALL.into(), String::new()),
    };
    let ms = held.until.saturating_duration_since(Instant::now());
    let ms = ms.as_millis() as i64;
    if ms == 0 {
        return Ok(());
    }
    let said = json!({"from": me, "kind": kind, "bucket": bucket, "answers": held.all, "ms": ms});
    sqlx::query(
        "WITH told AS (
           INSERT INTO discord_waits AS w (kind, bucket, answers, until)
           VALUES ($1, $2, $3, now() + $4 * interval '1 millisecond')
           ON CONFLICT (kind) DO UPDATE
           SET bucket = excluded.bucket,
               answers = excluded.answers OR (w.answers AND w.until > now()),
               until = GREATEST(excluded.until, w.until)
           RETURNING 1)
         SELECT pg_notify($5, $6) FROM told",
    )
    .bind(kind)
    .bind(bucket)
    .bind(held.all)
    .bind(ms)
    .bind(SIGNAL)
    .bind(said.to_string())
    .execute(pool)
    .await?;
    Ok(())
}

fn hear(limiter: &RateLimiter, v: &Value) {
    let Some(held) = read(v) else {
        return tracing::warn!(%v, "a wait of the other program could not be read");
    };
    limiter.hear(held);
}

fn read(v: &Value) -> Option<Held> {
    let kind = match v["kind"].as_str()? {
        ALL => None,
        kind => {
            let (method, path) = kind.split_once(' ')?;
            let method = match method {
                "GET" => Method::Get,
                "POST" => Method::Post,
                "PUT" => Method::Put,
                "PATCH" => Method::Patch,
                "DELETE" => Method::Delete,
                _ => return None,
            };
            let path = path.to_string();
            Some((
                Endpoint { method, path },
                v["bucket"].as_str()?.as_bytes().to_vec(),
            ))
        }
    };
    Some(Held {
        kind,
        all: v["answers"].as_bool()?,
        until: Instant::now() + Duration::from_millis(v["ms"].as_u64()?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use twilight_http_ratelimiting::{pace::Answer, RateLimitHeaders};

    fn of(method: Method, path: &str) -> Endpoint {
        let path = path.to_string();
        Endpoint { method, path }
    }

    /// Discord's answer to one call: `left` of `limit`, for this many seconds.
    async fn answer(l: &RateLimiter, e: &Endpoint, limit: u16, left: u16, secs: u64) {
        let permit = l.acquire_within(e.clone(), None).await.unwrap();
        permit.answered(Answer::Open(Some(RateLimitHeaders {
            bucket: b"b1".to_vec(),
            limit,
            remaining: left,
            reset_at: Instant::now() + Duration::from_secs(secs),
        })));
    }

    async fn holds(l: &RateLimiter, e: &Endpoint) -> bool {
        for _ in 0..200 {
            if !l.wait(e.clone()).await.is_zero() {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        false
    }

    /// One program meets a limit: the other one holds that kind back too, also when it starts later.
    #[tokio::test]
    async fn a_wait_of_one_program_holds_the_other() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let pool = brim_core::db::connect(&url).await.unwrap();
        // A server of its own: other tests share the table and the signal.
        let g = 7_700_000_000_000 + u64::from(std::process::id());
        let (a, b) = (bot(), dashboard(DASHBOARD_CALLS));
        for l in [&a, &b] {
            tokio::spawn(share(pool.clone(), l.clone()));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let role = of(Method::Put, &format!("guilds/{g}/members/5/roles/6"));
        answer(&a, &role, 10, 0, 30).await;
        // Another member is the same kind.
        let other = of(Method::Put, &format!("guilds/{g}/members/7/roles/6"));
        assert!(holds(&b, &other).await);
        let wait = b.acquire_within(other.clone(), Some(Duration::ZERO)).await;
        assert!(wait.unwrap_err() > Duration::from_secs(20));
        let free = of(Method::Get, &format!("guilds/{g}/roles"));
        assert!(b.wait(free).await.is_zero(), "another kind goes on");
        // A program that starts now reads it from the table.
        let late = bot();
        tokio::spawn(share(pool.clone(), late.clone()));
        assert!(holds(&late, &other).await);
        // A shorter wait does not end it, and an ended one does not come back.
        let kind = Some((role.clone(), b"b1".to_vec()));
        let kind = kind.map(|(mut e, b)| {
            e.path = format!("guilds/{g}/members/:id/roles/:id");
            (e, b)
        });
        for until in [Instant::now() + Duration::from_secs(3), Instant::now()] {
            let (kind, all) = (kind.clone(), false);
            tell(&pool, &Held { kind, all, until }, "x").await.unwrap();
        }
        let late = dashboard(DASHBOARD_CALLS);
        load(&pool, &late).await.unwrap();
        assert!(holds(&late, &other).await);
        assert!(late.wait(other.clone()).await > Duration::from_secs(20));
        // No member id is kept.
        let kind = format!("PUT guilds/{g}/members/:id/roles/:id");
        let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM discord_waits WHERE kind = $1")
            .bind(&kind)
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(rows, 1);
        sqlx::query("DELETE FROM discord_waits WHERE kind = $1")
            .bind(&kind)
            .execute(&pool)
            .await
            .unwrap();
    }

    /// Both programs with work for seconds: in no second do more than Discord's 50 calls go out.
    #[tokio::test]
    async fn both_together_stay_under_the_limit_of_all_calls() {
        let sent = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
        let mut all = tokio::task::JoinSet::new();
        for (l, n) in [(bot(), 130), (dashboard(DASHBOARD_CALLS), 30)] {
            for i in 0..n {
                let (l, sent) = (l.clone(), sent.clone());
                all.spawn(async move {
                    let e = of(Method::Get, &format!("guilds/{i}/roles"));
                    let permit = l.acquire_within(e, None).await.unwrap();
                    sent.lock().unwrap().push(Instant::now());
                    permit.answered(Answer::Open(None));
                });
            }
        }
        all.join_all().await;
        let mut at = sent.lock().unwrap().clone();
        at.sort();
        assert_eq!(at.len(), 160);
        let second = Duration::from_secs(1);
        let most = (0..at.len())
            .map(|i| at[i..].iter().take_while(|t| **t - at[i] < second).count())
            .max();
        assert!(most <= Some(50), "{most:?}");
    }

    /// The dashboard stops with some channel list reads left, and does not tell the bot to wait.
    #[tokio::test]
    async fn the_dashboard_leaves_channel_reads_to_the_bot() {
        let l = dashboard(DASHBOARD_CALLS);
        let mut told = l.watch();
        let (list, roles) = (
            of(Method::Get, "guilds/1/channels"),
            of(Method::Get, "guilds/1/roles"),
        );
        answer(&l, &list, 10, CHANNEL_READS_LEFT + 1, 30).await;
        assert!(l.wait(list.clone()).await.is_zero());
        answer(&l, &list, 10, CHANNEL_READS_LEFT, 30).await;
        assert!(holds(&l, &list).await);
        answer(&l, &roles, 10, CHANNEL_READS_LEFT, 30).await;
        assert!(l.wait(roles).await.is_zero());
        assert!(told.try_recv().is_err());
    }

    /// A webhook's path holds its secret: its waits stay in this program. So do short ones.
    #[tokio::test]
    async fn a_webhook_and_a_short_wait_are_not_told() {
        let l = bot();
        let mut told = l.watch();
        answer(&l, &of(Method::Post, "webhooks/1/secret"), 5, 0, 30).await;
        answer(&l, &of(Method::Post, "channels/1/messages"), 5, 0, 1).await;
        answer(&l, &of(Method::Get, "guilds/1/channels"), 10, 0, 30).await;
        let held = told.recv().await.unwrap();
        assert_eq!(held.kind.unwrap().0.path, "guilds/1/channels");
        assert!(told.try_recv().is_err());
    }

    /// Discord limits deletes by the age of the message: the wait of new ones holds new ones.
    #[tokio::test]
    async fn a_wait_for_deletes_keeps_the_age_of_the_messages() {
        let (a, b) = (bot(), bot());
        let mut told = a.watch();
        // The epoch of Discord's ids is the start of 2015.
        let now = std::time::SystemTime::now();
        let ms = now
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64;
        let recent = (ms - 1_420_070_400_000 - 60_000) << 22;
        let recent = of(Method::Delete, &format!("channels/1/messages/{recent}"));
        answer(&a, &recent, 5, 0, 30).await;
        b.hear(told.recv().await.unwrap());
        assert!(holds(&b, &recent).await);
        let old = of(Method::Delete, "channels/1/messages/5");
        assert!(b.wait(old).await.is_zero());
    }

    /// The next try of a job has the nonce of the first one, also when it writes its log later. A
    /// message with another content, channel or time to come is another message.
    #[tokio::test]
    async fn only_the_same_message_of_the_same_work_has_the_same_nonce() {
        use twilight_http_ratelimiting::pace::{once, with_nonce};
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let of = |work, channel: u64, text: String| async move {
            let path = format!("channels/{channel}/messages");
            let body = json!({ "content": text }).to_string();
            let new = once(work, async { with_nonce(true, &path, body.as_bytes()) }).await;
            let v: Value = serde_json::from_slice(&new.unwrap()).unwrap();
            assert_eq!(
                (&v["content"], &v["enforce_nonce"]),
                (&json!(text), &json!(true))
            );
            let nonce = v["nonce"].as_str().unwrap().to_string();
            assert!(nonce.len() <= 25, "Discord's limit");
            nonce
        };
        let log = |at| format!("Locked <t:{at}:F>");
        let first = of(1, 5, log(now - 60)).await;
        assert_eq!(first, of(1, 5, log(now)).await);
        assert_ne!(first, of(2, 5, log(now)).await);
        assert_ne!(first, of(1, 6, log(now)).await);
        assert_ne!(
            of(1, 5, log(now + 600)).await,
            of(1, 5, log(now + 900)).await
        );
        let text = br#"{"content":"a"}"#;
        assert!(with_nonce(true, "channels/5/messages", text).is_none());
        let own = br#"{"content":"a","nonce":"7"}"#;
        for (post, path, body) in [
            (true, "channels/5/messages", &own[..]),
            (true, "channels/5/messages", b"{}"),
            (false, "channels/5/messages", text),
            (true, "channels/5/messages/6/crosspost", text),
        ] {
            let new = once(1, async { with_nonce(post, path, body) }).await;
            assert!(new.is_none(), "{path}");
        }
    }

    /// The row of a wait of every call is read back as one.
    #[test]
    fn a_wait_of_every_call_is_read() {
        let v = json!({"kind": "all", "bucket": "", "answers": true, "ms": 1500});
        let held = read(&v).unwrap();
        assert_eq!((held.kind, held.all), (None, true));
        let left = held.until - Instant::now();
        assert!(left <= Duration::from_millis(1500) && left > Duration::from_secs(1));
    }
}
