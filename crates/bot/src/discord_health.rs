//! Discord's invalid-request limit: past 10,000 answers of 401, 403 or 429 in 10 minutes,
//! Cloudflare blocks the bot's address for about an hour, in every server. One counter for the
//! whole process. Past a soft limit Brim sends no Join Gate DMs; a server that keeps refusing
//! Brim's punishments gets none until the window ends; a raid checks once that Brim may remove
//! members. A server that keeps refusing shows an Overview row (table `discord_refusals`).
use std::{
    collections::HashMap,
    sync::{Mutex, MutexGuard},
};

use brim_automod::join::Action;
use twilight_model::id::{marker::GuildMarker, Id};

use crate::app::{now_secs, App};

/// Counts are kept per 10 minutes, as Discord counts them.
const WINDOW_SECS: i64 = 600;
/// Half of Discord's limit: past it Brim skips what can wait (DMs).
const SOFT_LIMIT: u64 = 5_000;
/// Refused calls in one server within the window before Brim stops sending them there.
const SERVER_LIMIT: u64 = 100;

#[derive(Default)]
struct Window {
    /// Start of the window (unix secs).
    start: i64,
    invalid: u64,
    /// Refusals (401, 403) per server.
    servers: HashMap<u64, u64>,
    /// Servers where a raid found Brim may not remove members: (until, secs).
    no_punish: HashMap<u64, i64>,
}

static NOW: Mutex<Option<Window>> = Mutex::new(None);
/// Every invalid answer since the start, for the metrics.
pub static INVALID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn window() -> MutexGuard<'static, Option<Window>> {
    let mut w = NOW.lock().unwrap_or_else(|p| p.into_inner());
    let now = now_secs();
    if w.as_ref().is_none_or(|w| now - w.start >= WINDOW_SECS) {
        let no_punish = w.take().map(|w| w.no_punish).unwrap_or_default();
        *w = Some(Window {
            start: now,
            no_punish: no_punish.into_iter().filter(|(_, u)| *u > now).collect(),
            ..Window::default()
        });
    }
    w
}

/// Notes a failed Discord call. True when this answer made the server reach its limit (the
/// caller writes the Overview row once).
pub fn note(gid: Option<u64>, e: &anyhow::Error) -> bool {
    e.downcast_ref::<twilight_http::Error>()
        .is_some_and(|e| note_http(gid, e))
}

/// [`note`] for a twilight error.
pub fn note_http(gid: Option<u64>, e: &twilight_http::Error) -> bool {
    let Some(status) = crate::http_err::status(e).filter(|s| matches!(s, 401 | 403 | 429)) else {
        return false;
    };
    INVALID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut w = window();
    let w = w.as_mut().expect("window is set");
    w.invalid += 1;
    // A 429 is Discord's pace, not a refusal by the server.
    match gid.filter(|_| status != 429) {
        Some(g) => {
            let n = w.servers.entry(g).or_default();
            *n += 1;
            *n == SERVER_LIMIT
        }
        None => false,
    }
}

/// Past the soft limit: skip what can wait, such as DMs.
pub fn busy() -> bool {
    window().as_ref().is_some_and(|w| w.invalid >= SOFT_LIMIT)
}

/// Brim sends no punishment to this server now: it kept refusing them, or a raid found Brim may
/// not remove members.
pub fn refusing(gid: u64) -> bool {
    let now = now_secs();
    window().as_ref().is_some_and(|w| {
        w.servers.get(&gid).is_some_and(|n| *n >= SERVER_LIMIT)
            || w.no_punish.get(&gid).is_some_and(|u| *u > now)
    })
}

/// The error of a punishment Brim did not send ([`refusing`]). It counts as a refusal, so it is
/// not tried again.
#[derive(Debug)]
pub struct Refusing;

impl std::fmt::Display for Refusing {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Discord keeps refusing Brim's calls in this server, so none is sent for now")
    }
}

impl std::error::Error for Refusing {}

/// Writes the Overview row of a server that keeps refusing Brim's calls.
pub async fn tell(app: &App, gid: u64) {
    let r = sqlx::query(
        "INSERT INTO discord_refusals (guild_id, at) VALUES ($1, now())
         ON CONFLICT (guild_id) DO UPDATE SET at = now()",
    )
    .bind(gid as i64)
    .execute(&app.pool)
    .await;
    if let Err(e) = r {
        tracing::warn!(?e, gid, "saving the refused calls row failed");
    }
}

/// The Discord permission an action needs: Kick Members, Ban Members or Moderate Members.
fn needs(action: Action) -> Option<(u64, &'static str)> {
    match action {
        Action::Kick => Some((1 << 1, "Kick Members")),
        Action::Ban => Some((1 << 2, "Ban Members")),
        Action::Timeout(_) => Some((1 << 40, "Timeout Members")),
        _ => None,
    }
}

/// Once per raid: whether Brim may take the raid's action. When not, the raid sends no
/// punishment until `until` (unix secs) and the permission it lacks is returned for the log.
pub async fn raid_check(
    app: &App,
    gid: Id<GuildMarker>,
    action: Action,
    until: i64,
) -> Option<&'static str> {
    let (bit, name) = needs(action)?;
    let read = async {
        let info = app.guild_info(gid).await?;
        let me = app.http.guild_member(gid, app.me).await?.model().await?;
        let everyone = info.role_perms.get(&gid.cast()).copied().unwrap_or(0);
        anyhow::Ok(
            me.roles
                .iter()
                .filter_map(|r| info.role_perms.get(r))
                .fold(everyone, |a, p| a | p),
        )
    };
    // A failed read is no proof: punishments go out.
    let perms = read.await.ok()?;
    if perms & (bit | (1 << 3)) != 0 {
        return None;
    }
    if let Some(w) = window().as_mut() {
        w.no_punish.insert(gid.get(), until);
    }
    tell(app, gid.get()).await;
    Some(name)
}

/// The number of invalid answers in the current window, for the metrics.
pub fn in_window() -> u64 {
    window().as_ref().map_or(0, |w| w.invalid)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_keeps_refusing_is_skipped() {
        let g = 9_100_000_000;
        assert!(!refusing(g));
        if let Some(w) = window().as_mut() {
            w.servers.insert(g, SERVER_LIMIT);
        }
        assert!(refusing(g));
        assert!(!refusing(g + 1));
    }
}
