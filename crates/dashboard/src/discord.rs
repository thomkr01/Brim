use anyhow::{Context, Result};
use axum::{extract::Request, middleware::Next, response::Response};
use brim_automod::{
    discord_api::{limits, Limited},
    waits,
};
use serde::Deserialize;
use serde_json::json;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use twilight_http_ratelimiting::{Endpoint, Method, RateLimiter};

/// How long owner and member lookups are reused, so page loads do not drain the bot's rate limit.
const MEMO_TTL: Duration = Duration::from_secs(30);
/// How long [`Discord::call`] reuses a GET answer: one page load's parallel handlers share one
/// request, and a change made in Discord itself shows on the next load. A dashboard write clears it.
const GET_TTL: Duration = Duration::from_secs(2);
/// The most a request waits in all for Discord's rate limit before the page says so.
const WAIT_BUDGET: Duration = Duration::from_secs(15);
/// How a page call waits: 3 more tries, and [`WAIT_BUDGET`] in all.
const PAGE: (u32, Duration) = (3, WAIT_BUDGET);
/// One try and no wait.
const AT_ONCE: (u32, Duration) = (0, Duration::ZERO);
/// How long [`Discord::known`] keeps the last answer it got, as the pages keep their last read
/// (`ops::READS_MAX`).
const KNOWN_MAX: Duration = Duration::from_secs(600);

const ADMINISTRATOR: u64 = 1 << 3;
/// [`Discord::unpermittable_roles`]'s reason for a role an Onboarding prompt gives.
pub(crate) const ONBOARDING_WHY: &str =
    "Discord Onboarding gives it to anyone who picks that answer";

tokio::task_local! {
    static TOUCHED: Arc<Mutex<Touched>>;
    static PACE: Arc<Pace>;
    /// The age of the oldest last known answer that this page load used, and Discord's wait for it.
    static KNOWN_AGE: std::cell::Cell<Option<(Duration, Duration)>>;
}

/// The channels and roles a setup wrote in Discord, noted by every write of [`Discord::send`]
/// inside [`recording`]. Layout Guard takes them into the saved layout, and Auto Setup knows what
/// it made.
#[derive(Default, Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Touched {
    /// Channels and roles the setup made or deleted: taken in whole.
    pub channels: std::collections::BTreeSet<u64>,
    pub roles: std::collections::BTreeSet<u64>,
    /// The fields an edit of a channel or role sent, merged per id: only these are taken in, and
    /// only where Discord still has the value sent.
    pub channel_fields: std::collections::BTreeMap<u64, serde_json::Map<String, serde_json::Value>>,
    pub role_fields: std::collections::BTreeMap<u64, serde_json::Map<String, serde_json::Value>>,
    /// One overwrite (channel, target) the setup set or removed.
    pub overwrites: std::collections::BTreeSet<(u64, u64)>,
    /// Channels and roles only moved by a list write: their position (and a channel's category
    /// when the write named one), nothing else.
    pub moved_channels: std::collections::BTreeMap<u64, bool>,
    pub moved_roles: std::collections::BTreeSet<u64>,
    /// The server's own settings the setup wrote (`PATCH /guilds/{id}`), by Discord's field name.
    pub settings: std::collections::BTreeSet<String>,
    pub made_channels: Vec<u64>,
    pub made_roles: Vec<u64>,
}

impl Touched {
    fn note(&mut self, path: &str, body: Option<&serde_json::Value>) {
        let parts: Vec<&str> = path.split('?').next().unwrap_or(path).split('/').collect();
        let id = |s: &str| s.parse::<u64>().ok();
        // The entries of a list write (positions of channels or roles).
        let listed = || {
            body.and_then(|b| b.as_array())
                .into_iter()
                .flatten()
                .filter_map(|e| {
                    let i = e["id"].as_str().and_then(id).or_else(|| e["id"].as_u64())?;
                    Some((i, e.get("parent_id").is_some()))
                })
                .collect::<Vec<_>>()
        };
        let fields = |to: &mut std::collections::BTreeMap<_, serde_json::Map<_, _>>,
                      whole: &mut std::collections::BTreeSet<u64>,
                      i: Option<u64>| {
            let Some(i) = i else { return };
            match body.and_then(|b| b.as_object()) {
                Some(o) => to.entry(i).or_default().extend(o.clone()),
                None => {
                    whole.insert(i);
                }
            }
        };
        match parts.as_slice() {
            ["", "channels", c] => fields(&mut self.channel_fields, &mut self.channels, id(c)),
            ["", "channels", c, "permissions", t] => {
                if let (Some(c), Some(t)) = (id(c), id(t)) {
                    self.overwrites.insert((c, t));
                }
            }
            ["", "guilds", _, "channels"] => {
                for (i, parent) in listed() {
                    *self.moved_channels.entry(i).or_default() |= parent;
                }
            }
            ["", "guilds", _, "roles"] => {
                self.moved_roles.extend(listed().into_iter().map(|e| e.0))
            }
            ["", "guilds", _, "roles", r] => fields(&mut self.role_fields, &mut self.roles, id(r)),
            ["", "guilds", _] => self.settings.extend(
                body.and_then(|b| b.as_object())
                    .into_iter()
                    .flat_map(|o| o.keys().cloned()),
            ),
            _ => {}
        }
    }

    fn made(&mut self, path: &str, out: &serde_json::Value) {
        let Some(new) = out["id"].as_str().and_then(|s| s.parse::<u64>().ok()) else {
            return;
        };
        let parts: Vec<&str> = path.split('/').collect();
        match parts.as_slice() {
            ["", "guilds", _, "channels"] => {
                self.made_channels.push(new);
                self.channels.insert(new);
            }
            ["", "guilds", _, "roles"] => {
                self.made_roles.push(new);
                self.roles.insert(new);
            }
            _ => {}
        }
    }
}

/// Notes that the running [`recording`] made the role or channel `id` with a POST to `path`: for a
/// maker that uses [`Discord::send`], or that found it after a lost answer.
pub fn made_before(path: &str, id: u64) {
    let _ = TOUCHED.try_with(|t| {
        let mut t = t.lock().unwrap();
        if id != 0 && !t.made_channels.contains(&id) && !t.made_roles.contains(&id) {
            t.made(path, &json!({"id": id.to_string()}));
        }
    });
}

/// Whether an edit of a role was noted by the [`recording`] around the caller.
pub fn wrote_a_role() -> bool {
    TOUCHED
        .try_with(|t| !t.lock().unwrap().role_fields.is_empty())
        .unwrap_or(false)
}

/// Runs `f` and notes every Discord write it makes, also in tasks it awaits (not in ones it spawns).
pub async fn recording<F: std::future::Future>(f: F) -> (F::Output, Touched) {
    recording_on(Touched::default(), f).await
}

/// [`recording`] that adds to what an earlier part of the same work noted.
pub async fn recording_on<F: std::future::Future>(had: Touched, f: F) -> (F::Output, Touched) {
    let t = Arc::new(Mutex::new(had));
    let out = TOUCHED.scope(t.clone(), f).await;
    let got = t.lock().unwrap().clone();
    (out, got)
}

