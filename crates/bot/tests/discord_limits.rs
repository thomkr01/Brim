//! Discord's rate limits against a local stand-in, with the HTTP client and the limiter the bot
//! uses. The stand-in sends its headers as Discord does: the scope comes only with a refusal.
//! Discord counts refusals: 10,000 in 10 minutes block the bot's address in every server.
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use futures_util::future::join_all;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};
use twilight_http::{api_error::ApiError, error::ErrorType, Client};
use twilight_http_ratelimiting::{pace, Endpoint, Method, RateLimiter};
use twilight_model::{
    http::interaction::{InteractionResponse, InteractionResponseType},
    id::Id,
};

/// Requests per window of each limit.
const LIMIT: u32 = 5;
const WINDOW: Duration = Duration::from_secs(1);

/// A wait of the whole bot, or a page that blocks its address.
#[derive(Clone, Copy, PartialEq)]
enum Stop {
    Bot,
    Address,
}

#[derive(Default)]
struct Stand {
    /// Window start and requests used, per limit.
    used: HashMap<String, (Option<Instant>, u32)>,
    /// Every request in the order of its answer: when, "METHOD path" and the status.
    seen: Vec<(Instant, String, u16)>,
    stop: Option<(Stop, Instant)>,
    /// The limit of button answers is used up until then.
    buttons: Option<Instant>,
    /// A role call of an odd member has a limit of its own.
    two_groups: bool,
    /// Time each answer takes.
    delay: Duration,
}

impl Stand {
    fn answer(&mut self, call: &str, body: &str) -> (u16, String) {
        let now = Instant::now();
        let refused = |headers: &str, wait: f64| {
            // Whole seconds in the header, as Discord sends it.
            let headers = format!("retry-after: {}\r\n{headers}", wait.ceil());
            (429, headers)
        };
        if let Some((stop, until)) = self.stop.filter(|(_, until)| *until > now) {
            let wait = (until - now).as_secs_f64();
            if stop == Stop::Address {
                return refused("", wait);
            }
            if !call.contains("/interactions/") {
                return refused(
                    "x-ratelimit-global: true\r\nx-ratelimit-scope: global\r\n",
                    wait,
                );
            }
        }
        if let Some(until) = self.buttons.filter(|_| call.contains("/interactions/")) {
            let wait = until.saturating_duration_since(now).as_secs_f64();
            if wait > 0.0 {
                let limit = "x-ratelimit-scope: user\r\nx-ratelimit-bucket: b\r\nx-ratelimit-limit: 5\r\nx-ratelimit-remaining: 0\r\nx-ratelimit-reset-after:";
                return refused(&format!("{limit} {wait:.3}\r\n"), wait);
            }
        }
        if call.contains("/interactions/") || call.contains("/audit-logs") {
            return (200, String::new());
        }
        let parts: Vec<&str> = call.split('/').collect();
        // "PUT /api/v10/guilds/1/members/7/roles/9": method, server and the words, no ids.
        let mut limit = format!("{} {}", parts[0].trim(), parts[4]);
        for word in parts.iter().skip(5) {
            if word.parse::<u64>().is_err() {
                limit += *word;
            }
        }
        if self.two_groups
            && parts
                .get(6)
                .is_some_and(|id| id.ends_with(['1', '3', '5', '7', '9']))
        {
            limit += "odd";
        }
        let one = |left: u32, reset: f64, scope: &str| {
            format!(
                "x-ratelimit-bucket: {}\r\nx-ratelimit-limit: {LIMIT}\r\nx-ratelimit-remaining: {left}\r\nx-ratelimit-reset-after: {reset:.3}\r\n{scope}",
                limit.replace(' ', "-")
            )
        };
        // Discord's limit on a channel's name lies inside the limit of channel edits.
        if body.contains("\"name\"") {
            let until = self.used.entry("name".into()).or_default();
            let start = *until.0.get_or_insert(now);
            let wait = 3.0 - (now - start).as_secs_f64();
            if wait > 0.0 {
                return refused(&one(LIMIT - 1, 0.5, "x-ratelimit-scope: user\r\n"), wait);
            }
            return (200, one(LIMIT - 1, 0.5, ""));
        }
        let (start, used) = self.used.entry(limit.clone()).or_default();
        if start.is_none_or(|s| now >= s + WINDOW) {
            (*start, *used) = (Some(now), 0);
        }
        let reset = (start.unwrap() + WINDOW - now).as_secs_f64();
        if *used >= LIMIT {
            return refused(&one(0, reset, "x-ratelimit-scope: user\r\n"), reset);
        }
        *used += 1;
        (200, one(LIMIT - *used, reset, ""))
    }

