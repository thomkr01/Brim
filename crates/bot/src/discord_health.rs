//! Discord's invalid-request limit: past 10,000 answers of 401, 403 or 429 in 10 minutes,
//! Cloudflare blocks the bot's address for about an hour, in every server. One counter for the
//! whole process. Past a soft limit Brim sends no Join Gate DMs; a server that keeps refusing
//! one punishment (kick, ban or timeout) gets no more of that one until the window ends; a raid
//! checks once that Brim may take its action. A server that keeps refusing shows an Overview row (table `discord_refusals`).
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
pub(crate) const SERVER_LIMIT: u64 = 100;

#[derive(Default)]
struct Window {
    /// Start of the window (unix secs).
    start: i64,
    invalid: u64,
    /// Refusals (401, 403) per server and punishment (its permission bit).
    servers: HashMap<(u64, u64), u64>,
    /// Punishments a raid found Brim may not send in a server, per permission bit: until (secs).
    no_punish: HashMap<(u64, u64), i64>,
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

/// Counts every invalid answer from now on, also those the client tries again by itself.
pub fn count_all() {
    let _ = twilight_http_ratelimiting::pace::ON_INVALID.set(|_| {
        INVALID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        if let Some(w) = window().as_mut() {
            w.invalid += 1;
        }
    });
}

/// Notes a failed punishment in a server. True when this answer made the server reach its limit
/// for that punishment (the caller writes the Overview row once).
pub fn note(gid: u64, action: Action, e: &anyhow::Error) -> bool {
    let status = e
        .downcast_ref::<twilight_http::Error>()
        .and_then(crate::http_err::status);
    // A 429 is Discord's pace, not a refusal by the server.
    let (Some((bit, _)), Some(401 | 403)) = (needs(action), status) else {
        return false;
    };
    let mut w = window();
    let w = w.as_mut().expect("window is set");
    let n = w.servers.entry((gid, bit)).or_default();
    *n += 1;
    *n == SERVER_LIMIT
}

/// Sends a punishment, unless the server keeps refusing it, and counts a refusal of it.
pub(crate) async fn counted<T, E: Into<anyhow::Error>>(
    app: &App,
    gid: u64,
    action: Action,
    call: impl std::future::IntoFuture<Output = Result<T, E>>,
) -> anyhow::Result<T> {
    if refusing(gid, action) {
        return Err(Refusing.into());
    }
    let done = call.into_future().await.map_err(Into::into);
    if let Err(e) = &done {
        if note(gid, action, e) {
            tell(app, gid).await;
        }
    }
    done
}

/// Past the soft limit: skip what can wait, such as DMs.
pub fn busy() -> bool {
    window().as_ref().is_some_and(|w| w.invalid >= SOFT_LIMIT)
}

/// Brim sends this punishment to this server not now: the server kept refusing it, or a raid
/// found Brim lacks its permission. Other punishments still go out.
pub fn refusing(gid: u64, action: Action) -> bool {
    let Some((bit, _)) = needs(action) else {
        return false;
    };
    let now = now_secs();
    window().as_ref().is_some_and(|w| {
        w.servers
            .get(&(gid, bit))
            .is_some_and(|n| *n >= SERVER_LIMIT)
            || w.no_punish.get(&(gid, bit)).is_some_and(|u| *u > now)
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

/// Whether Brim has the permission this action needs.
pub(crate) fn permitted(info: &crate::hierarchy::GuildInfo, action: Action) -> bool {
    needs(action).is_none_or(|(bit, _)| info.bot_perms & (bit | (1 << 3)) != 0)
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
        w.no_punish.insert((gid.get(), bit), until);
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

    /// Discord counts 401, 403 and 429, but not the 429 of a limit all bots share.
    #[test]
    fn every_invalid_answer_counts_once() {
        use std::sync::atomic::Ordering::Relaxed;
        use twilight_http_ratelimiting::pace::Answer;
        count_all();
        count_all();
        let shared = |name: &str| (name == "x-ratelimit-scope").then_some("shared");
        let before = INVALID.load(Relaxed);
        for status in [200, 401, 403, 404, 429] {
            Answer::read(status, |_| None);
        }
        Answer::read(429, shared);
        // Other tests of this binary can count at the same time.
        assert!(INVALID.load(Relaxed) >= before + 3);
        assert!(in_window() >= 3);
    }

    #[test]
    fn a_server_that_keeps_refusing_is_skipped() {
        let g = 9_100_000_000;
        assert!(!refusing(g, Action::Ban));
        if let Some(w) = window().as_mut() {
            w.servers.insert((g, 1 << 2), SERVER_LIMIT);
        }
        assert!(refusing(g, Action::Ban));
        assert!(
            !refusing(g, Action::Kick),
            "only the refused punishment stops"
        );
        assert!(!refusing(g + 1, Action::Ban));
    }

    /// Every punishment Brim sends by itself goes through [`counted`] or `bans::ban`, or is one
    /// of the calls listed here with the reason why not (pitfalls/join/refused-punishment-not-retried.md).
    /// A new call makes this fail.
    #[test]
    fn every_punishment_call_is_listed() {
        const MARKS: [&str; 5] = [
            ".create_ban(",
            ".bulk_guild_ban(",
            ".remove_guild_member(",
            "timeout(app,",
            "timeout_until(app,",
        ];
        // No `.rs` in the names: a quoted `verify` with a dot reads as the key of a text.
        const LISTED: &[(&str, usize)] = &[
            // Anti-nuke, one call for each attack or added app: it must always be tried.
            ("antinuke/contain", 1),
            ("antinuke/guards", 2),
            // Undo of one action: a ban and a timeout restored.
            ("antinuke/revert", 2),
            // The last two of `timeout`.
            ("automod", 5),
            // `ban` and its call for many: they look at `refusing` and count.
            ("bans", 2),
            // Staff commands (4); the warn point punishment (3, counted); `timeout`'s own call (1).
            ("commands", 8),
            ("activity", 1),
            // Counted by hand in `punish`.
            ("joingate", 2),
            // A staff command.
            ("modcmds", 1),
            ("native", 2),
            // Counted.
            ("scheduler", 1),
            ("verify", 3),
        ];
        fn walk(dir: &std::path::Path, root: &std::path::Path, out: &mut Vec<(String, usize)>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                let name = p.strip_prefix(root).unwrap().display().to_string();
                if p.is_dir() {
                    walk(&p, root, out);
                } else if name.ends_with(".rs")
                    && !name.ends_with("tests.rs")
                    && name != "test_support.rs"
                    && name != "discord_health.rs"
                {
                    let src = std::fs::read_to_string(&p).unwrap();
                    let src = src.split("#[cfg(test)]\nmod ").next().unwrap_or_default();
                    let src: String = src.split_whitespace().collect();
                    let n = MARKS.iter().map(|m| src.matches(m).count()).sum::<usize>();
                    if n > 0 {
                        out.push((name.trim_end_matches(".rs").to_string(), n));
                    }
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut found = Vec::new();
        walk(&root, &root, &mut found);
        found.sort();
        let mut listed: Vec<_> = LISTED.iter().map(|(f, n)| (f.to_string(), *n)).collect();
        listed.sort();
        assert_eq!(
            found, listed,
            "a punishment call was added or removed. Send an automatic one through \
             discord_health::counted or bans::ban, then set the list"
        );
    }
}
