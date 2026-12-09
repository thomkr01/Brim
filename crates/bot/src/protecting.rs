//! The bot's side of the one "Brim is protecting this server now" rule
//! (`brim_core::protect::why`). The bot's memory knows a raid, panic mode and anti-nuke work before
//! their rows reach the database, so it is read first; it never answers "safe" on its own.
use crate::app::App;
use brim_core::protect::Why;
use twilight_model::id::{marker::GuildMarker, Id};

/// Why Brim protects the server now, or None. Every write that is not protection asks this first.
pub(crate) async fn now(app: &App, gid: Id<GuildMarker>) -> anyhow::Result<Option<Why>> {
    if let Some(w) = in_memory(app, gid.get()) {
        return Ok(Some(w));
    }
    Ok(brim_core::protect::why(&app.pool, gid.get() as i64).await?)
}

/// As [`now`], for a place that cannot wait or fail: a failed read counts as protecting, so
/// nothing is changed on a doubt.
pub(crate) async fn now_or_doubt(app: &App, gid: Id<GuildMarker>) -> Option<Why> {
    now(app, gid).await.unwrap_or_else(|e| {
        tracing::warn!(?e, guild = gid.get(), "reading the protection state failed");
        Some(Why::Lock)
    })
}

/// The server may be saved as the newest backup now (`Why::backup_ok`): the memory and the
/// database both read, as a raid in memory must not hide a lock in the database.
pub(crate) async fn backup_ok(app: &App, gid: Id<GuildMarker>) -> anyhow::Result<bool> {
    if !Why::backup_ok(in_memory(app, gid.get())) {
        return Ok(false);
    }
    Ok(Why::backup_ok(
        brim_core::protect::why(&app.pool, gid.get() as i64).await?,
    ))
}

fn in_memory(app: &App, g: u64) -> Option<Why> {
    let now = crate::automod::now_ms();
    let raid = app
        .raids
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&g)
        .is_some_and(|r| r.active(now))
        || app
            .voice_raids
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&g)
            .is_some_and(|r| r.active(now));
    if app
        .panic_runs
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(&g)
    {
        Some(Why::Panic)
    } else if app
        .nuke_runs
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .keys()
        .any(|k| k.0 == g)
    {
        Some(Why::NukeRevert)
    } else if app
        .nukes
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(&g)
        .is_some_and(|(_, at)| at.elapsed() < crate::antinuke::NUKE_GAP)
    {
        Some(Why::NukeCase)
    } else {
        raid.then_some(Why::Raid)
    }
}