    fn refusals(&self) -> usize {
        self.seen
            .iter()
            .filter(|(_, _, status)| *status == 429)
            .count()
    }

    /// The accepted requests in order.
    fn accepted(&self) -> Vec<&str> {
        let ok = self.seen.iter().filter(|(_, _, status)| *status == 200);
        ok.map(|(_, call, _)| call.as_str()).collect()
    }
}

type Shared = Arc<Mutex<Stand>>;

async fn serve(mut s: TcpStream, stand: Shared) {
    let (mut buf, mut part) = (Vec::new(), [0; 4096]);
    loop {
        let head = loop {
            if let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                break end + 4;
            }
            match s.read(&mut part).await {
                Ok(n) if n > 0 => buf.extend_from_slice(&part[..n]),
                _ => return,
            }
        };
        let text = String::from_utf8_lossy(&buf[..head]).to_lowercase();
        let len = text
            .lines()
            .find_map(|l| l.strip_prefix("content-length: ")?.parse().ok())
            .unwrap_or(0);
        while buf.len() < head + len {
            match s.read(&mut part).await {
                Ok(n) if n > 0 => buf.extend_from_slice(&part[..n]),
                _ => return,
            }
        }
        let first = String::from_utf8_lossy(&buf[..head]);
        let call = first.lines().next().unwrap().replace(" HTTP/1.1", "");
        let body = String::from_utf8_lossy(&buf[head..head + len]).to_string();
        buf.drain(..head + len);
        let delay = stand.lock().unwrap().delay;
        tokio::time::sleep(delay).await;
        let (status, headers) = {
            let mut stand = stand.lock().unwrap();
            let (status, headers) = stand.answer(&call, &body);
            stand.seen.push((Instant::now(), call, status));
            (status, headers)
        };
        // A block page is no JSON.
        let page = if status == 429 { "<html>" } else { "{}" };
        let out = format!(
            "HTTP/1.1 {status} X\r\n{headers}content-type: application/json\r\ncontent-length: {}\r\n\r\n{page}",
            page.len()
        );
        if s.write_all(out.as_bytes()).await.is_err() {
            return;
        }
    }
}

struct Set {
    stand: Shared,
    http: Client,
    limiter: RateLimiter,
    address: String,
}

async fn set() -> Set {
    let stand = Shared::default();
    stand.lock().unwrap().delay = Duration::from_millis(10);
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = l.local_addr().unwrap().to_string();
    let to = stand.clone();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            tokio::spawn(serve(s, to.clone()));
        }
    });
    let limiter = RateLimiter::default();
    let http = Client::builder()
        .token("t".into())
        .proxy(address.clone(), true)
        .ratelimiter(Some(limiter.clone()))
        .build();
    Set {
        stand,
        http,
        limiter,
        address,
    }
}

impl Set {
    async fn role(&self, member: u64) {
        let give = self
            .http
            .add_guild_member_role(Id::new(1), Id::new(member), Id::new(9));
        give.await.unwrap();
    }

    async fn ban(&self, member: u64) {
        let ban = self.http.create_ban(Id::new(1), Id::new(member));
        ban.await.unwrap();
    }

    async fn message(&self, channel: u64) {
        let send = self.http.create_message(Id::new(channel)).content("x");
        send.await.unwrap();
    }

