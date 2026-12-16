//! Audit log entries: seen once, saved when handled, and replayed after downtime.
use anyhow::Result;
use twilight_model::id::{marker::GuildMarker, Id};

use crate::app::App;

/// True the first time an audit entry is seen this run, false for one already handled: the live
/// event and the catch-up can bring the same entry, and anti-nuke must count it once.
/// Memory only; `done_audit` saves it for a restart after it was handled.
pub fn saw_audit(app: &App, guild: u64, id: u64) -> Option<InFlight<'_>> {
    let mut recent = app.audit_recent.lock().unwrap();
    let ids = recent.entry(guild).or_default();
    if ids.contains(&id) {
        return None;
    }
    // Larger than a whole catch-up plus the live entries meanwhile (CATCH_UP_MAX + 100).
    if ids.len() >= 2500 {
        ids.pop_front();
    }
    ids.push_back(id);
    app.audit_inflight
        .lock()
        .unwrap()
        .entry(guild)
        .or_default()
        .insert(id, std::time::Instant::now());
    let mut last = app.last_audit.lock().unwrap();
    let l = last.entry(guild).or_default();
    *l = (*l).max(id);
    Some(InFlight { app, guild, id })
}

/// An audit entry being handled: `flush_audit` saves nothing past it until this drops, when its
/// handling ends or its task panics.
pub struct InFlight<'a> {
    app: &'a App,
    guild: u64,
    id: u64,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        if let Ok(mut m) = self.app.audit_inflight.lock() {
            if let Some(f) = m.get_mut(&self.guild) {
                f.remove(&self.id);
            }
        }
    }
}

/// After anti-nuke handled an entry: records it in `audit_handled`, so no catch-up runs it again
/// (a distinct row per entry, no shared row lock), then `done_audit`. Not recorded for the bot's
/// own entry, which anti-nuke skips. With anti-nuke off the guards still undo (11-13), so a
/// replay must not set back a change made after it.
pub async fn handled_audit(
    app: &App,
    guild: u64,
    e: &twilight_model::guild::audit_log::AuditLogEntry,
) {
    let id = e.id.get();
    if e.user_id == Some(app.me) {
        return done_audit(app, guild, id);
    }
    let kept = sqlx::query(
        "INSERT INTO audit_handled (guild_id, audit_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(guild as i64)
    .bind(id as i64)
    .execute(&app.pool)
    .await;
    if let Err(e) = kept {
        tracing::warn!(?e, "recording a handled audit entry failed");
    }
    done_audit(app, guild, id);
}

/// Queues a handled entry's id for `audit_seen`. The write is batched by
/// `flush_audit`, so a nuke's entries never wait on that row's lock.
pub fn done_audit(app: &App, guild: u64, id: u64) {
    let mut m = app.audit_done.lock().unwrap();
    let d = m.entry(guild).or_default();
    *d = (*d).max(id);
}

/// Writes the queued last audit ids. A failed write is queued again; it only means a restart
/// reads from an older entry, which the catch-up handles.
pub async fn flush_audit(app: &App) {
    let done = std::mem::take(&mut *app.audit_done.lock().unwrap());
    for (guild, id) in done {
        // Never past an older entry still being handled, nor past an unread gap: a restart
        // reads from here, and `action_log.audit_id` skips what was already counted.
        // `InFlight` clears its id, a panic included; the expiry only bounds a leak.
        let inflight = app
            .audit_inflight
            .lock()
            .unwrap()
            .get_mut(&guild)
            .and_then(|f| {
                f.retain(|_, at| at.elapsed() < std::time::Duration::from_secs(1800));
                f.keys().next().copied()
            });
        let pinned = app.audit_pinned.lock().unwrap().get(&guild).copied();
        let safe = [Some(id), inflight.map(|i| i - 1), pinned]
            .into_iter()
            .flatten()
            .min()
            .unwrap_or(id);
        if safe < id {
            // Kept for the next flush, once the older entry is done or the gap read.
            done_audit(app, guild, id);
        }
        let id = safe;
        let kept = sqlx::query(
            "INSERT INTO audit_seen (guild_id, last_id) VALUES ($1, $2)
             ON CONFLICT (guild_id) DO UPDATE SET last_id = GREATEST(audit_seen.last_id, EXCLUDED.last_id)",
        )
        .bind(guild as i64)
        .bind(id as i64)
        .execute(&app.pool)
        .await;
        if let Err(e) = kept {
            tracing::warn!(?e, "saving the last audit entry failed");
            done_audit(app, guild, id);
        }
    }
}

/// Background: `flush_audit` every 2 s.
pub async fn flush_audit_loop(app: std::sync::Arc<App>, mut pause: crate::stop::Pause) {
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(2));
    // A taken batch is saved before the stop: `flush_audit` empties the map before it writes.
    while pause.wait(tick.tick()).await.is_some() {
        flush_audit(&app).await;
    }
}

/// Startup, before the gateway: the last audit entry seen per guild before the restart, so the
/// first `Ready` reads what came in while the bot was down.
pub async fn load_audit_seen(app: &App) -> Result<()> {
    let rows: Vec<(i64, i64)> = sqlx::query_as("SELECT guild_id, last_id FROM audit_seen")
        .fetch_all(&app.pool)
        .await?;
    app.last_audit
        .lock()
        .unwrap()
        .extend(rows.into_iter().map(|(g, l)| (g as u64, l as u64)));
    Ok(())
}

