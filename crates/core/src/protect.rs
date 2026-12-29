//! The one rule for "Brim is protecting this server now". Protection goes first (owner decision
//! 2026-12-05): while it runs, no other write changes the server. Every write of the bot and the
//! dashboard asks [`why`]; the bot adds its memory in `crates/bot/src/protecting.rs`, which only
//! answers earlier, never differently.
use sqlx::PgPool;

/// An anti-nuke case is open this long after its last action (the bot's `NUKE_GAP`).
pub const NUKE_CASE_SECS: i64 = 600;

/// An unlock counts this long from its claim. One that nothing works on any more (Brim stopped, the
/// database went away) must not hold up the server until the next start.
const UNLOCK_SECS: i64 = 3600;

/// What protects the server now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// A join raid or a voice raid.
    Raid,
    Panic,
    /// A lock is on, about to start, or being taken off: the unlock still writes the old access back.
    Lock,
    /// Anti-nuke acted in the last [`NUKE_CASE_SECS`].
    NukeCase,
    NukeRevert,
    BackupLoad,
}

impl Why {
    /// Plain words for the page, a History line or a log: "Brim is protecting the server: {text}".
    pub fn text(self) -> &'static str {
        match self {
            Why::Raid => "a raid is on",
            Why::Panic => "panic mode is on",
            Why::Lock => "a lockdown is on",
            Why::NukeCase => "an anti-nuke incident is open",
            Why::NukeRevert => "a nuke revert is running",
            Why::BackupLoad => "a backup is loading",
        }
    }

    /// The server may be saved as the newest backup now. A raid changes no channel or role, so it
    /// does not stop a backup; every other state would save damage or a half-done change.
    pub fn backup_ok(why: Option<Why>) -> bool {
        matches!(why, None | Some(Why::Raid))
    }
}

/// The refusal of a write while Brim protects: one text for every Fix and setup.
pub fn refusal(why: Why) -> String {
    format!(
        "Brim is protecting the server now ({}). Nothing was changed. Try again when it ends.",
        why.text()
    )
}

/// Why Brim protects `guild` now, or None. One read. A lock on one channel is no lock of the server
/// (owner decision 2026-12-09: "Only those. Not serverwide on a singular lock."); a lock of the
/// channels, the roles or the joins is.
pub async fn why(db: &PgPool, guild: i64) -> sqlx::Result<Option<Why>> {
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as i64;
    let row: (bool, bool, bool, bool, bool, bool) = sqlx::query_as(
        "SELECT
           EXISTS(SELECT 1 FROM scheduled_jobs WHERE guild_id = $1 AND kind IN ('panic_start', 'panic_end')),
           EXISTS(SELECT 1 FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'nuke_revert'),
           EXISTS(SELECT 1 FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'backup_load'),
           EXISTS(SELECT 1 FROM lock_snapshots WHERE guild_id = $1
                  AND (state <> 'unlocking' OR coalesce(to_timestamp((snapshot->>'unlocking_at')::float8), created_at)
                       > now() - make_interval(secs => $4))
                  AND NOT coalesce(snapshot->'kind' ? 'Channel', false))
             OR EXISTS(SELECT 1 FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'lock' AND run_at <= now()
                  AND payload->>'kind' NOT IN ('channel', 'c')),
           EXISTS(SELECT 1 FROM nuke_incidents WHERE guild_id = $1
                  AND updated_at > now() - make_interval(secs => $2)),
           EXISTS(SELECT 1 FROM scheduled_jobs WHERE guild_id = $1 AND kind IN ('raid_end', 'voice_raid_end')
                  AND (payload->>'until_ms')::bigint > $3)",
    )
    .bind(guild)
    .bind(NUKE_CASE_SECS as f64)
    .bind(now_ms)
    .bind(UNLOCK_SECS as f64)
    .fetch_one(db)
    .await?;
    let (panic, revert, load, lock, nuke, raid) = row;
    Ok([
        (panic, Why::Panic),
        (revert, Why::NukeRevert),
        (load, Why::BackupLoad),
        (lock, Why::Lock),
        (nuke, Why::NukeCase),
        (raid, Why::Raid),
    ]
    .into_iter()
    .find_map(|(on, w)| on.then_some(w)))
}

/// Whether Brim locked this one channel, or is ending that lock. [`why`] does not count it, but an
/// overwrite written there now is lost: the unlock puts back what was there before the lock.
pub async fn channel_locked(db: &PgPool, channel: u64) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM lock_snapshots WHERE snapshot->'kind'->>'Channel' = $1)",
    )
    .bind(channel.to_string())
    .fetch_one(db)
    .await
}

/// The channels of `guild` that [`channel_locked`] counts.
pub async fn locked_channels(db: &PgPool, guild: i64) -> sqlx::Result<Vec<u64>> {
    let l: Vec<String> = sqlx::query_scalar(
        "SELECT snapshot->'kind'->>'Channel' FROM lock_snapshots
         WHERE guild_id = $1 AND snapshot->'kind'->>'Channel' IS NOT NULL",
    )
    .bind(guild)
    .fetch_all(db)
    .await?;
    Ok(l.iter().filter_map(|c| c.parse().ok()).collect())
}

/// Job kind of a notice to the owner: a DM and an anti-nuke log line (owner decision 2026-12-09,
/// "Do all these"). Payload `{by, alert, action}`.
pub const OWNER_NOTICE_JOB: &str = "owner_notice";

/// The notice when `bars::turned_off` finds something.
pub const TURNED_OFF: &str = "**A protection was turned off**";