    async fn button(&self, id: u64) {
        let defer = InteractionResponse {
            kind: InteractionResponseType::DeferredUpdateMessage,
            data: None,
        };
        let http = self.http.interaction(Id::new(5));
        http.create_response(Id::new(id), "token", &defer)
            .await
            .unwrap();
    }

    fn refusals(&self) -> usize {
        self.stand.lock().unwrap().refusals()
    }

    fn stop(&self, stop: Stop, secs: u64) {
        self.stand.lock().unwrap().stop = Some((stop, Instant::now() + Duration::from_secs(secs)));
    }
}

#[tokio::test]
async fn a_burst_of_bans_is_never_refused() {
    let s = set().await;
    join_all((1..=18).map(|i| s.ban(i))).await;
    assert_eq!(s.refusals(), 0);
    assert_eq!(s.stand.lock().unwrap().accepted().len(), 18);
}

#[tokio::test]
async fn a_walk_over_members_is_never_refused() {
    let s = set().await;
    for i in 1..=18 {
        s.role(i).await;
    }
    assert_eq!(s.refusals(), 0);
}

#[tokio::test]
async fn a_ban_does_not_wait_for_role_calls() {
    let s = set().await;
    s.stand.lock().unwrap().delay = Duration::from_millis(40);
    let start = Instant::now();
    let roles = join_all((1..=18).map(|i| s.role(i)));
    let ban = async {
        tokio::time::sleep(Duration::from_millis(50)).await;
        s.ban(99).await;
        start.elapsed()
    };
    let (_, took) = tokio::join!(roles, ban);
    assert!(took < Duration::from_millis(300), "waited {took:?}");
}

#[tokio::test]
async fn button_answers_do_not_wait_for_each_other() {
    let s = set().await;
    s.stand.lock().unwrap().delay = Duration::from_millis(100);
    let start = Instant::now();
    join_all((1..=60).map(|i| s.button(i))).await;
    assert!(start.elapsed() < Duration::from_secs(1));
}

/// Discord can keep two limits for one kind of request. A used up one does not hold back the other
/// for its whole window, and a wrong guess is not repeated.
#[tokio::test]
async fn two_limits_of_one_kind_stay_apart() {
    let s = set().await;
    s.stand.lock().unwrap().two_groups = true;
    // Both are known now: 2 (even) and 1 (odd).
    s.role(2).await;
    s.role(1).await;
    // The even one is used up.
    for i in [4, 6, 8, 10] {
        s.role(i).await;
    }
    let start = Instant::now();
    s.role(3).await;
    let took = start.elapsed();
    assert!(took < Duration::from_millis(500), "held back {took:?}");
    join_all((12..=30).map(|i| s.role(i))).await;
    let refusals = s.refusals();
    assert!(refusals <= 6, "{refusals} refusals of 19 mixed calls");
}

/// An answer without a limit holds nothing back: 30 of them take no window.
#[tokio::test]
async fn a_kind_without_a_limit_runs_on() {
    let s = set().await;
    let start = Instant::now();
    let logs = join_all((1..=30).map(|_| async {
        // The empty answer is no audit log: only the request counts here.
        let _ = s.http.audit_log(Id::new(1)).await;
    }));
    let ban = async {
        s.ban(1).await;
        start.elapsed()
    };
    let (_, took) = tokio::join!(logs, ban);
    assert!(took < Duration::from_millis(200), "the ban waited {took:?}");
    assert!(start.elapsed() < Duration::from_millis(900));
    assert_eq!(s.refusals(), 0);
}