/// How a background run (Auto Setup) goes through Discord's rate limits: it waits as long as
/// Discord says, however often, and says until when. A page load has [`WAIT_BUDGET`] instead.
#[derive(Default)]
pub struct Pace {
    /// Why the run must stop now (0: go on). Its owner sets it; every wait and call looks at it.
    pub halt: std::sync::atomic::AtomicU8,
    /// Until when Discord makes the run wait (unix seconds), 0 when it does not.
    pub until: std::sync::atomic::AtomicI64,
}

impl Pace {
    /// An error when the run must stop.
    pub fn go(&self) -> Result<()> {
        match self.halt.load(SeqCst) {
            0 => Ok(()),
            _ => Err(Halted.into()),
        }
    }

    /// Waits until `at`, and tells the page when that is; ends at once when the run must stop.
    pub async fn wait(&self, at: Instant) -> Result<()> {
        let left = at.saturating_duration_since(Instant::now());
        // A short wait is Discord's usual pace: nothing to tell.
        if left > Duration::from_secs(3) {
            let until = chrono::Utc::now().timestamp() + left.as_secs_f64().ceil() as i64;
            self.until.store(until, SeqCst);
        }
        let out = loop {
            if let Err(e) = self.go() {
                break Err(e);
            }
            let left = at.saturating_duration_since(Instant::now());
            if left.is_zero() {
                break Ok(());
            }
            tokio::time::sleep(left.min(Duration::from_millis(250))).await;
        };
        self.until.store(0, SeqCst);
        out
    }
}

/// The error of a call that did not go out, or a wait that ended, because [`Pace::halt`] was set.
#[derive(Debug)]
pub struct Halted;

impl std::fmt::Display for Halted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the run was stopped")
    }
}

impl std::error::Error for Halted {}

/// Runs `f` with `pace`: a 429 is never a failure in it, and it stops at once on `halt`.
pub async fn paced<F: std::future::Future>(pace: Arc<Pace>, f: F) -> F::Output {
    PACE.scope(pace, f).await
}

/// What the running [`recording`] noted so far; empty outside one.
pub fn touched_now() -> Touched {
    TOUCHED
        .try_with(|t| t.lock().unwrap().clone())
        .unwrap_or_default()
}

#[derive(Clone)]
pub struct Discord {
    pub http: reqwest::Client,
    pub client_id: String,
    pub client_secret: String,
    pub bot_token: String,
    pub redirect_uri: String,
    /// Overridable (`DISCORD_API_BASE`) so the e2e script can point it at a mock.
    pub api: String,
    /// Bot GETs by path, with when they were fetched (None: 404).
    pub memo: crate::Shared<String, (Instant, Option<serde_json::Value>)>,
    pub limits: Arc<Limits>,
}

/// This process's view of Discord's rate limits; every bot request goes through [`Discord::send`].
#[derive(Default)]
pub struct Limits {
    limiter: std::sync::OnceLock<RateLimiter>,
    /// One lock per GET path, so handlers that ask at once share one request.
    flights: Mutex<std::collections::HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Counts writes: a GET that was under way during a write does not store its answer.
    writes: AtomicU64,
    /// The last answer Discord gave to each GET path, with when. Writes do not clear it: it is
    /// what Brim knows when Discord holds a read back ([`Discord::known`]).
    known: Mutex<std::collections::HashMap<String, (Instant, serde_json::Value)>>,
}

#[derive(Deserialize)]
pub struct User {
    pub id: String,
    pub username: String,
}

#[derive(Deserialize, serde::Serialize)]
pub struct Guild {
    pub id: String,
    pub name: String,
    pub icon: Option<String>,
    /// Only the user's own list (`guilds` scope) carries these; the bot's list leaves them empty.
    #[serde(default)]
    pub banner: Option<String>,
    #[serde(default)]
    pub owner: bool,
    #[serde(default)]
    pub permissions: String,
}

impl Guild {
    /// Discord lets a person add a bot only where they own the server or have Manage Server or Administrator.
    pub fn can_add_bot(&self) -> bool {
        const MANAGE_GUILD: u64 = 1 << 5;
        self.owner
            || self
                .permissions
                .parse::<u64>()
                .is_ok_and(|p| p & (ADMINISTRATOR | MANAGE_GUILD) != 0)
    }
}

/// The answer header when the page shows Brim's last read and not what Discord says now: the age of
/// it, and how long Discord asks Brim to wait (0: Discord is only slow), in seconds. The page says
/// so (`common::say_old` in the web app).
const KNOWN_HEADER: &str = "x-brim-known";

/// This page load uses an answer of this age, because Discord gave no new one.
pub(crate) fn used_known(age: Duration, wait: Duration) {
    let _ = KNOWN_AGE.try_with(|k| k.set(k.get().max(Some((age, wait)))));
}

/// Marks a page load that shows Brim's last read.
pub(crate) async fn mark_known(req: Request, next: Next) -> Response {
    if req.method() != axum::http::Method::GET {
        return next.run(req).await;
    }
    let run = async {
        let res = next.run(req).await;
        (res, KNOWN_AGE.with(std::cell::Cell::get))
    };
    let (mut res, used) = KNOWN_AGE.scope(Default::default(), run).await;
    if let Some((age, wait)) = used {
        let v = format!("{} {}", age.as_secs(), wait.as_secs_f64().ceil());
        let v = v.parse().expect("two numbers");
        res.headers_mut().insert(KNOWN_HEADER, v);
    }
    res
}

/// Discord answered 404: what the call named is not there. Asked of the status, never of the
/// text, which holds the URL with its ids.
pub(crate) fn not_found(e: &anyhow::Error) -> bool {
    e.downcast_ref::<reqwest::Error>().and_then(|e| e.status())
        == Some(reqwest::StatusCode::NOT_FOUND)
}

/// How long Discord asks Brim to wait, when that is what `e` says.
pub(crate) fn asked_to_wait(e: &anyhow::Error) -> Option<Duration> {
    e.chain()
        .find_map(|c| c.downcast_ref::<Limited>())
        .map(|l| l.0)
}

/// [`asked_to_wait`] as every page says it.
pub(crate) fn wait_text(wait: Duration) -> String {
    let secs = wait.as_secs_f64().ceil().max(1.0) as u64;
    let time = match secs {
        1 => "1 second".into(),
        2..=119 => format!("{secs} seconds"),
        _ => format!("{} minutes", secs.div_ceil(60)),
    };
    format!("Discord asks Brim to wait. Try again in {time}.")
}

