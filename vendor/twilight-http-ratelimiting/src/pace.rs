//! Brim patch: this file is not part of the upstream crate. It holds what Brim adds to it:
//! how an answer of Discord is read, which requests are of one kind, what goes first after a
//! wait of the whole bot, and when a long wait goes back to the caller.

use crate::{Endpoint, Method, RateLimitHeaders};
use tokio::sync::{mpsc::UnboundedSender, oneshot};
use std::{
    future::Future,
    hash::{DefaultHasher, Hash, Hasher},
    sync::OnceLock,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

/// Called with the status of each answer that Discord counts as an invalid request.
pub static ON_INVALID: OnceLock<fn(u16)> = OnceLock::new();

tokio::task_local! {
    /// The longest wait the running task takes in place.
    static MAX_WAIT: Duration;
    /// The work that may run again after a lost answer.
    static ONCE: i64;
}

/// Runs `f`, work with this number that runs again when an answer is lost. A message that it sends
/// again with the same content goes with the same nonce: for a few minutes, Discord then answers
/// with the message that is there.
pub async fn once<F: Future>(work: i64, f: F) -> F::Output {
    ONCE.scope(work, f).await
}

/// The number that [`once`] gave the running task.
pub fn work() -> Option<i64> {
    ONCE.try_with(|work| *work).ok()
}

/// Seconds in which Discord knows a nonce, and more.
const LAST_TRY: u64 = 600;

/// The body of this request with a nonce, when it sends a message in [`once`]. A body with files
/// has none.
pub fn with_nonce(post: bool, path: &str, body: &[u8]) -> Option<Vec<u8>> {
    let work = work()?;
    let parts: Vec<&str> = path.trim_matches(['/', '?']).split('/').collect();
    let ["channels", channel, "messages"] = parts[..] else {
        return None;
    };
    let rest = body.strip_prefix(b"{").filter(|_| post)?;
    let own = b"\"nonce\":";
    if rest.first() != Some(&b'"') || rest.windows(own.len()).any(|w| w == own) {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    (work, channel).hash(&mut hasher);
    // A log holds the time it is written, and the next try has a later one. Any other time counts:
    // two messages can differ in it alone.
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut times = body;
    while let Some(at) = times.windows(3).position(|w| w == b"<t:") {
        let (text, time) = times.split_at(at + 3);
        text.hash(&mut hasher);
        let end = time.iter().take_while(|b| b.is_ascii_digit()).count();
        let at = std::str::from_utf8(&time[..end]).ok();
        let at = at.and_then(|t| t.parse::<u64>().ok()).unwrap_or(0);
        if !(now.saturating_sub(LAST_TRY)..=now).contains(&at) {
            at.hash(&mut hasher);
        }
        times = &time[end..];
    }
    times.hash(&mut hasher);
    let mut out = format!(
        r#"{{"enforce_nonce":true,"nonce":"{}","#,
        hasher.finish()
    )
    .into_bytes();
    out.extend_from_slice(rest);
    Some(out)
}

/// Runs `f`; a request in it that Discord holds for longer than `max` ends with that time instead
/// of waiting. Requests of tasks that `f` spawns still wait.
pub async fn hand_back<F: Future>(max: Duration, f: F) -> F::Output {
    MAX_WAIT.scope(max, f).await
}

/// The longest wait of the running task, if [`hand_back`] set one.
pub fn max_wait() -> Option<Duration> {
    MAX_WAIT.try_with(|max| *max).ok()
}

/// What an answer says about Discord's limits.
#[derive(Clone, Debug)]
pub enum Answer {
    /// Not a rate limit: the limit of its kind, if the answer names one.
    Open(Option<RateLimitHeaders>),
    /// 429 for this kind of request.
    Refused {
        /// The limit of its kind. With requests remaining, a limit inside it was hit (a channel's
        /// name, for example): only this request waits.
        headers: Option<RateLimitHeaders>,
        /// Time until the request can go.
        wait: Duration,
    },
    /// 429 for every request.
    Blocked {
        /// Time until a request can go.
        wait: Duration,
        /// Interaction answers are blocked too: the address is, not only the bot.
        all: bool,
    },
}

impl Answer {
    /// Reads an answer from its status and headers (lowercase names).
    pub fn read<'a>(status: u16, header: impl Fn(&str) -> Option<&'a str>) -> Self {
        let secs = |name: &str| {
            let n = header(name)?.parse::<f64>().ok()?;
            // "NaN" parses. A week is far past any wait Discord names.
            n.is_finite().then(|| n.clamp(0.0, 604_800.0))
        };
        let scope = header(RateLimitHeaders::SCOPE);
        let limited = status == 429;
        if matches!(status, 401 | 403) || limited && scope != Some("shared") {
            if let Some(f) = ON_INVALID.get() {
                f(status);
            }
        }
        let reset_after = secs(RateLimitHeaders::RESET_AFTER);
        let headers = || {
            Some(RateLimitHeaders {
                bucket: header(RateLimitHeaders::BUCKET)?.as_bytes().to_vec(),
                limit: header(RateLimitHeaders::LIMIT)?.parse().ok()?,
                remaining: header(RateLimitHeaders::REMAINING)?.parse().ok()?,
                reset_at: Instant::now() + Duration::from_secs_f64(reset_after?),
            })
        };
        // Discord names the scope only on a 429.
        if !limited {
            return Self::Open(headers());
        }
        let retry = secs("retry-after");
        if scope == Some("global")
            || header("x-ratelimit-global").is_some()
            || scope.is_none() && header(RateLimitHeaders::BUCKET).is_none()
        {
            return Self::Blocked {
                wait: Duration::from_secs_f64(retry.unwrap_or(1.0).max(1.0)),
                all: scope.is_none() && header("x-ratelimit-global").is_none(),
            };
        }
        let mut headers = headers();
        let used_up = headers.as_ref().is_some_and(|h| h.remaining == 0);
        let wait = match (retry, reset_after) {
            // Retry-After is in whole seconds: the reset of a used up limit is the exact time.
            (Some(retry), Some(reset)) if used_up && retry <= reset + 1.0 => reset,
            (Some(retry), _) => retry,
            (None, reset) => reset.unwrap_or(1.0),
        };
        let wait = Duration::from_secs_f64(wait);
        if let Some(h) = headers.as_mut().filter(|_| used_up) {
            h.reset_at = Instant::now() + wait;
        }
        Self::Refused { headers, wait }
    }

    /// How long the request itself has to wait before it asks for a new permit. `None`: the
    /// limiter holds it.
    pub fn own_wait(&self, endpoint: &Endpoint) -> Option<Duration> {
        let held = match self {
            Self::Open(_) => return None,
            // An interaction answer has no queue that could hold it.
            Self::Refused { headers, .. } => {
                !endpoint.path.starts_with("interactions/")
                    && headers.as_ref().is_some_and(|h| h.remaining == 0)
            }
            Self::Blocked { all, .. } => *all || !endpoint.is_interaction(),
        };
        self.wait().filter(|_| !held)
    }

    /// The wait of a 429.
    pub fn wait(&self) -> Option<Duration> {
        match self {
            Self::Open(_) => None,
            Self::Refused { wait, .. } | Self::Blocked { wait, .. } => Some(*wait),
        }
    }
}

/// Discord's epoch in milliseconds.
const EPOCH_MS: u64 = 1_420_070_400_000;

/// The kind of request: ids after the top-level resource do not make a new kind, so what one
/// answer says holds for the next member or message too.
pub(crate) fn kind(mut endpoint: Endpoint) -> Endpoint {
    let parts: Vec<&str> = endpoint.path.split('/').collect();
    let top = match parts[0] {
        "channels" | "guilds" => 2,
        "webhooks" => 3,
        _ => 1,
    };
    let delete = endpoint.method == Method::Delete;
    let path: Vec<&str> = parts
        .iter()
        .enumerate()
        .map(|(i, part)| match (i, i.checked_sub(1).map(|p| parts[p])) {
            (i, _) if i < top => part,
            (_, Some("reactions")) => ":emoji",
            (_, Some("invites")) => ":code",
            // Discord limits deletes by the age of the message.
            (3, Some("messages")) if delete && parts.len() == 4 => age(part),
            _ if !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) => ":id",
            _ => part,
        })
        .collect();
    endpoint.path = path.join("/");
    endpoint
}

