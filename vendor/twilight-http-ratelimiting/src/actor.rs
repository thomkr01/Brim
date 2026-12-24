//! Rate limiting state manager.

use crate::{
    Endpoint, GLOBAL_LIMIT_PERIOD, Grant,
    pace::{self, Answer},
};
use hashbrown::HashTable;
use std::{
    collections::{HashMap, VecDeque},
    future::poll_fn,
    hash::{BuildHasher, Hash, Hasher as _, RandomState},
    mem,
    num::NonZero,
    pin::pin,
};
use tokio::{
    sync::{
        mpsc,
        oneshot::{self, error::RecvError},
    },
    task::JoinSet,
    time::{Duration, Instant, sleep},
};
use tokio_util::time::delay_queue::{DelayQueue, Key};

/// Rate limiter hasher.
#[derive(Debug)]
struct Hasher(RandomState);

impl Hasher {
    /// Hashes a bucket and an endpoint's top-level resources.
    ///
    /// The resulting hash is globally unique.
    fn bucket(&self, bucket: &[u8], endpoint: &Endpoint) -> u64 {
        let mut hasher = self.0.build_hasher();
        endpoint.hash_resources(&mut hasher);
        bucket.hash(&mut hasher);
        hasher.finish()
    }

    /// Hashes a kind of request whose bucket is not known yet.
    // Brim patch: by kind, not by top-level resource, so kinds do not wait for each other.
    fn endpoint(&self, endpoint: &Endpoint) -> u64 {
        let mut hasher = self.0.build_hasher();
        endpoint.hash(&mut hasher);
        hasher.finish()
    }
}

/// Pending permit request state.
#[derive(Debug)]
pub struct Message {
    /// Endpoint the permit is for, mapping to a [`Queue`].
    pub endpoint: Endpoint,
    /// Completion handle.
    pub notifier: oneshot::Sender<Grant>,
    /// Brim patch: a longer wait than this goes back to the caller.
    pub max: Option<Duration>,
}

impl Message {
    /// Tells the caller the wait if it is too long for it; gives the request back if not.
    fn hand_back(self, wait: Duration) -> Option<Self> {
        if self.max.is_some_and(|max| wait > max) {
            _ = self.notifier.send(Err(wait));
            None
        } else {
            Some(self)
        }
    }
}

/// Brim patch: a wait of the whole bot. When its time is over, one request goes first; the others
/// follow when Discord takes it.
#[derive(Debug)]
struct Block {
    /// Interaction answers wait too.
    all: bool,
    /// Its time is not over.
    waiting: bool,
    /// The request that went first.
    probe: Option<u64>,
}

/// Grouped pending permits holder.
///
/// Grouping is based on previous permits' response headers: by bucket (if known) or endpoint.
///
/// May not be rate limited, in which case [`limit`], [`reset`], and [`remaining`] are unused.
///
/// [`limit`]: Self::limit
/// [`reset`]: Self::reset
/// [`remaining`]: Self::remaining
#[derive(Debug, Default)]
struct Queue {
    /// Whether the queue has a request in flight.
    in_flight: bool,
    /// List of pending permit requests.
    pending: VecDeque<Message>,
    /// Total number of permits until the queue becomes exhausted.
    limit: u16,
    /// Key mapping to an [`Instant`] when the queue resets, if rate limited.
    reset: Option<Key>,
    /// Number of remaining permits until the queue becomes exhausted.
    remaining: u16,
}

impl Queue {
    /// Whether the queue is exhausted.
    const fn is_exhasted(&self) -> bool {
        self.remaining == 0
    }

    /// Whether the queue holds its requests back by itself.
    const fn is_active(&self) -> bool {
        self.in_flight || (self.is_exhasted() && self.reset.is_some())
    }
}

impl From<VecDeque<Message>> for Queue {
    fn from(pending: VecDeque<Message>) -> Self {
        Self {
            in_flight: false,
            pending,
            limit: 0,
            reset: None,
            remaining: 0,
        }
    }
}