/// The limiter's name of a call to `path` (`/guilds/1/channels?limit=2`).
fn endpoint(method: &reqwest::Method, path: &str) -> Result<Endpoint> {
    let method = match *method {
        reqwest::Method::GET => Method::Get,
        reqwest::Method::POST => Method::Post,
        reqwest::Method::PUT => Method::Put,
        reqwest::Method::PATCH => Method::Patch,
        reqwest::Method::DELETE => Method::Delete,
        _ => anyhow::bail!("Discord has no {method} call"),
    };
    let path = path.split('?').next().unwrap_or(path);
    let path = path.trim_start_matches('/').to_string();
    Ok(Endpoint { method, path })
}

fn app_owner(app: Option<&serde_json::Value>) -> Option<String> {
    let app = app?;
    app["team"]["owner_user_id"]
        .as_str()
        .or(app["owner"]["id"].as_str())
        .map(String::from)
}

impl Discord {
    pub fn authorize_url(&self, state: &str) -> String {
        format!(
            "https://discord.com/oauth2/authorize?response_type=code&client_id={}&scope=identify%20guilds&state={state}&redirect_uri={}",
            self.client_id,
            urlencode(&self.redirect_uri)
        )
    }

    /// The bot invite. It is a login too, so Discord sends the person back to the dashboard and
    /// not to its own last page.
    pub fn invite_url(&self, state: &str) -> String {
        format!(
            "https://discord.com/oauth2/authorize?response_type=code&client_id={}&scope=identify+guilds+bot+applications.commands&permissions=8&state={state}&redirect_uri={}",
            self.client_id,
            urlencode(&self.redirect_uri)
        )
    }

    /// The same invite with one server already chosen (the Servers page's Add to server button).
    pub fn invite_url_for(&self, guild_id: &str, state: &str) -> String {
        format!(
            "{}&guild_id={guild_id}&disable_guild_select=true",
            self.invite_url(state)
        )
    }

    /// The login's token and, after an invite, the server the bot was added to. Discord names the
    /// server in this answer; the `guild_id` in the callback's address is anyone's text.
    pub async fn exchange(&self, code: &str) -> Result<(String, Option<u64>)> {
        #[derive(Deserialize)]
        struct Added {
            id: String,
        }
        #[derive(Deserialize)]
        struct T {
            access_token: String,
            guild: Option<Added>,
        }
        let t: T = self
            .http
            .post(format!("{}/oauth2/token", self.api))
            .form(&[
                ("client_id", &self.client_id[..]),
                ("client_secret", &self.client_secret),
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", &self.redirect_uri),
            ])
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?;
        Ok((t.access_token, t.guild.and_then(|g| g.id.parse().ok())))
    }

    pub async fn me(&self, token: &str) -> Result<User> {
        Ok(self
            .http
            .get(format!("{}/users/@me", self.api))
            .bearer_auth(token)
            .send()
            .await?
            .error_for_status()?
            .json()
            .await?)
    }

    /// The user's servers; `None` when Discord refuses the user's token (revoked or expired).
    pub async fn user_guilds(&self, token: &str) -> Result<Option<Vec<Guild>>> {
        let r = self
            .http
            .get(format!("{}/users/@me/guilds", self.api))
            .bearer_auth(token)
            .send()
            .await?;
        if r.status() == reqwest::StatusCode::UNAUTHORIZED {
            return Ok(None);
        }
        Ok(Some(r.error_for_status()?.json().await?))
    }

    /// Loads the custom emoji ids, as the bot does, for the messages the dashboard sends.
    pub async fn load_emojis(&self) -> Result<()> {
        #[derive(Deserialize)]
        struct E {
            name: String,
            id: String,
        }
        #[derive(Deserialize)]
        struct List {
            items: Vec<E>,
        }
        let list: List = serde_json::from_value(
            self.call(
                reqwest::Method::GET,
                &format!("/applications/{}/emojis", self.client_id),
                None,
            )
            .await?,
        )?;
        brim_logging::emoji::load(
            list.items
                .into_iter()
                .filter_map(|e| Some((e.name, e.id.parse().ok()?))),
        );
        Ok(())
    }

    /// A bot GET reused for [`MEMO_TTL`]; None when Discord answers 404.
    pub(crate) async fn memo_get(&self, path: String) -> Result<Option<serde_json::Value>> {
        self.memo_get_within(path, MEMO_TTL).await
    }

    /// [`Self::memo_get`] reusing an answer only while it is younger than `max_age`.
    async fn memo_get_within(
        &self,
        path: String,
        max_age: Duration,
    ) -> Result<Option<serde_json::Value>> {
        self.shared_get(&path, max_age, true, PAGE).await
    }

    /// A bot GET that reuses an answer younger than `max_age`, and that handlers asking at once
    /// share. 404 is None when `none_on_404`, else an error like any other failed status. `wait`
    /// is how it waits for Discord's rate limit (see [`Self::send_now`]).
    async fn shared_get(
        &self,
        path: &str,
        max_age: Duration,
        none_on_404: bool,
        wait: (u32, Duration),
    ) -> Result<Option<serde_json::Value>> {
        // While a setup is planned, the server is the one in the plan.
        if let Some(r) = crate::plan::answer(&reqwest::Method::GET, path, None) {
            let r = r?;
            if none_on_404 && r.status() == 404 {
                return Ok(None);
            }
            return Ok(Some(r.error_for_status()?.json().await?));
        }
        let reuse = || {
            let m = self.memo.lock().unwrap();
            let (at, v) = m.get(path)?;
            (at.elapsed() < max_age && (none_on_404 || v.is_some())).then(|| v.clone())
        };
        if let Some(v) = reuse() {
            return Ok(v);
        }
        let flight = {
            let mut f = self.limits.flights.lock().unwrap();
            f.retain(|_, l| Arc::strong_count(l) > 1);
            f.entry(path.to_string()).or_default().clone()
        };
        let _one = flight.lock().await;
        if let Some(v) = reuse() {
            return Ok(v);
        }
        let writes = self.limits.writes.load(SeqCst);
        let r = self
            .send_now(reqwest::Method::GET, path, None, wait)
            .await?;
        let v = if none_on_404 && r.status() == 404 {
            None
        } else {
            let text = r.error_for_status()?.text().await?;
            // A bad body fails rather than being reused as Null; an empty one is Null.
            Some(match text.is_empty() {
                true => serde_json::Value::Null,
                false => serde_json::from_str(&text)?,
            })
        };
        if let Some(v) = &v {
            let mut k = self.limits.known.lock().unwrap();
            k.retain(|_, (at, _)| at.elapsed() < KNOWN_MAX);
            k.insert(path.to_string(), (Instant::now(), v.clone()));
        }
        let mut m = self.memo.lock().unwrap();
        if self.limits.writes.load(SeqCst) == writes {
            // shortcut: prunes the whole map on insert, fine for one process with a few thousand users.
            m.retain(|_, (at, _)| at.elapsed() < MEMO_TTL);
            m.insert(path.to_string(), (Instant::now(), v.clone()));
        }
        Ok(v)
    }

    /// How long Discord's rate limit holds GET `path` (or every request) from now.
    pub async fn held(&self, path: &str) -> Option<Duration> {
        let e = endpoint(&reqwest::Method::GET, path).ok()?;
        let wait = self.limiter().wait(e).await;
        (!wait.is_zero()).then_some(wait)
    }