/// The age group of a message id.
fn age(id: &str) -> &'static str {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX));
    let sent = (id.parse::<u64>().unwrap_or(0) >> 22) + EPOCH_MS;
    match now.saturating_sub(sent) / 1000 {
        0..10 => ":new",
        10..1_209_600 => ":id",
        _ => ":old",
    }
}

/// What one program leaves of Discord's limits.
#[derive(Clone, Copy, Debug)]
pub struct Rules {
    /// Requests of the global limit that normal work leaves free for people who wait and for what
    /// protects a server.
    pub free: u16,
    /// Requests of this kind that this program leaves to another one with the same token.
    pub leave: fn(&Endpoint) -> u16,
}

impl Rules {
    /// Leaves this many requests of the global limit to protection, and nothing to others.
    pub fn free(free: u16) -> Self {
        Self {
            free,
            leave: |_| 0,
        }
    }

    /// How many requests can have gone in the last period when this one goes.
    pub(crate) fn share(&self, endpoint: &Endpoint, limit: u16) -> u16 {
        match turn(endpoint) {
            2 => limit.saturating_sub(self.free).max(1),
            _ => limit,
        }
    }
}

/// A wait that Discord asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct Held {
    /// The kind of request and Discord's name of its limit. `None`: every request.
    pub kind: Option<(Endpoint, Vec<u8>)>,
    /// Interaction answers wait too: the address is blocked, not only the bot.
    pub all: bool,
    /// When it ends.
    pub until: Instant,
}