/// A wait of the whole bot stops every call but button answers. Then one call goes first, and what
/// protects a server goes before the rest.
#[tokio::test]
async fn a_wait_of_the_whole_bot_holds_every_call() {
    let s = set().await;
    s.stop(Stop::Bot, 2);
    s.message(1000).await;
    assert_eq!(s.refusals(), 1);
    s.stop(Stop::Bot, 2);
    let first = s.message(1001);
    let rest = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let start = Instant::now();
        let button = async {
            s.button(1).await;
            assert!(start.elapsed() < Duration::from_millis(500));
        };
        tokio::join!(
            join_all((2000..2030).map(|c| s.message(c))),
            s.ban(7),
            button
        );
    };
    tokio::join!(first, rest);
    assert_eq!(s.refusals(), 2);
    let stand = s.stand.lock().unwrap();
    let calls = stand.accepted();
    assert!(calls[1].contains("/interactions/"), "{}", calls[1]);
    assert!(calls[2].contains("/bans/7"), "{}", calls[2]);
    // The first call went alone: the next one left after its answer.
    let ok: Vec<_> = stand.seen.iter().filter(|c| c.2 == 200).collect();
    assert!(ok[3].0 - ok[2].0 >= Duration::from_millis(9));
}

/// Two calls that no line holds: deleting a webhook counts as any call of the bot, and a refused
/// button answer waits by itself.
#[tokio::test]
async fn a_refused_call_waits_before_it_asks_again() {
    let s = set().await;
    s.stop(Stop::Bot, 1);
    s.http.delete_webhook(Id::new(7)).await.unwrap();
    assert_eq!(s.refusals(), 1);
    s.stand.lock().unwrap().buttons = Some(Instant::now() + Duration::from_secs(1));
    s.button(1).await;
    assert_eq!(s.refusals(), 2);
}

/// 50 calls that end without an answer (the connection to Discord is lost) keep their places in the
/// window of the whole bot: the next calls neither stand still nor go too early.
#[tokio::test]
async fn calls_without_an_answer_keep_their_place() {
    let limiter = RateLimiter::default();
    let call = |i: u32| {
        limiter.acquire(Endpoint {
            method: Method::Put,
            path: format!("guilds/{i}/bans/1"),
        })
    };
    let start = Instant::now();
    let lost = join_all((1..=50).map(call)).await;
    let next = join_all((51..=100).map(call));
    drop(lost);
    let next = tokio::time::timeout(Duration::from_secs(3), next).await;
    let next = next.expect("the next calls stand still");
    assert!(start.elapsed() >= Duration::from_millis(900), "too early");
    drop(next);
    let start = Instant::now();
    let _third = call(101).await;
    assert!(start.elapsed() >= Duration::from_millis(800), "too early");
}

/// A block page stops button answers too. While the block lasts longer than it said, one call at a
/// time finds out.
#[tokio::test]
async fn a_block_of_the_address_is_asked_once_at_a_time() {
    let s = set().await;
    s.stop(Stop::Address, 1);
    s.message(1000).await;
    // It said 1 second and lasts 3: each try is told a second again.
    let longer = async {
        s.stop(Stop::Address, 1);
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_millis(900)).await;
            s.stop(Stop::Address, 1);
        }
    };
    let calls = async {
        s.message(1001).await;
    };
    let more = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        tokio::join!(s.button(1), join_all((2000..2030).map(|c| s.message(c))));
    };
    tokio::join!(longer, calls, more);
    let refusals = s.refusals();
    assert!(refusals <= 7, "{refusals} refusals");
    let stand = s.stand.lock().unwrap();
    assert!(stand.accepted()[1].contains("/interactions/"));
}

/// The limit on a channel's name lies inside the limit of channel edits, with edits left. Only the
/// rename waits: a lock of the same channel goes on.
#[tokio::test]
async fn a_rename_that_waits_does_not_hold_back_other_edits() {
    let s = set().await;
    let channel = Id::new(1000);
    let start = Instant::now();
    let rename = async {
        let _ = s.http.update_channel(channel).name("new").await.unwrap();
        start.elapsed()
    };
    let lock = async {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let _ = s.http.update_channel(channel).nsfw(true).await.unwrap();
        start.elapsed()
    };
    let (rename, lock) = tokio::join!(rename, lock);
    assert!(rename >= Duration::from_secs(3), "{rename:?}");
    assert!(lock < Duration::from_secs(1), "{lock:?}");
    assert_eq!(s.refusals(), 1, "it asked again too early");
}