    /// How many writes this process sent to Discord: a read from before a write may be out of date.
    pub fn writes(&self) -> u64 {
        self.limits.writes.load(SeqCst)
    }

    /// Bot GET through [`Self::shared_get`] (2 s); None when Discord answers 404.
    pub async fn get_json(&self, path: &str) -> Result<Option<serde_json::Value>> {
        self.shared_get(path, GET_TTL, true, PAGE).await
    }

    /// A GET for a check or a view, never for a write that acts on the answer: what Discord says
    /// now, or, when Discord holds the read back (its rate limit), the last answer Brim got in
    /// [`KNOWN_MAX`], at once and with no wait. So a settings save never fails or waits because
    /// Discord refused a read Brim has already made. An error only when Brim has no answer yet.
    pub async fn known(&self, path: &str) -> Result<serde_json::Value> {
        self.known_within(path, GET_TTL).await
    }

    /// [`Self::known`] for the bot's own member: reused for [`MEMO_TTL`], as [`Self::member`] is.
    pub async fn known_member(&self, guild: i64, user: &str) -> Result<serde_json::Value> {
        self.known_within(&format!("/guilds/{guild}/members/{user}"), MEMO_TTL)
            .await
    }

    async fn known_within(&self, path: &str, max_age: Duration) -> Result<serde_json::Value> {
        if crate::plan::holds(path) {
            let v = self.shared_get(path, max_age, false, AT_ONCE).await?;
            return Ok(v.unwrap_or_default());
        }
        let last = || {
            let k = self.limits.known.lock().unwrap();
            k.get(path)
                .filter(|(at, _)| at.elapsed() < KNOWN_MAX)
                .map(|(at, v)| (at.elapsed(), v.clone()))
        };
        let Some((age, had)) = last() else {
            let v = self.shared_get(path, max_age, false, PAGE).await?;
            return Ok(v.unwrap_or_default());
        };
        let known = |age, wait, had| {
            // Up to [`GET_TTL`], every read of a page is that old.
            if age > GET_TTL {
                used_known(age, wait);
            }
            Ok(had)
        };
        // Another request may wait for this path: do not wait behind it.
        if let Some(wait) = self.held(path).await {
            return known(age, wait, had);
        }
        match self.shared_get(path, max_age, false, AT_ONCE).await {
            Ok(v) => Ok(v.unwrap_or_default()),
            Err(e) => match asked_to_wait(&e) {
                Some(wait) => {
                    let (age, had) = last().unwrap_or((age, had));
                    known(age, wait, had)
                }
                None => Err(e),
            },
        }
    }