/// How many entries one catch-up reads at most. A nuke trips long before; past it, staff are told.
const CATCH_UP_MAX: usize = 1000;

/// `catch_up_audit` for each guild, the failed ones tried again 5 times over about 2.5 minutes.
/// When all fail, staff are told the gap was not checked, instead of a log line only.
pub(crate) async fn catch_up_retrying(app: &App, mut todo: Vec<(u64, u64)>) {
    for wait in [5, 10, 20, 40, 80, 0] {
        let mut failed = Vec::new();
        for (g, last) in todo {
            if let Err(e) = catch_up_audit(app, Id::new(g), last).await {
                tracing::warn!(?e, guild = g, "catching up on the audit log failed");
                failed.push((g, last));
            }
        }
        if failed.is_empty() {
            return;
        }
        if wait == 0 {
            for (g, _) in failed {
                // Declared unchecked: holding the saved id back for it would replay days of entries.
                app.audit_pinned.lock().unwrap().remove(&g);
                gap_alert(
                    app,
                    Id::new(g),
                    "Brim could not read the audit log after a restart or reconnect",
                )
                .await;
            }
            return;
        }
        tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
        todo = failed;
    }
}

async fn gap_alert(app: &App, gid: Id<GuildMarker>, why: &str) {
    let log = brim_logging::overlay::security_log(
        "Anti Nuke",
        "log.anti_nuke.audit_gap",
        &[("reason", why)],
    );
    if let Err(e) =
        crate::events::send_log(app, gid.get(), brim_logging::LogKind::AntiNuke, log).await
    {
        tracing::warn!(?e, "audit gap alert failed");
    }
}

/// Runs every audit entry handler on the entries after `last`, oldest first. Pages back from the newest with
/// `before`, which Discord always returns newest first, until it reaches `last` or
/// `CATCH_UP_MAX`; past the cap the newest entries are read and staff are told.
pub(crate) async fn catch_up_audit(app: &App, gid: Id<GuildMarker>, last: u64) -> Result<()> {
    let mut all = Vec::new();
    let mut before = None;
    let reached = loop {
        let mut req = app.http.audit_log(gid).limit(100);
        if let Some(b) = before {
            req = req.before(b);
        }
        let page = req.await?.model().await?.entries;
        let full = page.len() == 100;
        let oldest = page.iter().map(|e| e.id.get()).min();
        let done = !full || oldest.is_none_or(|o| o <= last);
        all.extend(page.into_iter().filter(|e| e.id.get() > last));
        if done {
            break true;
        }
        if all.len() >= CATCH_UP_MAX {
            break false;
        }
        before = oldest;
    };
    if !reached {
        tracing::warn!(
            guild = gid.get(),
            "more than {CATCH_UP_MAX} audit entries missed"
        );
        gap_alert(
            app,
            gid,
            &format!("More than {CATCH_UP_MAX} audit log entries were made while Brim was away"),
        )
        .await;
    }
    let entries = missed(all, last);
    // Handled before a crash or restart that lost the batched saved id; an entry counted by a
    // handling that crashed before it was recorded is in `action_log`.
    let ids: Vec<i64> = entries.iter().map(|e| e.id.get() as i64).collect();
    let handled: Vec<i64> = sqlx::query_scalar(
        "SELECT audit_id FROM audit_handled WHERE guild_id = $1 AND audit_id = ANY($2)
         UNION SELECT audit_id FROM action_log WHERE guild_id = $1 AND audit_id = ANY($2)",
    )
    .bind(gid.get() as i64)
    .bind(&ids)
    .fetch_all(&app.pool)
    .await?;
    let mut stale = 0;
    for mut e in entries {
        e.guild_id = Some(gid);
        let Some(_inflight) = saw_audit(app, gid.get(), e.id.get()) else {
            continue;
        };
        if handled.contains(&(e.id.get() as i64)) {
            done_audit(app, gid.get(), e.id.get());
            continue;
        }
        stale += usize::from(crate::antinuke::too_old(&e));
        crate::verify::given::audit_changed(app, &e);
        if let Err(err) = Box::pin(crate::events::on_audit_entry(app, &e, true)).await {
            tracing::warn!(?err, "handling a missed audit entry failed");
        }
        handled_audit(app, gid.get(), &e).await;
    }
    if stale > 0 {
        let why =
            format!("{stale} entries from the outage were older than an hour and were not counted");
        gap_alert(app, gid, &why).await;
    }
    app.audit_pinned.lock().unwrap().remove(&gid.get());
    Ok(())
}

/// The entries newer than `last`, oldest first, each once.
fn missed(
    mut entries: Vec<twilight_model::guild::audit_log::AuditLogEntry>,
    last: u64,
) -> Vec<twilight_model::guild::audit_log::AuditLogEntry> {
    entries.retain(|e| e.id.get() > last);
    entries.sort_by_key(|e| e.id);
    entries.dedup_by_key(|e| e.id);
    entries
}

#[cfg(test)]
mod tests {
    #[test]
    fn missed_entries_replay_oldest_first() {
        let e = |id: u64| -> twilight_model::guild::audit_log::AuditLogEntry {
            serde_json::from_value(
                serde_json::json!({"action_type": 22, "changes": [], "id": id.to_string()}),
            )
            .unwrap()
        };
        let got: Vec<u64> = super::missed(vec![e(9), e(5), e(7), e(3)], 5)
            .iter()
            .map(|e| e.id.get())
            .collect();
        assert_eq!(got, [7, 9]);
    }
}