/// Queues an [`OWNER_NOTICE_JOB`] in `db` (a transaction: it goes with the change it tells of).
pub async fn queue_owner_notice<'e>(
    db: impl sqlx::PgExecutor<'e>,
    guild: i64,
    by: i64,
    alert: &str,
    action: &str,
) -> anyhow::Result<()> {
    let payload = serde_json::json!({"by": by.to_string(), "alert": alert, "action": action});
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    crate::jobs::enqueue(db, guild, OWNER_NOTICE_JOB, payload, now).await?;
    Ok(())
}

/// Whether an anti-nuke case is open on `guild` now (anti-nuke acted in the last
/// [`NUKE_CASE_SECS`]). Then only the Owner and Extra Owners may end panic mode early (owner
/// decision 2026-12-09, question 4).
pub async fn nuke_case_open(db: &PgPool, guild: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM nuke_incidents WHERE guild_id = $1
           AND updated_at > now() - make_interval(secs => $2))",
    )
    .bind(guild)
    .bind(NUKE_CASE_SECS as f64)
    .fetch_one(db)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs only when DATABASE_URL points at a scratch Postgres. Each state shows on its own, and a
    /// calm server has none.
    #[tokio::test]
    async fn each_protection_state_is_seen_and_a_calm_server_has_none() {
        let Ok(url) = crate::db::test_url() else {
            return;
        };
        let db = crate::db::connect(&url).await.unwrap();
        let g: i64 = 7_190_000_000 + std::process::id() as i64;
        let clean = |db: PgPool| async move {
            for q in [
                "DELETE FROM scheduled_jobs WHERE guild_id = $1",
                "DELETE FROM lock_snapshots WHERE guild_id = $1",
                "DELETE FROM nuke_incidents WHERE guild_id = $1",
            ] {
                sqlx::query(q).bind(g).execute(&db).await.unwrap();
            }
        };
        clean(db.clone()).await;
        assert_eq!(why(&db, g).await.unwrap(), None);
        let job = |kind: &'static str, payload: serde_json::Value| {
            let db = db.clone();
            async move {
                sqlx::query(
                    "INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at) VALUES ($1, $2, $3, now())",
                )
                .bind(g)
                .bind(kind)
                .bind(payload)
                .execute(&db)
                .await
                .unwrap();
            }
        };
        let far = i64::MAX / 2;
        for (kind, payload, want) in [
            ("panic_end", serde_json::json!({}), Why::Panic),
            ("nuke_revert", serde_json::json!({}), Why::NukeRevert),
            ("backup_load", serde_json::json!({}), Why::BackupLoad),
            ("lock", serde_json::json!({"kind": "server"}), Why::Lock),
            ("raid_end", serde_json::json!({"until_ms": far}), Why::Raid),
            (
                "voice_raid_end",
                serde_json::json!({"until_ms": far}),
                Why::Raid,
            ),
        ] {
            job(kind, payload).await;
            assert_eq!(why(&db, g).await.unwrap(), Some(want), "{kind}");
            clean(db.clone()).await;
        }
        // A lock of one channel is no lock of the server, queued or on.
        job(
            "lock",
            serde_json::json!({"kind": "channel", "channel": "5"}),
        )
        .await;
        for (key, kind) in [
            ("Some(Channel(5))", r#"{"kind": {"Channel": 5}}"#),
            ("Some(Server)", r#"{"kind": "Server"}"#),
        ] {
            sqlx::query("INSERT INTO lock_snapshots (guild_id, kind, snapshot, state) VALUES ($1, $2, $3::jsonb, 'locked')")
                .bind(g)
                .bind(key)
                .bind(kind)
                .execute(&db)
                .await
                .unwrap();
            let want = (key == "Some(Server)").then_some(Why::Lock);
            assert_eq!(why(&db, g).await.unwrap(), want, "{key}");
        }
        clean(db.clone()).await;
        // An unlock still writes the old access back. One that nothing works on any more (its bot
        // stopped, the database went away) counts for an hour only, also for an old lock.
        for (kind, ago, want) in [
            (
                r#"{"kind": "Server", "unlocking_at": %}"#,
                60,
                Some(Why::Lock),
            ),
            (r#"{"kind": "Server", "unlocking_at": %}"#, 3700, None),
            (r#"{"kind": {"Channel": 5}, "unlocking_at": %}"#, 60, None),
        ] {
            let at = chrono::Utc::now().timestamp() - ago;
            sqlx::query("INSERT INTO lock_snapshots (guild_id, kind, snapshot, state, created_at) VALUES ($1, 'k', $2::jsonb, 'unlocking', now() - interval '9 days')")
                .bind(g)
                .bind(kind.replace('%', &at.to_string()))
                .execute(&db)
                .await
                .unwrap();
            assert_eq!(why(&db, g).await.unwrap(), want, "{kind} {ago}");
            clean(db.clone()).await;
        }
        // A raid whose time is over, waiting for its report, protects nothing.
        job("raid_end", serde_json::json!({"until_ms": 1})).await;
        assert_eq!(why(&db, g).await.unwrap(), None);
        clean(db.clone()).await;
        // A case counts from its last action: an old case with a new action is open.
        sqlx::query(
            "INSERT INTO nuke_incidents (guild_id, case_id, data, created_at, updated_at)
             VALUES ($1, 'c', '{}', now() - interval '1 hour', now())",
        )
        .bind(g)
        .execute(&db)
        .await
        .unwrap();
        assert_eq!(why(&db, g).await.unwrap(), Some(Why::NukeCase));
        sqlx::query("UPDATE nuke_incidents SET updated_at = now() - interval '11 minutes' WHERE guild_id = $1")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(why(&db, g).await.unwrap(), None);
        clean(db).await;
    }
}