/// Interval at which to prune stale queues.
const GC_INTERVAL: Duration = Duration::from_secs(60 * 60 * 6);

/// Rate limiter actor runner.
#[allow(clippy::too_many_lines)]
pub async fn runner(
    global_limit: NonZero<u16>,
    rules: pace::Rules,
    mut rx: mpsc::UnboundedReceiver<(Message, Option<crate::Predicate>)>,
    mut notes: mpsc::UnboundedReceiver<pace::Note>,
) {
    let global_limit = global_limit.get();
    // Brim patch: who hears of the waits.
    let mut watchers = Vec::<mpsc::UnboundedSender<pace::Held>>::new();
    // Brim patch: the times of the requests in the last period, oldest first. A count that starts
    // again each period lets twice the limit go around its end.
    let mut recent = VecDeque::<Instant>::new();
    // A request waits for room in the period.
    let mut held = false;
    let mut global_timer = pin!(sleep(Duration::ZERO));

    // Brim patch: the buckets of each kind of request, the last one seen first. Discord can keep
    // several for one kind.
    let mut buckets = HashMap::<Endpoint, Vec<Vec<u8>>>::new();
    // The queue and number of each request in flight. Interaction answers have no queue.
    let mut in_flight = JoinSet::<(Option<u64>, u64, Endpoint, Result<Answer, RecvError>)>::new();
    let mut sent = 0_u64;

    let mut block = None::<Block>;
    let mut block_timer = pin!(sleep(Duration::ZERO));
    // Interaction answers that wait for the end of a block.
    let mut answers = VecDeque::<Message>::new();

    let mut gc_interval = pin!(sleep(GC_INTERVAL));
    let mut reset = DelayQueue::<u64>::new();
    let mut queues = HashTable::<(u64, Queue)>::new();
    let hasher = Hasher(RandomState::new());

    /// Updates global rate limit state.
    macro_rules! on_global {
        () => {
            recent.push_back(Instant::now());
            if recent.len() == usize::from(global_limit) {
                tracing::info!("globally exhausted");
            }
        };
    }

    /// Whether fewer than this many requests went in the last period. If not, the timer runs out
    /// when the oldest of them leaves it.
    macro_rules! has_room {
        ($limit:expr) => {{
            let now = Instant::now();
            while recent.front().is_some_and(|&at| now >= at + GLOBAL_LIMIT_PERIOD) {
                recent.pop_front();
            }
            let room = recent.len() < usize::from($limit);
            if let Some(&oldest) = recent.front().filter(|_| !room) {
                held = true;
                global_timer.as_mut().reset(oldest + GLOBAL_LIMIT_PERIOD);
            }
            room
        }};
    }

    /// Whether the limits of the whole bot let a request go.
    macro_rules! is_open {
        ($endpoint:expr) => {
            match &block {
                Some(b) if b.all || !$endpoint.is_interaction() => false,
                _ => $endpoint.is_interaction() || has_room!(rules.share(&$endpoint, global_limit)),
            }
        };
    }

    /// Permits a request. False if its caller is gone.
    macro_rules! permit {
        ($hash:expr, $req:expr) => {{
            let (tx, rx) = oneshot::channel();
            let (hash, req): (Option<u64>, Message) = ($hash, $req);
            let permitted = req.notifier.send(Ok(tx)).is_ok();
            if permitted {
                tracing::debug!(
                    method = req.endpoint.method.name(),
                    path = req.endpoint.path,
                    "permitted",
                );
                if !req.endpoint.is_interaction() {
                    on_global!();
                }
                sent += 1;
                let id = sent;
                in_flight.spawn(async move { (hash, id, req.endpoint, rx.await) });
            }
            permitted
        }};
    }

    /// Tries to pop a pending request off a queue.
    macro_rules! try_pop {
        ($hash:expr, $queue:ident) => {
            while $queue
                .pending
                .front()
                .is_some_and(|req| is_open!(req.endpoint))
            {
                let Some(req) = $queue.pending.pop_front() else {
                    break;
                };
                if permit!(Some($hash), req) {
                    $queue.in_flight = true;
                    break;
                }
            }
        };
    }

    /// The stopped queues with a request that could go, the most urgent first.
    macro_rules! stopped {
        () => {{
            let mut stopped: Vec<(u8, u64)> = queues
                .iter()
                .filter(|(_, queue)| !queue.is_active())
                .filter_map(|(hash, queue)| {
                    Some((pace::turn(&queue.pending.front()?.endpoint), *hash))
                })
                .collect();
            stopped.sort_by_key(|&(turn, _)| turn);
            stopped
        }};
    }

    /// Resumes all stopped queues.
    macro_rules! resume {
        () => {
            while block.is_none() {
                let Some(req) = answers.pop_front() else {
                    break;
                };
                permit!(None, req);
            }
            for (_, hash) in stopped!() {
                let (_, queue) = queues.find_mut(hash, |&(key, _)| key == hash).unwrap();
                try_pop!(hash, queue);
            }
        };
    }

    /// Sends one request after a block, if its time is over and none is on its way.
    macro_rules! probe {
        () => {
            if let Some(b) = block
                .as_mut()
                .filter(|b| !b.waiting && b.probe.is_none() && has_room!(global_limit))
            {
                while b.probe.is_none() {
                    let Some(req) = answers.pop_front() else {
                        break;
                    };
                    if permit!(None, req) {
                        b.probe = Some(sent);
                    }
                }
                for (_, hash) in stopped!() {
                    let (_, queue) = queues.find_mut(hash, |&(key, _)| key == hash).unwrap();
                    while b.probe.is_none()
                        && queue
                            .pending
                            .front()
                            .is_some_and(|req| b.all || !req.endpoint.is_interaction())
                    {
                        let Some(req) = queue.pending.pop_front() else {
                            break;
                        };
                        if permit!(Some(hash), req) {
                            queue.in_flight = true;
                            b.probe = Some(sent);
                        }
                    }
                }
            }
        };
    }

    /// The first known bucket with room, else the one that has room first.
    macro_rules! hash_of {
        ($endpoint:expr) => {
            buckets
                .get($endpoint)
                .into_iter()
                .flatten()
                .map(|bucket| hasher.bucket(bucket, $endpoint))
                .min_by_key(|&hash| {
                    let (_, queue) = queues.find(hash, |&(key, _)| key == hash)?;
                    let key = queue.reset.filter(|_| queue.is_exhasted())?;
                    Some(reset.deadline(&key))
                })
                .unwrap_or_else(|| hasher.endpoint($endpoint))
        };
    }

    /// The time until the queue has room again.
    macro_rules! exhausted {
        ($hash:expr) => {
            queues
                .find($hash, |&(key, _)| key == $hash)
                .and_then(|(_, queue)| queue.reset.filter(|_| queue.is_exhasted()))
                .map_or(Duration::ZERO, |key| {
                    reset.deadline(&key).saturating_duration_since(Instant::now())
                })
        };
    }

    /// The time until the whole bot may go on.
    macro_rules! blocked {
        ($endpoint:expr) => {
            match &block {
                Some(b) if b.waiting && (b.all || !$endpoint.is_interaction()) => {
                    block_timer.deadline().saturating_duration_since(Instant::now())
                }
                _ => Duration::ZERO,
            }
        };
    }

    /// Tells the watchers of a wait.
    macro_rules! tell {
        ($held:expr) => {
            let held: pace::Held = $held;
            if held.worth_telling() {
                watchers.retain(|w| w.send(held.clone()).is_ok());
            }
        };
    }

    /// Every request waits.
    macro_rules! block {
        ($wait:expr, $all:expr) => {{
            let wait: Duration = $wait;
            let until = Instant::now() + wait;
            let b = block.get_or_insert(Block { all: $all, waiting: false, probe: None });
            if !b.waiting || until > block_timer.deadline() {
                block_timer.as_mut().reset(until);
            }
            b.all |= $all;
            b.waiting = true;
            let all = b.all;
            if all {
                answers = mem::take(&mut answers)
                    .into_iter()
                    .filter_map(|req| req.hand_back(wait))
                    .collect();
            }
            for (_, queue) in queues.iter_mut() {
                queue.pending = mem::take(&mut queue.pending)
                    .into_iter()
                    .filter_map(|req| match all || !req.endpoint.is_interaction() {
                        true => req.hand_back(wait),
                        false => Some(req),
                    })
                    .collect();
            }
        }};
    }

    loop {
        tokio::select! {
            biased;
            Some(note) = notes.recv() => match note {
                pace::Note::Watch(tx) => watchers.push(tx),
                pace::Note::Wait(endpoint, tx) => {
                    let endpoint = pace::kind(endpoint);
                    let hash = hash_of!(&endpoint);
                    _ = tx.send(blocked!(endpoint).max(exhausted!(hash)));
                }
                pace::Note::Heard(pace::Held { kind: None, all, until }) => {
                    let wait = until.saturating_duration_since(Instant::now().into());
                    tracing::warn!(?wait, all, "every request waits: another program was told");
                    block!(wait, all);
                    // The answer to a request from before this does not end the wait.
                    if let Some(b) = &mut block {
                        b.probe = None;
                    }
                }
                pace::Note::Heard(pace::Held { kind: Some((endpoint, bucket)), until, .. }) => {
                    // Its path is the kind already.
                    let hash = hasher.bucket(&bucket, &endpoint);
                    let known = buckets.entry(endpoint.clone()).or_default();
                    if !known.contains(&bucket) {
                        known.push(bucket);
                    }
                    // Who waited for the first answer of this kind waits here now.
                    let first = hasher.endpoint(&endpoint);
                    let mut moved = VecDeque::new();
                    if let Some((_, queue)) = queues.find_mut(first, |&(key, _)| key == first) {
                        (moved, queue.pending) = mem::take(&mut queue.pending)
                            .into_iter()
                            .partition(|req| req.endpoint == endpoint);
                    }
                    let (_, queue) = queues
                        .entry(hash, |&(key, _)| key == hash, |&(key, _)| key)
                        .or_insert_with(|| (hash, Queue::default()))
                        .into_mut();
                    queue.pending.extend(moved);
                    let wait = until.saturating_duration_since(Instant::now().into());
                    let until = until.into();
                    if let Some(key) = &queue.reset {
                        // A longer wait that is known already stays.
                        if !queue.is_exhasted() || reset.deadline(key) < until {
                            reset.reset_at(key, until);
                        }
                    } else {
                        queue.reset = Some(reset.insert_at(hash, until));
                    }
                    queue.remaining = 0;
                    queue.pending = mem::take(&mut queue.pending)
                        .into_iter()
                        .filter_map(|req| req.hand_back(wait))
                        .collect();
                }
            },
            () = &mut gc_interval => {
                let _span = tracing::debug_span!("gc").entered();
                queues.retain(|(_, queue)| {
                    queue.in_flight || !queue.pending.is_empty() || queue.reset.is_some()
                });
                buckets.retain(|endpoint, known| {
                    known.retain(|bucket| {
                        let hash = hasher.bucket(bucket, endpoint);
                        queues.find(hash, |&(key, _)| key == hash).is_some()
                    });
                    !known.is_empty()
                });
                gc_interval.as_mut().reset(Instant::now() + GC_INTERVAL);
            }
            () = &mut block_timer, if block.as_ref().is_some_and(|b| b.waiting) => {
                if let Some(b) = &mut block {
                    b.waiting = false;
                }
                probe!();
            }
            () = &mut global_timer, if held => {
                held = false;
                // Try resume all stopped queues.
                resume!();
                probe!();
            }
            Some(hash) = poll_fn(|cx| reset.poll_expired(cx)) => {
                let hash = hash.into_inner();
                let (_, queue) = queues.find_mut(hash, |&(key, _)| key == hash).unwrap();

                queue.reset = None;
                // Note that non-exhausted queues are not stopped.
                if queue.is_exhasted() && !queue.in_flight {
                    try_pop!(hash, queue);
                }
                probe!();
            }
            Some(Ok((origin, id, endpoint, answer))) = in_flight.join_next() => {
                let _span = tracing::info_span!("response", method = endpoint.method.name(), path = endpoint.path).entered();
                let is_probe = block.as_ref().is_some_and(|b| b.probe == Some(id));
                let mut refused = false;
                let mut headers = None;
                match answer {
                    Ok(Answer::Blocked { wait, all }) => {
                        tracing::warn!(?wait, all, "every request waits");
                        block!(wait, all);
                        if let Some(b) = block.as_mut().filter(|_| is_probe) {
                            b.probe = None;
                        }
                        tell!(pace::Held { kind: None, all, until: (Instant::now() + wait).into() });
                    }
                    Ok(answer) => {
                        if is_probe {
                            tracing::info!("requests go on");
                            block = None;
                        }
                        headers = match answer {
                            Answer::Refused { headers, .. } => {
                                refused = true;
                                headers
                            }
                            Answer::Open(headers) => headers,
                            Answer::Blocked { .. } => None,
                        };
                    }
                    Err(_) => {
                        tracing::debug!("cancelled");
                        // Brim patch: its place in the period stays used. The request can have
                        // reached Discord.
                        if let Some(b) = block.as_mut().filter(|_| is_probe) {
                            b.probe = None;
                        }
                    }
                }

                if let Some(origin) = origin {
                    let (_, queue) = queues.find_mut(origin, |&(key, _)| key == origin).unwrap();
                    queue.in_flight = false;
                    if let Some(mut headers) = headers {
                        tracing::trace!(?headers);
                        if headers.remaining == 0 {
                            tell!(pace::Held {
                                kind: Some((endpoint.clone(), headers.bucket.clone())),
                                all: false,
                                until: headers.reset_at,
                            });
                        }
                        let leave = (rules.leave)(&endpoint);
                        if leave < headers.limit && headers.remaining <= leave {
                            headers.remaining = 0;
                        }
                        let hash = hasher.bucket(&headers.bucket, &endpoint);
                        let mut moved = VecDeque::new();
                        if hash != origin {
                            tracing::debug!(new = hash, previous = origin, "updated bucket");
                            let known = buckets.entry(endpoint.clone()).or_default();
                            // The request went by a bucket that is not its own. With a refusal
                            // that costs, so the next ones do not go there.
                            let first = origin == hasher.endpoint(&endpoint);
                            if refused {
                                known.retain(|bucket| hasher.bucket(bucket, &endpoint) != origin);
                            }
                            if first || refused {
                                (moved, queue.pending) = mem::take(&mut queue.pending)
                                    .into_iter()
                                    .partition(|req| req.endpoint == endpoint);
                            }
                            known.retain(|bucket| *bucket != headers.bucket);
                            known.insert(0, headers.bucket);
                            if !queue.is_active() {
                                try_pop!(origin, queue);
                            }
                        }
                        let (_, queue) = queues
                            .entry(hash, |&(key, _)| key == hash, |&(key, _)| key)
                            .or_insert_with(|| (hash, Queue::default()))
                            .into_mut();
                        queue.pending.extend(moved);
                        queue.limit = headers.limit;
                        queue.remaining = headers.remaining;
                        if let Some(key) = &queue.reset {
                            reset.reset_at(key, headers.reset_at.into());
                        } else {
                            queue.reset = Some(reset.insert_at(hash, headers.reset_at.into()));
                        }
                        if queue.is_exhasted() {
                            let wait = headers.reset_at.saturating_duration_since(Instant::now().into());
                            tracing::debug!(reset_after = ?wait, "exhausted");
                            queue.pending = mem::take(&mut queue.pending)
                                .into_iter()
                                .filter_map(|req| req.hand_back(wait))
                                .collect();
                        } else if !queue.in_flight {
                            try_pop!(hash, queue);
                        }
                    } else if !queue.is_active() {
                        try_pop!(origin, queue);
                    }
                }
                if is_probe && block.is_none() {
                    resume!();
                }
                probe!();
            }
            Some((mut msg, pred)) = rx.recv() => {
                if msg.notifier.is_closed() {
                    continue;
                }

                if !msg.endpoint.is_valid() {
                    tracing::warn!(path = msg.endpoint.path, "improperly formatted path");
                }
                let blocked = blocked!(msg.endpoint);
                // Brim patch: each interaction has one answer, in a bucket of its own.
                if msg.endpoint.path.starts_with("interactions/") {
                    if pred.is_some_and(|p| !p(None)) {
                        continue;
                    }
                    if is_open!(msg.endpoint) {
                        permit!(None, msg);
                    } else {
                        answers.extend(msg.hand_back(blocked));
                        probe!();
                    }
                    continue;
                }

                msg.endpoint = pace::kind(msg.endpoint);
                let endpoint = &msg.endpoint;
                let hash = hash_of!(endpoint);
                let exhausted = exhausted!(hash);
                let (_, queue) = queues
                    .entry(hash, |&(key, _)| key == hash, |&(key, _)| key)
                    .or_insert_with(|| (hash, Queue::default()))
                    .into_mut();

                let is_cancelled = pred.is_some_and(|p| !p(queue.reset.map(|key| crate::Bucket {
                    limit: queue.limit,
                    remaining: queue.remaining,
                    reset_at: reset.deadline(&key).into(),
                })));
                if is_cancelled {
                    continue;
                }

                let Some(msg) = msg.hand_back(blocked.max(exhausted)) else {
                    continue;
                };
                if queue.is_active() || !is_open!(msg.endpoint) {
                    queue.pending.push_back(msg);
                    probe!();
                } else if permit!(Some(hash), msg) {
                    queue.in_flight = true;
                }
            }
            else => break,
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unchecked_time_subtraction)]

    use std::time::{Duration, Instant};
    use tokio::time;

    use crate::{Endpoint, Method, RateLimitHeaders, RateLimiter, actor::GC_INTERVAL};

    const RESET_AFTER: Duration = Duration::from_secs(5);
    const ENDPOINT: fn() -> Endpoint = || Endpoint {
        method: Method::Get,
        path: String::from("applications/@me"),
    };
    const ENDPOINT2: fn() -> Endpoint = || Endpoint {
        method: Method::Get,
        path: String::from("channels/1"),
    };

    #[tokio::test(start_paused = true)]
    async fn gc() {
        let rate_limiter = RateLimiter::default();

        rate_limiter
            .acquire(ENDPOINT())
            .await
            .complete(Some(RateLimitHeaders {
                bucket: vec![1, 2, 3],
                limit: 5,
                remaining: 4,
                reset_at: Instant::now() + RESET_AFTER,
            }));

        time::sleep(GC_INTERVAL - RESET_AFTER).await;

        rate_limiter
            .acquire(ENDPOINT2())
            .await
            .complete(Some(RateLimitHeaders {
                bucket: vec![2, 3, 4],
                limit: 5,
                remaining: 4,
                reset_at: Instant::now() + RESET_AFTER,
            }));

        time::sleep(RESET_AFTER).await;

        rate_limiter.acquire(ENDPOINT()).await.complete(None);
        rate_limiter.acquire(ENDPOINT2()).await.complete(None);
    }
}