    /// Why each role Discord itself hands out cannot be a permit role (owner decision): linked roles,
    /// server subscription or purchase roles (their tags), and the roles Onboarding prompts give.
    /// A guild without Onboarding (404) has none of those; any other failed lookup is an error.
    pub async fn unpermittable_roles(
        &self,
        guild: i64,
    ) -> Result<std::collections::HashMap<String, &'static str>> {
        let mut out = std::collections::HashMap::new();
        let roles = self.memo_get(format!("/guilds/{guild}/roles")).await?;
        for r in roles.iter().filter_map(|v| v.as_array()).flatten() {
            let tags = &r["tags"];
            // Discord sends these flags as `null` when set, and leaves them out when not.
            let why = if tags.get("guild_connections").is_some() {
                "it is a linked role, which Discord gives for a connected account"
            } else if tags.get("subscription_listing_id").is_some()
                || tags.get("available_for_purchase").is_some()
            {
                "it is a server subscription or purchase role, which Discord gives to anyone who pays"
            } else {
                continue;
            };
            out.insert(r["id"].as_str().unwrap_or_default().to_string(), why);
        }
        let onboarding = self.memo_get(format!("/guilds/{guild}/onboarding")).await?;
        let ids = onboarding
            .iter()
            .flat_map(brim_core::permits::onboarding_roles);
        for id in ids {
            out.entry(id.to_string()).or_insert(ONBOARDING_WHY);
        }
        Ok(out)
    }

    /// The channels Discord Onboarding shows to every new member: Discord refuses to hide one from
    /// @everyone (code 350003). Only a Community server is asked. Not read: none, and that refusal
    /// is then met where it comes.
    pub async fn onboarding_channels(&self, guild: i64) -> Vec<u64> {
        let read = async {
            let info = self.known(&format!("/guilds/{guild}")).await?;
            let mut has = info["features"].as_array().into_iter().flatten();
            if !has.any(|f| f == "COMMUNITY") {
                return Ok(None);
            }
            self.memo_get(format!("/guilds/{guild}/onboarding")).await
        };
        let all = read.await.unwrap_or_else(|e| {
            tracing::warn!(guild, "reading Discord Onboarding failed: {e}");
            None
        });
        let all = all.filter(|o| o["enabled"] == true).unwrap_or_default();
        let ids = all["default_channel_ids"].as_array().into_iter().flatten();
        ids.filter_map(|c| c.as_str()?.parse().ok()).collect()
    }

    /// Ids of the guild's managed (bot, integration) roles, from the memoized role list.
    pub async fn managed_roles(&self, guild: i64) -> Result<Vec<String>> {
        let roles = self.memo_get(format!("/guilds/{guild}/roles")).await?;
        let roles = roles.iter().filter_map(|v| v.as_array()).flatten();
        let managed = roles.filter(|r| r["managed"] == true);
        Ok(managed
            .filter_map(|r| r["id"].as_str().map(String::from))
            .collect())
    }

    pub async fn guild_owner(&self, guild: i64) -> Result<String> {
        let g = self.memo_get(format!("/guilds/{guild}")).await?;
        g.as_ref()
            .and_then(|g| g["owner_id"].as_str())
            .map(String::from)
            .ok_or_else(|| anyhow::anyhow!("guild {guild} not found"))
    }

    /// The Discord owner from an answer at most 2 s old, for owner-only writes: the
    /// 30 s memo can still name the previous owner.
    pub async fn guild_owner_fresh(&self, guild: i64) -> Result<String> {
        let g = self
            .memo_get_within(format!("/guilds/{guild}"), Duration::from_secs(2))
            .await?;
        g.as_ref()
            .and_then(|g| g["owner_id"].as_str())
            .map(String::from)
            .ok_or_else(|| anyhow::anyhow!("guild {guild} not found"))
    }

    /// The server's name, or None when the bot is not in it.
    pub async fn guild_name(&self, guild: i64) -> Result<Option<String>> {
        let g = self.memo_get(format!("/guilds/{guild}")).await?;
        Ok(g.and_then(|g| g["name"].as_str().map(String::from)))
    }

    /// A role's name, or None when the server or the role is unknown.
    pub async fn role_name(&self, guild: i64, role: &str) -> Result<Option<String>> {
        let g = self.memo_get(format!("/guilds/{guild}")).await?;
        Ok(g.and_then(|g| {
            g["roles"].as_array()?.iter().find(|r| r["id"] == role)?["name"]
                .as_str()
                .map(String::from)
        }))
    }

    /// The server's name and approximate member count, or None when the bot is not in it.
    pub async fn guild_size(&self, guild: i64) -> Result<Option<(String, u64)>> {
        let g = self
            .memo_get(format!("/guilds/{guild}?with_counts=true"))
            .await?;
        Ok(g.map(|g| {
            let name = g["name"].as_str().unwrap_or_default().to_string();
            (name, g["approximate_member_count"].as_u64().unwrap_or(0))
        }))
    }

    /// The bot's own user id.
    pub async fn bot_id(&self) -> Result<String> {
        let me = self.memo_get("/users/@me".into()).await?;
        me.as_ref()
            .and_then(|m| m["id"].as_str())
            .map(String::from)
            .ok_or_else(|| anyhow::anyhow!("bot user not found"))
    }

    /// When the bot joined `guild` (its member's `joined_at`), or None when it is not in it.
    pub async fn bot_joined(&self, guild: i64) -> Result<Option<String>> {
        let id = self.bot_id().await?;
        let m = self
            .memo_get(format!("/guilds/{guild}/members/{id}"))
            .await?;
        Ok(m.and_then(|m| m["joined_at"].as_str().map(String::from)))
    }

    /// A Discord user (name, avatar, bot flag), or None for an unknown id.
    pub async fn user(&self, id: i64) -> Result<Option<serde_json::Value>> {
        self.memo_get(format!("/users/{id}")).await
    }

    /// The user id of the bot application's owner (the team owner for a team app).
    pub async fn bot_owner(&self) -> Result<String> {
        let app = self.memo_get("/applications/@me".into()).await?;
        app_owner(app.as_ref()).ok_or_else(|| anyhow::anyhow!("application has no owner"))
    }

    /// The bot's own user id; for older applications it is not the application id.
    pub async fn bot_user(&self) -> Result<i64> {
        let me = self.memo_get("/users/@me".into()).await?;
        me.as_ref()
            .and_then(|u| u["id"].as_str()?.parse().ok())
            .ok_or_else(|| anyhow::anyhow!("bot user not found"))
    }

    /// The member's role ids, or None when they are not in the guild.
    pub async fn member(&self, guild: i64, user: &str) -> Result<Option<Vec<String>>> {
        let m = self
            .memo_get(format!("/guilds/{guild}/members/{user}"))
            .await?;
        Ok(m.map(|m| {
            m["roles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|r| r.as_str().map(String::from))
                .collect()
        }))
    }

    /// Whether `user` is in `guild` now (no memo): a rescue claim right after joining must see it.
    pub async fn is_member_fresh(&self, guild: i64, user: i64) -> Result<bool> {
        let m = self
            .memo_get_within(format!("/guilds/{guild}/members/{user}"), Duration::ZERO)
            .await?;
        Ok(m.is_some())
    }

    /// Whether the member is a bot account, from the same memoized lookup as [`Discord::member`].
    pub async fn member_is_bot(&self, guild: i64, user: &str) -> Result<bool> {
        let m = self
            .memo_get(format!("/guilds/{guild}/members/{user}"))
            .await?;
        Ok(m.is_some_and(|m| m["user"]["bot"].as_bool() == Some(true)))
    }

    /// Whether `ch` is in `guild` and hidden from @everyone and from each main role, by the
    /// permissions a lock saved (as the bot's `events::public`): the bot's rule for log channels.
    pub async fn private_channel_of(&self, guild: i64, ch: &str, who: &Readers) -> Result<bool> {
        let c = self
            .call(reqwest::Method::GET, &format!("/channels/{ch}"), None)
            .await?;
        if c["guild_id"].as_str() != Some(&guild.to_string()) {
            return Ok(false);
        }
        let g = self.memo_get(format!("/guilds/{guild}")).await?;
        let perms = |id: &str| -> u64 {
            let live: u64 = g
                .as_ref()
                .and_then(|g| g["roles"].as_array())
                .into_iter()
                .flatten()
                .find(|r| r["id"].as_str() == Some(id))
                .and_then(|r| r["permissions"].as_str()?.parse().ok())
                .unwrap_or(0);
            // A lock strips permissions for its duration; the channel is public again once it ends.
            who.saved
                .iter()
                .filter(|(r, _)| r.to_string() == id)
                .fold(live, |p, (_, s)| p | s)
        };
        let bits = |o: &serde_json::Value, k: &str| {
            o[k].as_str()
                .and_then(|b| b.parse::<u64>().ok())
                .unwrap_or(0)
        };
        let ow = |id: u64| {
            c["permission_overwrites"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|o| {
                    o["id"].as_str() == Some(&id.to_string()) && o["type"].as_u64() != Some(1)
                })
                .map_or((0, 0), |o| (bits(o, "allow"), bits(o, "deny")))
        };
        let main: Vec<u64> = who.main.iter().filter_map(|r| r.parse().ok()).collect();
        Ok(!brim_antinuke::reach::public(
            |id| perms(&id.to_string()),
            ow,
            guild as u64,
            &main,
        ))
    }

    pub async fn member_roles(&self, guild: i64, user: &str) -> Result<Vec<String>> {
        Ok(self.member(guild, user).await?.unwrap_or_default())
    }

    /// Bot-authenticated call for the less common endpoints; returns the JSON body (Null when empty).
    pub async fn call(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<serde_json::Value> {
        if method == reqwest::Method::GET && body.is_none() {
            return Ok(self
                .shared_get(path, GET_TTL, false, PAGE)
                .await?
                .unwrap_or_default());
        }
        let made = method == reqwest::Method::POST;
        let text = self
            .send(method, path, body)
            .await?
            .error_for_status()?
            .text()
            .await?;
        let out: serde_json::Value = serde_json::from_str(&text).unwrap_or_default();
        if made {
            let _ = TOUCHED.try_with(|t| t.lock().unwrap().made(path, &out));
        }
        Ok(out)
    }

    /// DMs `user` the built-in message `key` (a server's saved copy, else the default), with mentions disabled.
    pub async fn dm(
        &self,
        db: &sqlx::PgPool,
        guild: Option<i64>,
        user: i64,
        key: &str,
        vars: &[(&str, &str)],
    ) -> Result<()> {
        let locked = brim_logging::botmsg::find(key).is_none_or(|d| d.locked);
        // A bot-wide entry's one copy is under guild 0, also when the DM is about a server.
        let scope = if brim_logging::botmsg::BOT_WIDE.contains(&key) {
            Some(0)
        } else {
            guild
        };
        let stored: Option<serde_json::Value> = match scope.filter(|_| !locked) {
            Some(g) => {
                sqlx::query_scalar(
                    "select message from bot_messages where guild_id = $1 and key = $2",
                )
                .bind(g)
                .bind(key)
                .fetch_optional(db)
                .await?
            }
            None => None,
        };
        let mut stored = stored;
        if let Some(m) = stored.as_mut() {
            // Who gets it and the server, looked up only when the edited version names them.
            let used = brim_logging::botmsg::common_used(key, m);
            let name = match used.contains(&"member.username") {
                true => self
                    .call(reqwest::Method::GET, &format!("/users/{user}"), None)
                    .await
                    .ok()
                    .and_then(|u| u["username"].as_str().map(String::from))
                    .unwrap_or_else(|| user.to_string()),
                false => String::new(),
            };
            let server = match guild.filter(|_| used.contains(&"guild.name")) {
                Some(g) => self.guild_name(g).await.ok().flatten().unwrap_or_default(),
                None => String::new(),
            };
            brim_logging::botmsg::fill_common(key, m, Some(user as u64), &name, &server);
        }
        let m = brim_logging::botmsg::render(key, stored.as_ref(), vars);
        let ch = self
            .call(
                reqwest::Method::POST,
                "/users/@me/channels",
                Some(json!({"recipient_id": user.to_string()})),
            )
            .await?;
        let ch = ch["id"].as_str().context("no DM channel id")?;
        self.call(
            reqwest::Method::POST,
            &format!("/channels/{ch}/messages"),
            Some(json!({"content": m["content"], "embeds": m["embeds"], "allowed_mentions": {"parse": []}})),
        )
        .await?;
        Ok(())
    }

    /// Like `call` but hands back the raw response, for callers that branch on the status. A 429 is
    /// the error [`Limited`], as for every call.
    pub async fn send(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
    ) -> Result<reqwest::Response> {
        let planned = crate::plan::answer(&method, path, body.as_ref());
        if method == reqwest::Method::GET {
            return match planned {
                Some(r) => r,
                None => self.send_now(method, path, body, PAGE).await,
            };
        }
        // Only a write Discord took is noted.
        let noted = TOUCHED.try_with(|_| body.clone()).ok();
        let r = match planned {
            Some(r) => r?,
            None => self.send_now(method, path, body, PAGE).await?,
        };
        if let Some(body) = noted.filter(|_| r.status().is_success()) {
            let _ = TOUCHED.try_with(|t| t.lock().unwrap().note(path, body.as_ref()));
        }
        Ok(r)
    }

    /// The limiter of this process.
    pub fn limiter(&self) -> &RateLimiter {
        self.limits.limiter.get_or_init(|| {
            // Only Discord itself counts these calls together with the bot's.
            let shared = self.api.starts_with("https://discord.com/");
            waits::dashboard(if shared { waits::DASHBOARD_CALLS } else { 1000 })
        })
    }

    /// Sends when Discord takes it. A wait past the budget comes back at once as [`Limited`], before
    /// the call goes out. A background run ([`paced`]) has no budget and no last try.
    async fn send_now(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<serde_json::Value>,
        (tries, budget): (u32, Duration),
    ) -> Result<reqwest::Response> {
        let endpoint = endpoint(&method, path)?;
        let pace = PACE.try_with(Arc::clone).ok();
        let start = Instant::now();
        let mut tried = 0;
        loop {
            let left = match &pace {
                // It looks at `halt` between short waits.
                Some(_) => Duration::from_secs(3),
                None => budget.saturating_sub(start.elapsed()),
            };
            let permit = self.limiter().acquire_within(endpoint.clone(), Some(left));
            let permit = match (permit.await, &pace) {
                (Ok(p), _) => p,
                (Err(wait), Some(p)) => {
                    p.wait(Instant::now() + wait).await?;
                    continue;
                }
                (Err(wait), None) => return Err(Limited(wait).into()),
            };
            if let Some(p) = &pace {
                p.go()?;
            }
            let mut r = self
                .http
                .request(method.clone(), format!("{}{path}", self.api))
                .header("Authorization", format!("Bot {}", self.bot_token));
            if let Some(b) = &body {
                r = r.json(b);
            }
            // Without the URL: a webhook path holds its token, and errors end up in logs.
            let res = r.send().await.map_err(reqwest::Error::without_url)?;
            if method != reqwest::Method::GET {
                // Fresh data after a fix: no GET answer from before this write is reused.
                let mut m = self.memo.lock().unwrap();
                self.limits.writes.fetch_add(1, SeqCst);
                m.clear();
            }
            let answer = limits(&res);
            let (wait, own) = (answer.wait(), answer.own_wait(&endpoint));
            permit.answered(answer);
            let Some(wait) = wait else {
                return Ok(res);
            };
            // Which limit it was: "user" (this bot), "global" or "shared" (the resource's).
            let scope = res.headers().get("x-ratelimit-scope");
            tracing::info!(%method, path = path.split('?').next(), ?scope, ?wait, "Discord answered 429");
            if pace.is_none() && (tried == tries || start.elapsed() + wait > budget) {
                return Err(Limited(wait).into());
            }
            match (own, &pace) {
                (Some(own), Some(p)) => p.wait(Instant::now() + own).await?,
                (Some(own), None) => tokio::time::sleep(own).await,
                // The limiter holds the next try.
                (None, _) => {}
            }
            tried = tried.saturating_add(1);
        }
    }

    /// Posts a log embed of `guild` with mentions disabled.
    pub async fn post_log(
        &self,
        guild: i64,
        who: &Readers,
        channel: &str,
        log: brim_logging::Log,
    ) -> Result<()> {
        self.post_log_with(guild, who, channel, log, serde_json::json!([]))
            .await
            .map(drop)
    }

    /// [`Self::post_log`] with message components (raw JSON action rows).
    /// Only to a private channel of `guild`, checked at send time: a stored id from before the
    /// save-time checks must not post one server's log into another, or where every member reads it.
    pub async fn post_log_with(
        &self,
        guild: i64,
        who: &Readers,
        channel: &str,
        log: brim_logging::Log,
        components: serde_json::Value,
    ) -> Result<String> {
        let embed = serde_json::to_value(log.build())?;
        self.post_embed_with(guild, who, channel, embed, components)
            .await
    }

    /// [`Self::post_log_with`] for a finished embed (JSON, one [`framed`] already).
    pub async fn post_embed_with(
        &self,
        guild: i64,
        who: &Readers,
        channel: &str,
        embed: serde_json::Value,
        components: serde_json::Value,
    ) -> Result<String> {
        anyhow::ensure!(
            self.private_channel_of(guild, channel, who).await?,
            "not posting to channel {channel}: it is not in this server, or every member can read it; pick a private log channel of this server"
        );
        let sent = self
            .call(
                reqwest::Method::POST,
                &format!("/channels/{channel}/messages"),
                Some(json!({"embeds": [embed], "components": components, "allowed_mentions": {"parse": []}})),
            )
            .await?;
        Ok(sent["id"].as_str().unwrap_or_default().to_string())
    }
}

/// `log` with this server's edited version laid over it (Bot messages page): its own entry
/// first, else the frame of its group `group` (`log.<group>`). The copy's fields are added to the
/// log's own (the appeal answers stay). A failed read sends the log as built.
pub async fn framed(
    db: &sqlx::PgPool,
    guild: i64,
    group: &str,
    log: brim_logging::Log,
) -> serde_json::Value {
    use brim_logging::botmsg;
    let (entry, vars) = log.meta();
    let keys: Vec<String> = entry
        .map(String::from)
        .into_iter()
        .chain([group.to_string()])
        .collect();
    let vars = vars.to_vec();
    let embed = log.build();
    for k in &keys {
        if botmsg::find(k).is_none_or(|d| d.locked) {
            continue;
        }
        let stored: Option<serde_json::Value> =
            sqlx::query_scalar("select message from bot_messages where guild_id = $1 and key = $2")
                .bind(guild)
                .bind(k)
                .fetch_optional(db)
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!("reading the edited log failed: {e:#}");
                    None
                });
        // A copy that lost a required fact is never sent (`render` would fall back anyway).
        if let Some(s) = stored.filter(|s| botmsg::missing_text(k, s).is_none()) {
            let mut e = brim_logging::overlay::over(k, &s, &embed, &vars, false);
            brim_logging::titles::retitle(group, &embed, &mut e);
            return serde_json::to_value(e).unwrap_or_default();
        }
    }
    let mut shown = embed.clone();
    brim_logging::titles::retitle(group, &embed, &mut shown);
    serde_json::to_value(shown).unwrap_or_default()
}