/// A shorter wait is over before another program can use it.
const WORTH_TELLING: Duration = Duration::from_secs(2);

impl Held {
    /// Whether another program should know: not the short ones, and not a webhook, whose path
    /// holds its secret.
    pub(crate) fn worth_telling(&self) -> bool {
        let secret = |e: &Endpoint| e.path.starts_with("webhooks") || e.is_interaction();
        self.until > Instant::now() + WORTH_TELLING && !self.kind.as_ref().is_some_and(|(e, _)| secret(e))
    }
}

/// A message to the limiter that asks for no request.
#[derive(Debug)]
pub(crate) enum Note {
    Heard(Held),
    Watch(UnboundedSender<Held>),
    Wait(Endpoint, oneshot::Sender<Duration>),
}

/// Order when the whole bot has to wait: people who wait for an answer, then what protects a
/// server, then the rest.
pub(crate) fn turn(endpoint: &Endpoint) -> u8 {
    use Method::{Delete, Get, Patch};
    let parts: Vec<&str> = endpoint.path.split('/').collect();
    let m = endpoint.method;
    match parts[..] {
        ["interactions", ..] => 0,
        ["webhooks", .., "@original"] => 0,
        [
            "guilds",
            _,
            "bans" | "bulk-ban" | "auto-moderation" | "incident-actions",
            ..,
        ] => 1,
        ["guilds", _, "members", _] if m != Method::Put => 1,
        ["guilds", _, "members", _, "roles", _] if m == Delete => 1,
        ["guilds", _, "roles", _] if m != Get => 1,
        ["guilds", _] if m == Patch => 1,
        ["channels", _] if m != Get => 1,
        ["channels", _, "permissions", _] => 1,
        ["channels", _, "messages", _] if m == Delete => 1,
        ["channels", _, "messages", "bulk-delete"] => 1,
        _ => 2,
    }
}