/// A wait longer than the caller takes comes back with its time, from Discord's refusal and from
/// the limiter; a caller that set nothing waits.
#[tokio::test]
async fn a_long_wait_goes_back_to_the_caller() {
    let s = set().await;
    let held = |e: twilight_http::Error| match e.kind() {
        ErrorType::Response {
            error: ApiError::Ratelimited(r),
            status,
            ..
        } if status.get() == 429 => r.retry_after,
        _ => panic!("{e:?}"),
    };
    let short = Duration::from_millis(200);
    let rename = s.http.update_channel(Id::new(1000)).name("new");
    let e = pace::hand_back(short, async { rename.await }).await;
    let secs = held(e.unwrap_err());
    assert!((2.0..=3.0).contains(&secs), "{secs}");
    for i in 1..=5 {
        s.role(i).await;
    }
    let role = |i| {
        let ids = (Id::new(1), Id::new(i), Id::new(9));
        s.http.add_guild_member_role(ids.0, ids.1, ids.2)
    };
    let start = Instant::now();
    let e = pace::hand_back(short, async { role(6).await }).await;
    assert!(held(e.unwrap_err()) > 0.2);
    assert!(start.elapsed() < short);
    assert_eq!(s.refusals(), 1, "only the rename reached Discord");
    s.role(7).await;
}

/// The most requests that reached the stand-in in any second.
fn busiest_second(s: &Set) -> usize {
    let seen = &s.stand.lock().unwrap().seen;
    let from = |at: &Instant| {
        let in_time = |s: &&(Instant, String, u16)| s.0 >= *at && s.0 - *at < WINDOW;
        seen.iter().filter(in_time).count()
    };
    seen.iter().map(|(at, ..)| from(at)).max().unwrap_or(0)
}

/// Discord takes 50 requests of a bot in a second. Normal work leaves a part of them free, so a ban
/// goes at once also when the bot is busy.
#[tokio::test]
async fn normal_work_leaves_room_for_protection() {
    let s = set().await;
    let work = join_all((1..=120).map(|channel| s.message(channel)));
    let bans = async {
        let mut slowest = Duration::ZERO;
        for i in 1..=5 {
            tokio::time::sleep(Duration::from_millis(300)).await;
            let start = Instant::now();
            s.ban(i).await;
            slowest = slowest.max(start.elapsed());
        }
        slowest
    };
    let (_, slowest) = tokio::join!(work, bans);
    assert!(slowest < Duration::from_millis(200), "{slowest:?}");
    let stand = s.stand.lock().unwrap();
    let mut messages = stand.seen.iter().filter(|s| s.1.contains("messages"));
    let (first, last) = (messages.next().unwrap().0, messages.next_back().unwrap().0);
    assert!(last - first > Duration::from_millis(2900), "35 in a second");
}

/// A count that starts again each second lets the end of one and the start of the next through
/// together.
#[tokio::test]
async fn no_second_has_more_than_the_limit() {
    let s = set().await;
    let ban_in = |server: u64| {
        let ban = s.http.create_ban(Id::new(server), Id::new(1));
        async move { ban.await.unwrap() }
    };
    ban_in(500).await;
    tokio::time::sleep(Duration::from_millis(800)).await;
    join_all((1..=120).map(ban_in)).await;
    let most = busiest_second(&s);
    assert!((45..=50).contains(&most), "{most}");
}

/// The bot's second client goes through the same limiter.
#[tokio::test]
async fn both_clients_share_one_pace() {
    let s = set().await;
    let api = brim_automod::discord_api::Api::new("t")
        .with_base(&format!("http://{}/api/v10", s.address))
        .with_limiter(s.limiter.clone());
    let raw = (1..=9).map(|i| {
        let (api, path) = (api.clone(), format!("/guilds/1/bans/{i}"));
        async move {
            let sent = api.raw(reqwest::Method::PUT, &path, None).await;
            assert_eq!(sent.unwrap().0, 200);
        }
    });
    tokio::join!(join_all(raw), join_all((11..=19).map(|i| s.ban(i))));
    assert_eq!(s.refusals(), 0);
}