/// Who every member is, for [`Discord::private_channel_of`]: the main roles (`lockdown.main_roles`)
/// and the role permissions the active locks saved.
pub struct Readers {
    pub main: Vec<String>,
    pub saved: Vec<(u64, u64)>,
}

impl Readers {
    pub async fn load(db: &sqlx::PgPool, guild: i64, config: &serde_json::Value) -> Result<Self> {
        let main = config["lockdown"]["main_roles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| {
                r.as_str()
                    .map(String::from)
                    .or_else(|| r.as_u64().map(|n| n.to_string()))
            })
            .collect();
        let saved = brim_automod::store::locks(db, guild as u64)
            .await?
            .into_iter()
            .flat_map(|l| l.role_perms)
            .collect();
        Ok(Self { main, saved })
    }
}

pub(crate) fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::response::IntoResponse;
    use serde_json::json;

    /// Channel, role and server writes are noted; message posts and pins are not.
    #[test]
    fn a_recording_notes_setup_writes_only() {
        let mut t = Touched::default();
        t.note("/channels/5/permissions/9", None);
        t.note("/channels/6", None);
        t.note("/channels/7/messages", None);
        t.note("/channels/7/messages/pins/3", None);
        t.note("/guilds/1/channels", Some(&json!([{"id": "8"}, {"id": 4}])));
        t.note("/guilds/1/roles", Some(&json!([{"id": "21"}])));
        t.note("/guilds/1/roles/22", None);
        t.note("/guilds/1/members/2/roles/23", None);
        t.note("/guilds/1", Some(&json!({"verification_level": 2})));
        t.note(
            "/guilds/1/channels",
            Some(&json!([{"id": "9", "parent_id": null}])),
        );
        t.note("/channels/10", Some(&json!({"name": "a"})));
        t.note("/channels/10", Some(&json!({"topic": "b"})));
        t.note("/guilds/1/roles/24", Some(&json!({"color": 3})));
        t.made("/guilds/1/channels", &json!({"id": "30"}));
        t.made("/guilds/1/roles", &json!({"id": "31"}));
        t.made("/channels/7/messages", &json!({"id": "32"}));
        assert_eq!(
            serde_json::Value::Object(t.channel_fields[&10].clone()),
            json!({"name": "a", "topic": "b"})
        );
        assert_eq!(
            serde_json::Value::Object(t.role_fields[&24].clone()),
            json!({"color": 3})
        );
        // A whole channel only when written as a whole or made; an overwrite or a move alone.
        assert_eq!(t.channels.into_iter().collect::<Vec<_>>(), [6, 30]);
        assert_eq!(t.overwrites.into_iter().collect::<Vec<_>>(), [(5, 9)]);
        assert_eq!(
            t.moved_channels.into_iter().collect::<Vec<_>>(),
            [(4, false), (8, false), (9, true)]
        );
        assert_eq!(t.moved_roles.into_iter().collect::<Vec<_>>(), [21]);
        assert_eq!(t.roles.into_iter().collect::<Vec<_>>(), [22, 31]);
        assert_eq!(
            t.settings.into_iter().collect::<Vec<_>>(),
            ["verification_level"]
        );
        assert_eq!((t.made_channels, t.made_roles), (vec![30], vec![31]));
    }

    #[test]
    fn a_person_may_add_the_bot_with_manage_server_administrator_or_ownership() {
        let g = |owner: bool, p: &str| Guild {
            id: "1".into(),
            name: "n".into(),
            icon: None,
            banner: None,
            owner,
            permissions: p.into(),
        };
        assert!(g(true, "0").can_add_bot());
        assert!(g(false, "32").can_add_bot());
        assert!(g(false, "8").can_add_bot());
        assert!(!g(false, "2048").can_add_bot());
        assert!(!g(false, "").can_add_bot());
    }

    #[test]
    fn app_owner_prefers_the_team_owner() {
        let solo = json!({"owner": {"id": "1"}});
        let team = json!({"owner": {"id": "9"}, "team": {"owner_user_id": "2"}});
        assert_eq!(app_owner(Some(&solo)).as_deref(), Some("1"));
        assert_eq!(app_owner(Some(&team)).as_deref(), Some("2"));
        assert_eq!(app_owner(None), None);
    }

    #[tokio::test]
    async fn send_retries_after_429() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static HITS: AtomicU32 = AtomicU32::new(0);
        let app = axum::Router::new().route(
            "/x",
            axum::routing::get(|| async {
                if HITS.fetch_add(1, Ordering::SeqCst) < 2 {
                    (
                        axum::http::StatusCode::TOO_MANY_REQUESTS,
                        [
                            ("retry-after", "0"),
                            ("x-ratelimit-bucket", "b"),
                            ("x-ratelimit-limit", "5"),
                            ("x-ratelimit-remaining", "0"),
                            ("x-ratelimit-reset-after", "0.1"),
                        ],
                    )
                        .into_response()
                } else {
                    "{}".into_response()
                }
            }),
        );
        // A wait longer than the budget comes back at once instead of retrying too early.
        let app = app.route(
            "/long",
            axum::routing::get(|| async {
                (
                    axum::http::StatusCode::TOO_MANY_REQUESTS,
                    [("retry-after", "40")],
                )
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        let d = mock(api);
        let res = d.send(reqwest::Method::GET, "/x", None).await.unwrap();
        assert!(res.status().is_success());
        assert_eq!(HITS.load(Ordering::SeqCst), 3);
        let at = std::time::Instant::now();
        let res = d.send(reqwest::Method::GET, "/long", None).await;
        assert!(asked_to_wait(&res.unwrap_err()) > Some(Duration::from_secs(38)));
        assert!(at.elapsed() < Duration::from_secs(2));
    }

    /// A read Discord holds back (429) gives what Brim knows, at once; a fresh `call` still says 429.
    #[tokio::test]
    async fn a_held_read_gives_the_last_known_answer_at_once() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static HITS: AtomicU32 = AtomicU32::new(0);
        let app = axum::Router::new().route(
            "/guilds/1/channels",
            axum::routing::get(|| async {
                match HITS.fetch_add(1, Ordering::SeqCst) {
                    0 => r#"[{"id": "5"}]"#.into_response(),
                    _ => (
                        axum::http::StatusCode::TOO_MANY_REQUESTS,
                        [
                            ("retry-after", "1"),
                            ("x-ratelimit-scope", "user"),
                            ("x-ratelimit-bucket", "b"),
                            ("x-ratelimit-limit", "10"),
                            ("x-ratelimit-remaining", "0"),
                            ("x-ratelimit-reset-after", "20"),
                        ],
                    )
                        .into_response(),
                }
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        let d = mock(api);
        let path = "/guilds/1/channels";
        // Nothing known yet: the answer is Discord's.
        assert_eq!(d.known(path).await.unwrap(), json!([{"id": "5"}]));
        d.memo.lock().unwrap().clear();
        let at = std::time::Instant::now();
        assert_eq!(d.known(path).await.unwrap(), json!([{"id": "5"}]));
        assert_eq!(HITS.load(Ordering::SeqCst), 2, "one try, no retry");
        assert!(
            at.elapsed() < Duration::from_millis(900),
            "no wait on the 429"
        );
        // While the limit holds, no request goes out.
        assert_eq!(d.known(path).await.unwrap(), json!([{"id": "5"}]));
        assert_eq!(HITS.load(Ordering::SeqCst), 2);
        let e = d.call(reqwest::Method::GET, path, None).await.unwrap_err();
        assert!(asked_to_wait(&e).is_some(), "{e:?}");
    }

    /// A wait that Discord has told is an answer with its seconds, and no call goes out for it. A
    /// page that shows the last read says how old it is, and one that shows a new read does not.
    #[tokio::test]
    async fn a_known_wait_sends_no_call_and_an_old_read_says_its_age() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static HITS: AtomicU32 = AtomicU32::new(0);
        let app = axum::Router::new().route(
            "/guilds/1/channels",
            axum::routing::get(|| async {
                HITS.fetch_add(1, Ordering::SeqCst);
                let limits = [
                    ("x-ratelimit-bucket", "b"),
                    ("x-ratelimit-limit", "10"),
                    ("x-ratelimit-remaining", "0"),
                    ("x-ratelimit-reset-after", "42"),
                ];
                (limits, r#"[{"id": "5"}]"#)
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        let path = "/guilds/1/channels";
        let d = Arc::new(mock(api));
        let page = axum::Router::new()
            .route(
                "/",
                axum::routing::get({
                    let d = d.clone();
                    move || async move { d.known(path).await.unwrap().to_string() }
                }),
            )
            .layer(axum::middleware::from_fn(mark_known));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, page).await });
        let age = || async {
            let r = reqwest::get(&at).await.unwrap();
            let age = r.headers().get(KNOWN_HEADER).cloned();
            assert_eq!(r.text().await.unwrap(), r#"[{"id":"5"}]"#);
            age.map(|a| a.to_str().unwrap().to_string())
        };
        assert_eq!(age().await, None);
        tokio::time::sleep(GET_TTL + Duration::from_millis(1100)).await;
        let said = age().await.unwrap();
        let (age, wait) = said.split_once(' ').unwrap();
        assert_eq!(age, "3");
        assert!((36..=39).contains(&wait.parse::<u64>().unwrap()), "{said}");
        let e = d.call(reqwest::Method::GET, path, None).await.unwrap_err();
        assert_eq!(HITS.load(Ordering::SeqCst), 1);
        let r = crate::ApiError::from(e).into_response();
        assert_eq!(r.status(), 429);
        let text = axum::body::to_bytes(r.into_body(), 500).await.unwrap();
        let text = String::from_utf8(text.to_vec()).unwrap();
        assert!(
            text.contains("Discord asks Brim to wait. Try again in 3")
                && text.contains(" seconds."),
            "{text}"
        );
    }

    #[test]
    fn a_wait_is_told_in_seconds_or_minutes() {
        let t = |ms| wait_text(Duration::from_millis(ms));
        assert!(t(200).ends_with("in 1 second."));
        assert!(t(41_200).ends_with("in 42 seconds."));
        assert!(t(121_000).ends_with("in 3 minutes."));
    }

    fn mock(api: String) -> Discord {
        Discord {
            http: reqwest::Client::new(),
            client_id: String::new(),
            client_secret: String::new(),
            bot_token: String::new(),
            redirect_uri: String::new(),
            api,
            memo: Default::default(),
            limits: Default::default(),
        }
    }

    #[tokio::test]
    async fn parallel_gets_share_one_request_and_a_write_clears_them() {
        use std::sync::atomic::{AtomicU32, Ordering};
        static GETS: AtomicU32 = AtomicU32::new(0);
        let app = axum::Router::new().route(
            "/guilds/1/channels",
            axum::routing::get(|| async {
                GETS.fetch_add(1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(50)).await;
                "[]"
            })
            .patch(|| async { "[]" }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        let d = mock(api);
        let get = || d.call(reqwest::Method::GET, "/guilds/1/channels", None);
        let (a, b, c) = tokio::join!(get(), get(), get());
        assert!(a.is_ok() && b.is_ok() && c.is_ok());
        assert_eq!(GETS.load(Ordering::SeqCst), 1);
        let patch = d.call(
            reqwest::Method::PATCH,
            "/guilds/1/channels",
            Some(json!([])),
        );
        patch.await.unwrap();
        get().await.unwrap();
        assert_eq!(
            GETS.load(Ordering::SeqCst),
            2,
            "a write must not leave the old answer"
        );
    }

    #[tokio::test]
    async fn a_used_up_bucket_makes_the_next_request_wait() {
        let app = axum::Router::new().route(
            "/x",
            axum::routing::post(|| async {
                (
                    [
                        ("x-ratelimit-bucket", "b"),
                        ("x-ratelimit-limit", "5"),
                        ("x-ratelimit-remaining", "0"),
                        ("x-ratelimit-reset-after", "0.4"),
                    ],
                    "{}",
                )
            }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        let d = mock(api);
        d.call(reqwest::Method::POST, "/x", Some(json!({})))
            .await
            .unwrap();
        let at = std::time::Instant::now();
        d.call(reqwest::Method::POST, "/x", Some(json!({})))
            .await
            .unwrap();
        assert!(at.elapsed() >= Duration::from_millis(350));
    }
}
