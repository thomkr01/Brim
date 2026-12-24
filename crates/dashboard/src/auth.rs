use crate::{ApiError, AppState};
use axum::extract::ConnectInfo;
use axum::{
    extract::{FromRequestParts, Query, Request, State},
    http::{request::Parts, Method, StatusCode},
    middleware::Next,
    response::{Html, IntoResponse, Redirect, Response},
    Json,
};
use axum_extra::extract::cookie::{Cookie, CookieJar, SameSite};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use chrono::{DateTime, Duration, Utc};
use serde::Deserialize;
use serde_json::json;
use sha2::Sha256;
use std::net::{IpAddr, SocketAddr};
use std::sync::Mutex;
use std::time::{Duration as StdDuration, Instant};

pub(crate) const STEP_UP_MINUTES: i64 = 10;
/// A session nobody used for this long has ended.
const IDLE_HOURS: i32 = 24;
/// Wrong TOTP codes allowed per user within `TOTP_WINDOW_MINUTES`.
pub(crate) const TOTP_FAILS: i64 = 5;
pub(crate) const TOTP_WINDOW_MINUTES: i32 = 10;
/// Requests a session may make at once, refilled at `RATE` per second. Two page loads in a row
/// (the Tickets tab alone sends about 12) must fit, or the second page shows nothing.
pub(crate) const BURST: f64 = 40.0;
const RATE: f64 = 20.0;

pub use brim_core::ratelimit::Bucket;

/// The client address: the tunnel's `CF-Connecting-IP` (kept only from the tunnel, see [`edge_only`]),
/// else the connection's own address.
fn client(req: &Request) -> String {
    client_of(req.headers(), peer(req))
}

/// [`client`] from the headers (after [`edge_only`]) and the connection's address.
pub(crate) fn client_of(h: &axum::http::HeaderMap, peer: Option<IpAddr>) -> String {
    h.get("cf-connecting-ip")
        .and_then(|v| v.to_str().ok())
        .map(String::from)
        .or_else(|| peer.map(|ip| ip.to_string()))
        .unwrap_or_default()
}

fn peer(req: &Request) -> Option<IpAddr> {
    req.extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|c| c.0.ip())
}

/// 429 for a session that sends more than `BURST` requests at once (Discord's limit is the bot's, shared),
/// and for a client address that sends more than four times that, so requests without a login or with
/// a made-up session id are limited too (security review t-edge-unknown-rules).
pub async fn rate_limit(State(st): State<AppState>, req: Request, next: Next) -> Response {
    let sid = sid_of(&CookieJar::from_headers(req.headers()), st.secure).map(|c| c.0);
    let ok = brim_core::ratelimit::take(
        &st.rate,
        &format!("ip:{}", brim_core::ratelimit::ip_key(&client(&req))),
        4.0 * BURST,
        4.0 * RATE,
    ) && sid
        .is_none_or(|sid| brim_core::ratelimit::take(&st.rate, &format!("sid:{sid}"), BURST, RATE));
    if !ok {
        return ApiError::TooMany(
            "You are sending requests too fast. Wait a second and try again.".into(),
        )
        .into_response();
    }
    next.run(req).await
}

/// The compose service of the Cloudflare Tunnel (DEPLOY.md 2): the only sender whose
/// `CF-Connecting-IP` is believed.
const EDGE_HOST: &str = "cloudflared";

/// The tunnel container's addresses, looked up again after 30 s (a restarted container gets a new one).
static EDGE: Mutex<Option<(Instant, Vec<IpAddr>)>> = Mutex::new(None);

async fn from_edge(ip: IpAddr) -> bool {
    let cached = EDGE
        .lock()
        .unwrap()
        .as_ref()
        .filter(|(at, _)| at.elapsed() < StdDuration::from_secs(30))
        .map(|(_, ips)| ips.clone());
    let ips = match cached {
        Some(ips) => ips,
        None => {
            let ips: Vec<IpAddr> = tokio::net::lookup_host((EDGE_HOST, 0))
                .await
                .map(|a| a.map(|a| a.ip()).collect())
                .unwrap_or_default();
            // A failed lookup is not kept: the next request with the header asks again.
            if !ips.is_empty() {
                *EDGE.lock().unwrap() = Some((Instant::now(), ips.clone()));
            } else {
                edge_lookup_failed();
            }
            ips
        }
    };
    ips.contains(&ip)
}

/// Says once a minute that the tunnel container was not found: until it is, every visitor counts as
/// the tunnel's own address (one shared rate limit bucket) and web verification gets no address.
fn edge_lookup_failed() {
    static LAST: Mutex<Option<Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if last.is_none_or(|t| t.elapsed() >= StdDuration::from_secs(60)) {
        *last = Some(Instant::now());
        tracing::warn!(
            "the {EDGE_HOST} container was not found: visitor addresses are not read, all visitors share one rate limit and web verification cannot check addresses"
        );
    }
}

/// Drops `CF-Connecting-IP` unless the connection comes from the tunnel container. From the host or
/// another container the header is the sender's own claim, which would pass web verification's
/// alt-account and VPN checks with a made-up address (security review t-eo-ip-header-forgery).
pub async fn edge_only(mut req: Request, next: Next) -> Response {
    if req.headers().contains_key("cf-connecting-ip") {
        let trusted = match peer(&req) {
            Some(ip) => from_edge(ip).await,
            None => false,
        };
        if !trusted {
            req.headers_mut().remove("cf-connecting-ip");
        }
    }
    next.run(req).await
}

pub fn token() -> String {
    let mut b = [0u8; 32];
    rand::fill(&mut b);
    B64.encode(b)
}

/// The name a cookie has. On https it gets the `__Host-` prefix: the browser then keeps it only with
/// Secure, `Path=/` and no Domain, so a sibling subdomain cannot plant a session or a login state
/// (session fixation). A local http run keeps the plain names, because a browser refuses a
/// `__Host-` cookie without Secure.
pub(crate) fn name(base: &'static str, secure: bool) -> &'static str {
    match (base, secure) {
        ("sid", true) => "__Host-sid",
        ("oauth_state", true) => "__Host-oauth_state",
        ("login_next", true) => "__Host-login_next",
        _ => base,
    }
}

/// The session cookie, and whether it came under the old plain name `sid`. On https that name is
/// read only for the sessions made before the move to `__Host-sid` (`dash_session.old_cookie`,
/// migration 4270): a login stays open across the update, and a planted `sid` of a newer session
/// is refused.
pub(crate) fn sid_of(jar: &CookieJar, secure: bool) -> Option<(String, bool)> {
    if let Some(c) = jar.get(name("sid", secure)) {
        return Some((c.value().to_string(), false));
    }
    jar.get("sid")
        .filter(|_| secure)
        .map(|c| (c.value().to_string(), true))
}

/// Sets the session cookie, and removes an old plain `sid` that would otherwise stay in the browser.
pub(crate) fn set_sid(jar: CookieJar, sid: String, secure: bool) -> CookieJar {
    drop_sid(jar, secure).add(cookie("sid", sid, secure))
}

/// Removes the session cookie under both names.
pub(crate) fn drop_sid(jar: CookieJar, secure: bool) -> CookieJar {
    let jar = jar.remove(cookie("sid", String::new(), secure));
    if secure && jar.get("sid").is_some() {
        // The old cookie was set Secure on `Path=/`; the removal matches it.
        let old = Cookie::build(("sid", ""))
            .http_only(true)
            .same_site(SameSite::Lax)
            .secure(true)
            .path("/");
        jar.remove(old)
    } else {
        jar
    }
}

/// Also the removal cookie (`jar.remove(cookie(name, ..))`): a removal needs the same `Path=/`, or the
/// browser applies it to `/auth` only and keeps the cookie. `base` is the plain name; see [`name`].
pub(crate) fn cookie(base: &'static str, val: String, secure: bool) -> Cookie<'static> {
    Cookie::build((name(base, secure), val))
        .http_only(true)
        .same_site(SameSite::Lax)
        .secure(secure)
        .path("/")
        .build()
}

/// A dashboard session. The MCP write path (`mcp.rs`) puts one in the request's extensions instead of a cookie.
#[derive(Clone)]
pub struct Sess {
    /// The row id: the hash of the cookie ([`sid_hash`]), never the cookie itself.
    pub id: String,
    pub user_id: i64,
    pub username: String,
    pub access_token: String,
    /// A fresh step-up, wherever it was done: enough for the account pages (profile, update).
    pub stepped_up: bool,
    /// The server the step-up was done for; a server's routes accept it there only.
    pub step_up_guild: Option<i64>,
    pub csrf: String,
}

impl Sess {
    /// A fresh 2FA step-up done for `guild` (security review): one server, never all of them.
    pub fn stepped_up_for(&self, guild: i64) -> bool {
        self.stepped_up && self.step_up_guild == Some(guild)
    }
}

impl FromRequestParts<AppState> for Sess {
    type Rejection = ApiError;
    async fn from_request_parts(parts: &mut Parts, st: &AppState) -> Result<Self, ApiError> {
        // Only code in this process can set extensions; a client cannot.
        if let Some(s) = parts.extensions.get::<Sess>() {
            return Ok(s.clone());
        }
        let jar = CookieJar::from_headers(&parts.headers);
        let (sid, old) = sid_of(&jar, st.secure).ok_or(ApiError::Unauthorized)?;
        let id = sid_hash(&sid);
        // A login lasts 7 days, and ends after 24 hours without use (owner decision, security review).
        #[allow(clippy::type_complexity)]
        let row: (i64, String, String, String, Option<DateTime<Utc>>, Option<i64>, bool, bool) = sqlx::query_as(
            "select user_id, username, access_token, csrf, step_up_until, step_up_guild, last_seen_at < now() - interval '5 minutes', verify_only
             from dash_session where id = $1 and expires_at > now() and last_seen_at > now() - make_interval(hours => $2)
               and (old_cookie or not $3)",
        ).bind(&id).bind(IDLE_HOURS).bind(old).fetch_optional(&st.db).await?.ok_or(ApiError::Unauthorized)?;
        let (user_id, username, access_token, csrf, step_up, step_up_guild, stale, verify_only) =
            row;
        // A login for web verification opens the verification page and nothing else.
        if verify_only && !one_page_path(parts.uri.path()) {
            return Err(ApiError::Unauthorized);
        }
        // At most one write per 5 minutes per session, not one per request.
        if stale {
            sqlx::query("update dash_session set last_seen_at = now() where id = $1")
                .bind(&id)
                .execute(&st.db)
                .await?;
        }
        let access_token = open_token(st, &sid, &access_token);
        // CSRF: every state-changing request must echo the per-session token.
        if !csrf_ok(
            &parts.method,
            parts
                .headers
                .get("x-csrf-token")
                .and_then(|v| v.to_str().ok()),
            &csrf,
        ) {
            return Err(ApiError::Forbidden("bad csrf token"));
        }
        Ok(Sess {
            id,
            user_id,
            username,
            access_token,
            stepped_up: step_up.is_some_and(|t| t > Utc::now()),
            step_up_guild,
            csrf,
        })
    }
}

/// Safe methods need no token; everything else must echo the session's.
fn csrf_ok(method: &Method, header: Option<&str>, csrf: &str) -> bool {
    matches!(*method, Method::GET | Method::HEAD | Method::OPTIONS) || header == Some(csrf)
}

#[derive(Deserialize)]
pub struct Login {
    next: Option<String>,
}

/// The pages a short login opens and nothing else: web verification and the person's own data page.
fn one_page_path(p: &str) -> bool {
    p.starts_with("/verify/") || p == crate::mydata::PATH || p == crate::mydata::FILE
}

pub async fn login(
    State(st): State<AppState>,
    jar: CookieJar,
    Query(q): Query<Login>,
) -> impl IntoResponse {
    let next = q
        .next
        .filter(|n| (one_page_path(n) || n.starts_with("/#/")) && !n.contains("//"));
    let (jar, state) = start(&st, jar, next);
    (jar, Redirect::to(&st.discord.authorize_url(&state)))
}

/// The cookies of a new trip to Discord, and its `state`. Without a page to go to, the page of an
/// earlier trip that never came back is dropped.
fn start(st: &AppState, jar: CookieJar, next: Option<String>) -> (CookieJar, String) {
    let state = token();
    let jar = jar.add(cookie("oauth_state", state.clone(), st.secure));
    let jar = match next {
        Some(n) => jar.add(cookie("login_next", n, st.secure)),
        None => jar.remove(cookie("login_next", String::new(), st.secure)),
    };
    (jar, state)
}

/// The front page's Invite bot button: the client id lives on the server, not in the web UI.
/// With `?guild_id=<digits>` the same invite has that server preselected; anything else is ignored.
/// It comes back to [`callback`], which opens the setup of the server Brim was added to.
pub async fn invite(
    State(st): State<AppState>,
    jar: CookieJar,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> impl IntoResponse {
    let (jar, state) = start(&st, jar, None);
    let url = match q.get("guild_id").filter(|g| guild_digits(g)) {
        Some(g) => st.discord.invite_url_for(g, &state),
        None => st.discord.invite_url(&state),
    };
    (jar, Redirect::to(&url))
}

/// Discord sends `error` and no `code` when the person cancels on its consent screen.
#[derive(Deserialize)]
pub struct Callback {
    code: Option<String>,
    #[serde(default)]
    state: String,
    /// The server of an invite. Only a hint: anyone can write it in the address.
    #[serde(default)]
    guild_id: String,
}

/// A server id from an address.
fn guild_digits(g: &str) -> bool {
    (1..=20).contains(&g.len()) && g.bytes().all(|b| b.is_ascii_digit())
}

/// A login that cannot finish gets a page that says why, not raw JSON (the person is not in the app
/// yet). "Log in again" goes on to the page the person was going to (`login` checks it again); after
/// an invite that is the setup of that server, where Brim may already be.
fn login_failed(
    st: &AppState,
    jar: &CookieJar,
    q: &Callback,
    status: StatusCode,
    why: &str,
) -> Response {
    let invited = guild_digits(&q.guild_id);
    let next = match invited {
        true => Some(format!("/#/{}/wizard", q.guild_id)),
        false => jar
            .get(name("login_next", st.secure))
            .map(|c| c.value().to_string()),
    };
    let to = next.map_or("/auth/login".into(), |n| {
        format!("/auth/login?next={}", crate::discord::urlencode(&n))
    });
    let added = match invited {
        true => "<p>Brim may already be added to your server. Log in again to set it up.</p>",
        false => "",
    };
    let page = format!("<!doctype html><html lang=\"en\"><meta charset=\"utf-8\"><title>Login failed</title><p>{why}</p>{added}<p><a href=\"{to}\">Log in again</a></p>");
    (status, Html(page)).into_response()
}

pub async fn callback(
    State(st): State<AppState>,
    jar: CookieJar,
    Query(q): Query<Callback>,
) -> Result<Response, ApiError> {
    let failed = |status, why| login_failed(&st, &jar, &q, status, why);
    let Some(code) = &q.code else {
        return Ok(failed(
            StatusCode::BAD_REQUEST,
            "You cancelled on Discord, so nothing was changed.",
        ));
    };
    if jar.get(name("oauth_state", st.secure)).map(|c| c.value()) != Some(&q.state) {
        tracing::warn!("dashboard login refused: oauth state mismatch");
        return Ok(failed(
            StatusCode::FORBIDDEN,
            "This login expired, or another login was started in a different tab.",
        ));
    }
    let (tok, added) = match st.discord.exchange(code).await {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!(?e, "dashboard login: the code exchange failed");
            return Ok(failed(
                StatusCode::BAD_REQUEST,
                "Discord did not accept this login: it was already used or has expired.",
            ));
        }
    };
    let me = match st.discord.me(&tok).await {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!(?e, "dashboard login: reading the Discord user failed");
            return Ok(failed(
                StatusCode::BAD_GATEWAY,
                "Discord did not answer. Try to log in again in a minute.",
            ));
        }
    };
    tracing::info!(user = %me.id, "dashboard login");
    // A new session id at each login; the browser's old session ends, so a planted id never gets a login.
    if let Some((old, _)) = sid_of(&jar, st.secure) {
        sqlx::query("delete from dash_session where id = $1")
            .bind(sid_hash(&old))
            .execute(&st.db)
            .await?;
    }
    let next = match added {
        // The page asks for this person's access itself, as for every server.
        Some(g) => format!("/#/{g}/wizard"),
        None => jar
            .get(name("login_next", st.secure))
            .map_or("/".into(), |c| c.value().to_string()),
    };
    // A login for web verification gets a short session for that page only: every member of a big
    // server verifies, and none of them needs a dashboard login (or their Discord token kept) for days.
    let verify_only = one_page_path(&next);
    let life = if verify_only {
        Duration::hours(1)
    } else {
        Duration::days(7)
    };
    let (sid, csrf) = (token(), token());
    sqlx::query("insert into dash_session (id, user_id, username, access_token, csrf, expires_at, verify_only) values ($1,$2,$3,$4,$5,$6,$7)")
        .bind(sid_hash(&sid)).bind(me.id.parse::<i64>().map_err(anyhow::Error::from)?).bind(me.username).bind(seal_token(&st, &sid, &tok)).bind(csrf)
        .bind(Utc::now() + life).bind(verify_only).execute(&st.db).await?;
    let jar = jar
        .remove(cookie("oauth_state", String::new(), st.secure))
        .remove(cookie("login_next", String::new(), st.secure));
    Ok((set_sid(jar, sid, st.secure), Redirect::to(&next)).into_response())
}

/// The session user's servers. When Discord refuses the session's token (the person removed the
/// app or the token expired), the session ends and the answer is 401, so the dashboard asks for a
/// new login instead of showing an internal error.
pub(crate) async fn user_guilds(
    st: &AppState,
    s: &Sess,
) -> Result<Vec<crate::discord::Guild>, ApiError> {
    if let Some(g) = st.discord.user_guilds(&s.access_token).await? {
        return Ok(g);
    }
    sqlx::query("delete from dash_session where id = $1")
        .bind(&s.id)
        .execute(&st.db)
        .await?;
    Err(ApiError::Unauthorized)
}

pub async fn logout(
    State(st): State<AppState>,
    s: Sess,
    jar: CookieJar,
) -> Result<impl IntoResponse, ApiError> {
    sqlx::query("delete from dash_session where id = $1")
        .bind(&s.id)
        .execute(&st.db)
        .await?;
    Ok((drop_sid(jar, st.secure), Json(json!({"ok": true}))))
}

/// "Log out everywhere": ends every dashboard login of the person, on every device, this one too.
/// For every user, so a stolen cookie can be ended without the bot owner's Secure my account.
pub async fn logout_all(
    State(st): State<AppState>,
    s: Sess,
    jar: CookieJar,
) -> Result<(CookieJar, Json<serde_json::Value>), ApiError> {
    let ended = sqlx::query("delete from dash_session where user_id = $1")
        .bind(s.user_id)
        .execute(&st.db)
        .await?
        .rows_affected();
    tracing::info!(user = s.user_id, ended, "dashboard: logged out everywhere");
    Ok((drop_sid(jar, st.secure), Json(json!({"ended": ended}))))
}

/// Deletes the logins that ended: expired, or unused for `IDLE_HOURS`. They still hold the
/// Discord access token. The dashboard owns the login tables, so it prunes them; the bot's role
/// may only read them.
pub(crate) async fn prune_sessions(db: &sqlx::PgPool) -> sqlx::Result<u64> {
    Ok(sqlx::query(
        "delete from dash_session where expires_at < now() or last_seen_at < now() - make_interval(hours => $1)",
    )
    .bind(IDLE_HOURS)
    .execute(db)
    .await?
    .rows_affected())
}

/// Hourly: [`prune_sessions`].
pub(crate) async fn prune_sessions_hourly(db: sqlx::PgPool) {
    let mut tick = tokio::time::interval(StdDuration::from_secs(3600));
    loop {
        tick.tick().await;
        if let Err(e) = prune_sessions(&db).await {
            tracing::warn!(?e, "pruning ended dashboard logins failed");
        }
    }
}

pub async fn me(State(st): State<AppState>, s: Sess) -> Result<Json<serde_json::Value>, ApiError> {
    let csrf = sqlx::query_scalar::<_, String>("select csrf from dash_session where id = $1")
        .bind(&s.id)
        .fetch_one(&st.db)
        .await?;
    let enrolled =
        sqlx::query_scalar::<_, bool>("select confirmed from dash_totp where user_id = $1")
            .bind(s.user_id)
            .fetch_optional(&st.db)
            .await?
            .unwrap_or(false);
    Ok(Json(
        json!({"user_id": s.user_id.to_string(), "username": s.username, "csrf": csrf, "totp_enrolled": enrolled, "stepped_up": s.stepped_up,
            "step_up_guild": s.step_up_guild.filter(|_| s.stepped_up).map(|g| g.to_string()),
            "bot_owner": crate::update::is_bot_owner(&st, &s).await,
            "support_url": brim_core::SUPPORT_INVITE, "support_name": brim_core::SUPPORT_NAME}),
    ))
}

/// Starts (or restarts, until confirmed) enrollment; returns the otpauth URI to render as a QR code.
pub async fn totp_enroll(
    State(st): State<AppState>,
    s: Sess,
) -> Result<Json<serde_json::Value>, ApiError> {
    if sqlx::query_scalar::<_, bool>("select confirmed from dash_totp where user_id = $1")
        .bind(s.user_id)
        .fetch_optional(&st.db)
        .await?
        .unwrap_or(false)
    {
        return Err(ApiError::Forbidden(ALREADY_SET_UP));
    }
    // Each setup sends a DM: a few per 10 minutes, so a session cannot make the bot send DMs in a loop.
    let mut tx = st.db.begin().await?;
    if tries(&mut tx, ("totp-dm", s.user_id), TOTP_WINDOW_MINUTES, false).await? >= SETUP_DMS {
        return Err(ApiError::TooMany(format!(
            "You started the authenticator setup {SETUP_DMS} times in a short time. Use the code Brim already sent you in Discord DMs, or try again in {TOTP_WINDOW_MINUTES} minutes."
        )));
    }
    tries(&mut tx, ("totp-dm", s.user_id), TOTP_WINDOW_MINUTES, true).await?;
    tx.commit().await?;
    let secret = crate::otp::new_secret();
    let dm_code = format!("{:06}", rand::random_range(0..1_000_000));
    // The code goes to the logged-in Discord account, which a stolen session cookie can't read.
    st.discord
        .dm(
            &st.db,
            None,
            s.user_id,
            "dm.dashboard_2fa",
            &[("code", &dm_code)],
        )
        .await
        .map_err(|e| {
            // Discord answers 403 (50007) only when it cannot open the DM: closed DMs or no shared server.
            let closed = e
                .downcast_ref::<reqwest::Error>()
                .and_then(reqwest::Error::status)
                == Some(StatusCode::FORBIDDEN);
            ApiError::or_wait(
                &e,
                ApiError::BadRequest(if closed {
                    "couldn't DM you; allow DMs from server members and try again".into()
                } else {
                    "Discord did not accept the DM right now; try again in a minute".into()
                }),
            )
        })?;
    // The check above ran before the slow DM: a confirm in between must not get its secret replaced.
    let wrote = sqlx::query("insert into dash_totp (user_id, secret, dm_code) values ($1,$2,$3) on conflict (user_id) do update set secret = $2, dm_code = $3 where not dash_totp.confirmed")
        .bind(s.user_id).bind(seal(&st, &totp_purpose(s.user_id), &secret)).bind(dm_hash(&st, s.user_id, &dm_code)).execute(&st.db).await?.rows_affected();
    if wrote == 0 {
        return Err(ApiError::Forbidden(ALREADY_SET_UP));
    }
    Ok(Json(
        json!({"secret": secret, "uri": crate::otp::uri(&secret, "Brim", &s.username)?}),
    ))
}

#[derive(Deserialize)]
pub struct Code {
    code: String,
    /// The code from the bot's DM; only needed to confirm a new enrollment.
    #[serde(default)]
    dm_code: String,
    /// The server page the prompt was opened on; the step-up counts there only. None: an account
    /// page, where no server action accepts it.
    #[serde(default)]
    guild: Option<String>,
}

/// The 2FA refusals the person reads: each says what to do, not an internal state (PITFALLS "A 2FA refusal showed a server state").
pub const WRONG_CODE: &str = "Wrong code. Enter the newest 6-digit code from the Brim entry in your authenticator app; when you are setting it up, also check the code Brim sent you in Discord DMs.";
const NOT_SET_UP: &str = "You have not set up an authenticator yet. Press Set up authenticator, scan the QR code, then enter a code.";
const ALREADY_SET_UP: &str = "Your authenticator is already set up. Enter a code from the Brim entry in your authenticator app.";
const NOT_SET_UP_MCP: &str = "You have not set up an authenticator yet. Set it up in the dashboard (Confirm 2FA in the account menu) first.";
const SEAL_LOST: &str = "Brim cannot read your authenticator setup any more, because the bot's Discord client secret changed. The bot owner must remove it on the server (DEPLOY.md section 9, step 4). Then set it up again.";
/// Authenticator setups (each sends a DM) per user in `TOTP_WINDOW_MINUTES`.
const SETUP_DMS: i64 = 3;

/// Confirms enrollment on first use, and grants step-up for STEP_UP_MINUTES.
pub async fn totp_verify(
    State(st): State<AppState>,
    s: Sess,
    jar: CookieJar,
    Json(c): Json<Code>,
) -> Result<(CookieJar, Json<serde_json::Value>), ApiError> {
    let (stored, confirmed, dm_code) = sqlx::query_as::<_, (String, bool, Option<String>)>(
        "select secret, confirmed, dm_code from dash_totp where user_id = $1",
    )
    .bind(s.user_id)
    .fetch_optional(&st.db)
    .await?
    .ok_or(ApiError::Forbidden(NOT_SET_UP))?;
    let secret =
        open(&st, &totp_purpose(s.user_id), &stored).ok_or(ApiError::Forbidden(SEAL_LOST))?;
    let guild = c
        .guild
        .as_deref()
        .map(|g| g.parse::<i64>())
        .transpose()
        .map_err(|_| {
            ApiError::BadRequest("the server id of this 2FA step is not a number".into())
        })?;
    let step = crate::otp::step(&secret, &c.code)?;
    // A wrong DM code counts as a miss, so it shares the TOTP lockout.
    let step = step
        .filter(|_| confirmed || dm_code_matches(&st, s.user_id, dm_code.as_deref(), &c.dm_code));
    attempt(&st, s.user_id, step, false).await?;
    // Only the secret just checked: a new enrollment that landed meanwhile must not be confirmed by this code.
    // A secret stored before sealing is sealed here.
    let kept = sqlx::query(
        "update dash_totp set confirmed = true, dm_code = null, secret = $3 where user_id = $1 and secret = $2",
    )
    .bind(s.user_id)
    .bind(&stored)
    .bind(resealed(&st, &totp_purpose(s.user_id), &stored, &secret))
    .execute(&st.db)
    .await?
    .rows_affected();
    if kept == 0 {
        return Err(ApiError::Busy(
            "your authenticator setup was restarted meanwhile; scan the new code and try again",
        ));
    }
    // The step-up goes to a new session id: a copy of the old cookie taken before never gets it.
    // The old id lives 30 s more without the step-up, for the page's requests already on the way.
    let new = token();
    let mut tx = st.db.begin().await?;
    sqlx::query(
        "insert into dash_session (id, user_id, username, access_token, csrf, expires_at, step_up_until, step_up_guild, verify_only)
         select $2, user_id, username, $3, csrf, expires_at, $4, $5, verify_only from dash_session where id = $1",
    )
    .bind(&s.id)
    .bind(sid_hash(&new))
    .bind(seal_token(&st, &new, &s.access_token))
    .bind(Utc::now() + Duration::minutes(STEP_UP_MINUTES))
    .bind(guild)
    .execute(&mut *tx)
    .await?;
    sqlx::query("update dash_session set step_up_until = null, expires_at = least(expires_at, now() + interval '30 seconds') where id = $1")
        .bind(&s.id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok((
        set_sid(jar, new, st.secure),
        Json(json!({"stepped_up": true})),
    ))
}

/// The Discord OAuth token as stored: XOR a key stream from the app's client secret and the session
/// id, so a copy of the session table alone does not give the token (security review t-ds-session-scope).
/// The session id is random and new per row, so no stream is used twice.
pub(crate) fn seal_token(st: &AppState, sid: &str, tok: &str) -> String {
    let b: String = xor_stream(st, sid, tok.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    format!("v1:{b}")
}

/// The token from [`seal_token`]. A row from before sealing holds the token as it is.
fn open_token(st: &AppState, sid: &str, stored: &str) -> String {
    let Some(hex) = stored.strip_prefix("v1:") else {
        return stored.to_string();
    };
    let bytes: Vec<u8> = (0..hex.len() / 2)
        .filter_map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok())
        .collect();
    // A wrong secret gives a token Discord refuses, which ends the session (`user_guilds`).
    String::from_utf8_lossy(&xor_stream(st, sid, &bytes)).into_owned()
}

fn xor_stream(st: &AppState, sid: &str, data: &[u8]) -> Vec<u8> {
    key_stream(st, &format!("dash-session-token:{sid}"), data)
}

/// `data` XOR a key stream from the app's client secret and `context`, which must never repeat.
fn key_stream(st: &AppState, context: &str, data: &[u8]) -> Vec<u8> {
    brim_core::seal::key_stream(st.discord.client_secret.as_bytes(), context, data)
}

/// The row id of a session: a hash of the cookie, so a copy of the session table logs nobody in.
pub(crate) fn sid_hash(sid: &str) -> String {
    use sha2::Digest;
    Sha256::digest(sid.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The 2FA setup code as stored: a keyed hash, so a copy of the database alone does not give it.
fn dm_hash(st: &AppState, user: i64, code: &str) -> String {
    brim_core::seal::keyed_hash(
        st.discord.client_secret.as_bytes(),
        &format!("totp-dm:{user}"),
        code,
    )
}

/// The code typed matches the stored one. A row from before hashing holds the 6 digits as they are.
fn dm_code_matches(st: &AppState, user: i64, stored: Option<&str>, typed: &str) -> bool {
    match stored {
        Some(s) if s.len() == 6 => s == typed,
        Some(s) => s == dm_hash(st, user, typed),
        None => false,
    }
}

/// What a dashboard 2FA secret is sealed for: one user's row.
pub(crate) fn totp_purpose(user: i64) -> String {
    format!("totp:{user}")
}

/// A dashboard 2FA secret as stored: XOR a key stream from the app's
/// client secret, a random nonce and `purpose` (what the row is), with a tag, so a copy of the
/// database alone does not give the secret. `s1:<nonce>:<data>:<tag>`, in hex.
pub(crate) fn seal(st: &AppState, purpose: &str, plain: &str) -> String {
    let mut nonce = [0u8; 16];
    rand::fill(&mut nonce);
    brim_core::seal::seal(st.discord.client_secret.as_bytes(), purpose, nonce, plain)
}

/// The secret from [`seal`]; a value stored before sealing as it is. None when the tag does not
/// match: the client secret changed (or the row was copied from another user).
pub(crate) fn open(st: &AppState, purpose: &str, stored: &str) -> Option<String> {
    brim_core::seal::open(st.discord.client_secret.as_bytes(), purpose, stored)
}

/// `stored` sealed, when it was still plain; else `stored` as it is.
fn resealed(st: &AppState, purpose: &str, stored: &str, plain: &str) -> String {
    if stored.starts_with("s1:") {
        stored.to_string()
    } else {
        seal(st, purpose, plain)
    }
}

/// Counts a try of `kind` by `user` in the database, so a dashboard restart keeps it, and says how
/// many such tries came in the last `minutes`, this one included. `add` false only counts.
/// The advisory lock makes parallel tries of one counter wait, so none passes the limit unseen.
pub(crate) async fn tries(
    tx: &mut sqlx::PgConnection,
    (kind, user): (&str, i64),
    minutes: i32,
    add: bool,
) -> Result<i64, ApiError> {
    sqlx::query("select pg_advisory_xact_lock(hashtextextended($1 || ':' || $2, 0))")
        .bind(kind)
        .bind(user)
        .execute(&mut *tx)
        .await?;
    if add {
        sqlx::query("insert into dash_fails (kind, user_id) values ($1, $2)")
            .bind(kind)
            .bind(user)
            .execute(&mut *tx)
            .await?;
    }
    Ok(sqlx::query_scalar(
        "select count(*) from dash_fails where kind = $1 and user_id = $2 and at > now() - make_interval(mins => $3)",
    )
    .bind(kind)
    .bind(user)
    .bind(minutes)
    .fetch_one(&mut *tx)
    .await?)
}

/// Deletes tries older than any window, outside the counters' locks (no lock waits between users).
pub(crate) async fn prune_tries(db: &sqlx::PgPool) {
    if let Err(e) = sqlx::query("delete from dash_fails where at < now() - interval '1 hour'")
        .execute(db)
        .await
    {
        tracing::warn!(?e, "old dashboard tries not deleted");
    }
}

/// Counts a TOTP attempt: refuses while locked out, and refuses a miss or a replayed step. Misses
/// sent through MCP have their own lockout, so an MCP client cannot lock the owner out of the
/// dashboard. The replay guard (`dash_totp.last_step`) is shared: a code used on one path is spent on both.
async fn attempt(st: &AppState, user: i64, step: Option<u64>, mcp: bool) -> Result<(), ApiError> {
    let key = (if mcp { "totp-mcp" } else { "totp" }, user);
    let mut tx = st.db.begin().await?;
    if tries(&mut tx, key, TOTP_WINDOW_MINUTES, false).await? >= TOTP_FAILS {
        tracing::warn!(user, mcp, "dashboard 2FA locked after too many wrong codes");
        let mins = TOTP_WINDOW_MINUTES;
        return Err(ApiError::TooMany(if mcp {
            format!("Too many wrong authenticator codes through MCP. MCP changes that need one are locked for up to {mins} minutes; the dashboard is not locked.")
        } else {
            format!("Too many wrong codes. You are locked out for up to {mins} minutes.")
        }));
    }
    let fresh = match step {
        Some(n) => {
            sqlx::query("update dash_totp set last_step = $2 where user_id = $1 and (last_step is null or last_step < $2)")
                .bind(user)
                .bind(n as i64)
                .execute(&mut *tx)
                .await?
                .rows_affected()
                > 0
        }
        None => false,
    };
    if !fresh {
        tries(&mut tx, key, TOTP_WINDOW_MINUTES, true).await?;
    }
    tx.commit().await?;
    if !fresh {
        prune_tries(&st.db).await;
        tracing::warn!(user, mcp, "dashboard 2FA code rejected");
        return Err(ApiError::Forbidden(WRONG_CODE));
    }
    Ok(())
}

/// A code sent through MCP, from a confirmed enrollment: the replay guard of `totp_verify`, but its own
/// lockout (see [`attempt`]).
pub async fn check_totp(st: &AppState, user: i64, code: &str) -> Result<(), ApiError> {
    let stored = sqlx::query_scalar::<_, String>(
        "select secret from dash_totp where user_id = $1 and confirmed",
    )
    .bind(user)
    .fetch_optional(&st.db)
    .await?
    .ok_or(ApiError::Forbidden(NOT_SET_UP_MCP))?;
    let secret = open(st, &totp_purpose(user), &stored).ok_or(ApiError::Forbidden(SEAL_LOST))?;
    attempt(st, user, crate::otp::step(&secret, code)?, true).await?;
    // A secret stored before sealing is sealed at its first use.
    let sealed = resealed(st, &totp_purpose(user), &stored, &secret);
    if sealed != stored {
        sqlx::query("update dash_totp set secret = $3 where user_id = $1 and secret = $2")
            .bind(user)
            .bind(&stored)
            .bind(sealed)
            .execute(&st.db)
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs only on a scratch Postgres. A login whose `state` is not the cookie's is refused before
    /// Discord is asked; an expired session or step-up no longer counts; logout ends the session.
    #[tokio::test]
    async fn login_state_session_expiry_step_up_and_logout() {
        let Some((st, _, _)) = crate::api::g3_handler_tests::setup(9_330_000_000).await else {
            return;
        };
        let q = |state: &str| {
            Query(Callback {
                code: Some("c".into()),
                state: state.into(),
                guild_id: String::new(),
            })
        };
        let jar = CookieJar::new().add(Cookie::new("oauth_state", "right"));
        let r = callback(State(st.clone()), jar.clone(), q("wrong")).await;
        assert_eq!(r.unwrap().status(), StatusCode::FORBIDDEN);
        let r = callback(State(st.clone()), CookieJar::new(), q("right")).await;
        assert_eq!(r.unwrap().status(), StatusCode::FORBIDDEN, "no cookie");

        let user = 9_340_000_000 + std::process::id() as i64;
        let add = |sid: String, expires: &'static str, step: &'static str| {
            let db = st.db.clone();
            async move {
                let sql = format!("insert into dash_session (id, user_id, username, access_token, csrf, expires_at, step_up_until) values ($1, $2, 't', 'tok', 'c', now() + interval '{expires}', now() + interval '{step}')");
                sqlx::query(sqlx::AssertSqlSafe(sql))
                    .bind(sid_hash(&sid))
                    .bind(user)
                    .execute(&db)
                    .await
                    .unwrap();
            }
        };
        let sess = |sid: &str| {
            let (mut parts, _) = axum::http::Request::builder()
                .header("cookie", format!("sid={sid}"))
                .body(())
                .unwrap()
                .into_parts();
            let st = st.clone();
            async move { Sess::from_request_parts(&mut parts, &st).await }
        };
        let (live, old) = (format!("live-{user}"), format!("old-{user}"));
        add(live.clone(), "1 day", "-1 minute").await;
        add(old.clone(), "-1 minute", "1 hour").await;
        let s = sess(&live).await.unwrap();
        assert!(!s.stepped_up, "an expired step-up asks for 2FA again");
        // security review: a step-up counts for the server it was done for, and only there.
        let fresh = format!("fresh-{user}");
        add(fresh.clone(), "1 day", "5 minutes").await;
        sqlx::query("update dash_session set step_up_guild = 5 where id = $1")
            .bind(sid_hash(&fresh))
            .execute(&st.db)
            .await
            .unwrap();
        let f = sess(&fresh).await.unwrap();
        assert!(f.stepped_up_for(5) && !f.stepped_up_for(6));
        assert!(matches!(sess(&old).await, Err(ApiError::Unauthorized)));
        // The table holds the hash of the cookie: a copied row id logs nobody in.
        assert!(matches!(
            sess(&sid_hash(&live)).await,
            Err(ApiError::Unauthorized)
        ));
        // A login made for web verification opens the verification page only.
        let verify = format!("verify-{user}");
        add(verify.clone(), "1 day", "-1 minute").await;
        sqlx::query("update dash_session set verify_only = true where id = $1")
            .bind(sid_hash(&verify))
            .execute(&st.db)
            .await
            .unwrap();
        let at = |path: &str| {
            let (mut parts, _) = axum::http::Request::builder()
                .uri(path)
                .header("cookie", format!("sid={verify}"))
                .body(())
                .unwrap()
                .into_parts();
            let st = st.clone();
            async move { Sess::from_request_parts(&mut parts, &st).await }
        };
        assert!(at("/verify/5").await.is_ok());
        assert!(at("/my-data").await.is_ok());
        assert!(at("/my-data/file").await.is_ok());
        for path in ["/api/me", "/api/guilds/5/config", "/", "/my-data/x"] {
            assert!(
                matches!(at(path).await, Err(ApiError::Unauthorized)),
                "{path}"
            );
        }
        logout(State(st.clone()), s, CookieJar::new())
            .await
            .unwrap();
        assert!(matches!(sess(&live).await, Err(ApiError::Unauthorized)));
        sqlx::query("delete from dash_session where user_id = $1")
            .bind(user)
            .execute(&st.db)
            .await
            .unwrap();
    }

    /// Runs only on a scratch Postgres. An invite is a login that ends on the setup of the server
    /// Discord says Brim was added to: never on a server named in the address, and never with a
    /// `state` that is not the browser's own. The page of an older login does not stay.
    #[tokio::test]
    async fn an_invite_comes_back_to_the_setup_of_the_added_server() {
        use axum::{routing::get, routing::post, Router};
        let Some((mut st, _, _)) = crate::api::g3_handler_tests::setup(9_350_000_000).await else {
            return;
        };
        let user = 9_360_000_000 + std::process::id() as i64;
        let mock =
            Router::new()
                .route(
                    "/oauth2/token",
                    post(|body: String| async move {
                        axum::Json(match body.contains("code=added") {
                            true => {
                                json!({"access_token": "t", "guild": {"id": "123456789012345678"}})
                            }
                            false => json!({"access_token": "t"}),
                        })
                    }),
                )
                .route(
                    "/users/@me",
                    get(move || async move {
                        axum::Json(json!({"id": user.to_string(), "username": "u"}))
                    }),
                );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        st.discord.redirect_uri = "https://d.example/auth/callback".into();
        tokio::spawn(async move { axum::serve(l, mock).await });
        let location = |r: &Response| {
            r.headers()[axum::http::header::LOCATION]
                .to_str()
                .unwrap()
                .to_string()
        };

        let old = jar_of("login_next=/verify/5");
        let none = Query(std::collections::HashMap::new());
        let r = invite(State(st.clone()), old, none).await.into_response();
        let to = location(&r);
        let set: Vec<String> = r
            .headers()
            .get_all(axum::http::header::SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap().into())
            .collect();
        let state = to
            .split("state=")
            .nth(1)
            .unwrap()
            .split('&')
            .next()
            .unwrap();
        assert!(
            set.iter()
                .any(|c| c.starts_with(&format!("oauth_state={state};"))),
            "{set:?}"
        );
        assert!(
            set.iter()
                .any(|c| c.starts_with("login_next=;") && c.contains("Max-Age=0")),
            "{set:?}"
        );
        assert!(
            to.contains("response_type=code")
                && to.contains("scope=identify+guilds+bot+applications.commands")
                && to.contains("redirect_uri=https%3A%2F%2Fd.example%2Fauth%2Fcallback"),
            "{to}"
        );

        let back = |query: &str, cookies: &str| {
            let uri: axum::http::Uri = format!("/auth/callback?{query}").parse().unwrap();
            let q = Query::<Callback>::try_from_uri(&uri).unwrap();
            let (st, jar) = (st.clone(), jar_of(cookies));
            async move { callback(State(st), jar, q).await.unwrap() }
        };
        let r = back("code=added&state=s&guild_id=999", "oauth_state=s").await;
        assert_eq!(location(&r), "/#/123456789012345678/wizard");
        let r = back("code=login&state=s&guild_id=999", "oauth_state=s").await;
        assert_eq!(location(&r), "/", "the address names no server");
        let r = back("code=added&state=s", "oauth_state=other").await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN);
        let r = back("error=access_denied&state=s", "oauth_state=s").await;
        assert_eq!(r.status(), StatusCode::BAD_REQUEST);
        // The page of a refused login leads on: to the page asked for, or to the setup of the server
        // Brim was added to.
        let page = |query: &'static str, cookies: &'static str| {
            let r = back(query, cookies);
            async move {
                let r = r.await;
                assert_eq!(r.status(), StatusCode::FORBIDDEN);
                let b = axum::body::to_bytes(r.into_body(), 10_000).await.unwrap();
                String::from_utf8(b.to_vec()).unwrap()
            }
        };
        let t = page("code=a&state=s", "login_next=/verify/5").await;
        assert!(
            t.contains("href=\"/auth/login?next=%2Fverify%2F5\"") && !t.contains("already"),
            "{t}"
        );
        let t = page("code=a&state=s&guild_id=999", "login_next=/verify/5").await;
        assert!(
            t.contains("href=\"/auth/login?next=%2F%23%2F999%2Fwizard\"")
                && t.contains("may already be added"),
            "{t}"
        );
        let t = page("code=a&state=s&guild_id=9%22x", "a=b").await;
        assert!(
            t.contains("href=\"/auth/login\"") && !t.contains("9\"x"),
            "{t}"
        );
        let t = page("code=a&state=s", "login_next=\"><b>").await;
        assert!(!t.contains("<b>"), "{t}");
        sqlx::query("delete from dash_session where user_id = $1")
            .bind(user)
            .execute(&st.db)
            .await
            .unwrap();
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres. Discord refuses the session's token:
    /// the answer is 401 (not 500) and the session is deleted, so the dashboard asks for a new login.
    #[tokio::test]
    async fn a_refused_discord_token_ends_the_session() {
        use axum::{http::StatusCode, routing::get, Router};
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let user = 9_481_000_000 + std::process::id() as i64;
        let sid = format!("refused-{user}");
        sqlx::query("insert into dash_session (id, user_id, username, access_token, csrf, expires_at) values ($1, $2, 't', 'old', 'c', now() + interval '1 day')")
            .bind(&sid)
            .bind(user)
            .execute(&db)
            .await
            .unwrap();
        let mock = Router::new().route(
            "/users/@me/guilds",
            get(|| async { (StatusCode::UNAUTHORIZED, axum::Json(json!({"code": 0}))) }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, mock).await });
        let st = AppState {
            db: db.clone(),
            discord: crate::discord::Discord {
                http: reqwest::Client::builder().no_proxy().build().unwrap(),
                client_id: String::new(),
                client_secret: String::new(),
                bot_token: String::new(),
                redirect_uri: String::new(),
                api,
                memo: Default::default(),
                limits: Default::default(),
            },
            secure: false,
            rate: Default::default(),
            ips: Default::default(),
            vpn_logged: Default::default(),
        };
        let s = Sess {
            id: sid.clone(),
            user_id: user,
            username: "t".into(),
            access_token: "old".into(),
            stepped_up: false,
            step_up_guild: None,
            csrf: String::new(),
        };
        assert!(matches!(
            user_guilds(&st, &s).await,
            Err(ApiError::Unauthorized)
        ));
        let left: i64 = sqlx::query_scalar("select count(*) from dash_session where id = $1")
            .bind(&sid)
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(left, 0);
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres. The user confirms their own setup while
    /// the bot is still sending another enroll request's DM: that request must not replace the secret.
    #[tokio::test]
    async fn enroll_racing_a_confirm_keeps_the_confirmed_secret() {
        use axum::{routing::post, Router};
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let user = 9_480_000_000 + std::process::id() as i64;
        sqlx::query(
            "insert into dash_totp (user_id, secret, dm_code) values ($1, 'MINE', '111111')",
        )
        .bind(user)
        .execute(&db)
        .await
        .unwrap();
        let during_dm = db.clone();
        let mock = Router::new()
            .route(
                "/users/@me/channels",
                post(|| async { axum::Json(json!({"id": "500"})) }),
            )
            .route(
                "/channels/500/messages",
                post(move || async move {
                    sqlx::query("update dash_totp set confirmed = true where user_id = $1")
                        .bind(user)
                        .execute(&during_dm)
                        .await
                        .unwrap();
                    axum::Json(json!({"id": "1"}))
                }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, mock).await });
        let st = AppState {
            db: db.clone(),
            discord: crate::discord::Discord {
                http: reqwest::Client::builder().no_proxy().build().unwrap(),
                client_id: String::new(),
                client_secret: String::new(),
                bot_token: String::new(),
                redirect_uri: String::new(),
                api,
                memo: Default::default(),
                limits: Default::default(),
            },
            secure: false,
            rate: Default::default(),
            ips: Default::default(),
            vpn_logged: Default::default(),
        };
        let s = Sess {
            id: String::new(),
            user_id: user,
            username: "t".into(),
            access_token: String::new(),
            stepped_up: false,
            step_up_guild: None,
            csrf: String::new(),
        };
        assert!(totp_enroll(State(st), s).await.is_err());
        let (secret, confirmed): (String, bool) =
            sqlx::query_as("select secret, confirmed from dash_totp where user_id = $1")
                .bind(user)
                .fetch_one(&db)
                .await
                .unwrap();
        assert_eq!((secret.as_str(), confirmed), ("MINE", true));
        sqlx::query("delete from dash_totp where user_id = $1")
            .bind(user)
            .execute(&db)
            .await
            .unwrap();
    }

    /// Each authenticator setup sends a DM: after `SETUP_DMS` in the window the next is refused before Discord.
    #[tokio::test]
    async fn authenticator_setup_dms_are_capped() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let user = 9_482_000_000 + std::process::id() as i64;
        for _ in 0..SETUP_DMS {
            sqlx::query("insert into dash_fails (kind, user_id) values ('totp-dm', $1)")
                .bind(user)
                .execute(&db)
                .await
                .unwrap();
        }
        let st = AppState {
            db: db.clone(),
            discord: crate::discord::Discord {
                http: reqwest::Client::builder().no_proxy().build().unwrap(),
                client_id: String::new(),
                client_secret: String::new(),
                bot_token: String::new(),
                redirect_uri: String::new(),
                // Nothing answers here: the refusal must come before any DM.
                api: "http://127.0.0.1:1".into(),
                memo: Default::default(),
                limits: Default::default(),
            },
            secure: false,
            rate: Default::default(),
            ips: Default::default(),
            vpn_logged: Default::default(),
        };
        let s = Sess {
            id: String::new(),
            user_id: user,
            username: "t".into(),
            access_token: String::new(),
            stepped_up: false,
            step_up_guild: None,
            csrf: String::new(),
        };
        assert!(matches!(
            totp_enroll(State(st), s).await,
            Err(ApiError::TooMany(_))
        ));
        let dm: Option<String> =
            sqlx::query_scalar("select dm_code from dash_totp where user_id = $1")
                .bind(user)
                .fetch_optional(&db)
                .await
                .unwrap()
                .flatten();
        assert_eq!(dm, None, "no setup was started");
        sqlx::query("delete from dash_fails where user_id = $1")
            .bind(user)
            .execute(&db)
            .await
            .unwrap();
    }

    /// The hourly prune deletes expired and idle logins and keeps a live one.
    #[tokio::test]
    async fn ended_logins_are_pruned() {
        let Some((st, _, _)) = crate::api::g3_handler_tests::setup(9_497_100_000).await else {
            return;
        };
        let user = 9_498_000_000 + std::process::id() as i64;
        for (sid, ends, seen) in [
            ("expired", "-1 minute", "0 minutes"),
            ("idle", "1 day", "25 hours"),
            ("live", "1 day", "10 minutes"),
        ] {
            sqlx::query(sqlx::AssertSqlSafe(format!("insert into dash_session (id, user_id, username, access_token, csrf, expires_at, last_seen_at) values ($1 || $2::text, $2, 't', 'x', 'c', now() + interval '{ends}', now() - interval '{seen}')")))
                .bind(sid).bind(user).execute(&st.db).await.unwrap();
        }
        prune_sessions(&st.db).await.unwrap();
        let left: Vec<String> =
            sqlx::query_scalar("select id from dash_session where user_id = $1")
                .bind(user)
                .fetch_all(&st.db)
                .await
                .unwrap();
        assert_eq!(left, [format!("live{user}")]);
        sqlx::query("delete from dash_session where user_id = $1")
            .bind(user)
            .execute(&st.db)
            .await
            .unwrap();
    }

    /// security review: a session ends after 24 hours without use; a step-up moves the session to a
    /// new id, and the old id keeps 30 s without the step-up; the OAuth token is stored sealed.
    #[tokio::test]
    async fn idle_sessions_end_and_a_step_up_gets_a_new_session_id() {
        let Some((st, _, g)) = crate::api::g3_handler_tests::setup(9_495_000_000).await else {
            return;
        };
        let user = 9_496_000_000 + std::process::id() as i64;
        let sess = |sid: String| {
            let (mut parts, _) = axum::http::Request::builder()
                .header("cookie", format!("sid={sid}"))
                .body(())
                .unwrap()
                .into_parts();
            let st = st.clone();
            async move { Sess::from_request_parts(&mut parts, &st).await }
        };
        let (idle, live) = (format!("idle-{user}"), format!("live-{user}"));
        for (sid, seen) in [(&idle, "25 hours"), (&live, "10 minutes")] {
            sqlx::query(sqlx::AssertSqlSafe(format!("insert into dash_session (id, user_id, username, access_token, csrf, expires_at, last_seen_at) values ($1, $2, 't', $3, 'c', now() + interval '1 day', now() - interval '{seen}')")))
                .bind(sid_hash(sid)).bind(user).bind(seal_token(&st, sid, "discord-tok")).execute(&st.db).await.unwrap();
        }
        assert!(matches!(
            sess(idle.clone()).await,
            Err(ApiError::Unauthorized)
        ));
        let s = sess(live.clone()).await.unwrap();
        assert_eq!(s.access_token, "discord-tok");
        let stored: String =
            sqlx::query_scalar("select access_token from dash_session where id = $1")
                .bind(sid_hash(&live))
                .fetch_one(&st.db)
                .await
                .unwrap();
        assert!(!stored.contains("discord-tok"));
        let fresh: bool = sqlx::query_scalar(
            "select last_seen_at > now() - interval '1 minute' from dash_session where id = $1",
        )
        .bind(sid_hash(&live))
        .fetch_one(&st.db)
        .await
        .unwrap();
        assert!(fresh, "use moves last_seen_at");
        assert_eq!(
            open_token(&st, "x", "plain-old"),
            "plain-old",
            "rows from before sealing"
        );

        let secret = crate::otp::new_secret();
        sqlx::query("insert into dash_totp (user_id, secret, confirmed) values ($1, $2, true)")
            .bind(user)
            .bind(&secret)
            .execute(&st.db)
            .await
            .unwrap();
        let code = Code {
            code: crate::otp::current(&secret),
            dm_code: String::new(),
            guild: Some(g.to_string()),
        };
        let (jar, _) = totp_verify(State(st.clone()), s, CookieJar::new(), Json(code))
            .await
            .unwrap();
        let new = jar.get("sid").unwrap().value().to_string();
        assert_ne!(new, live);
        let n = sess(new).await.unwrap();
        assert!(n.stepped_up_for(g) && n.access_token == "discord-tok");
        let old = sess(live.clone()).await.unwrap();
        assert!(!old.stepped_up, "a copy of the old cookie gets no step-up");
        let short: bool = sqlx::query_scalar(
            "select expires_at < now() + interval '31 seconds' from dash_session where id = $1",
        )
        .bind(sid_hash(&live))
        .fetch_one(&st.db)
        .await
        .unwrap();
        assert!(short);
        // The 2FA secret stored plain before sealing is sealed at this use, and still works.
        let stored: String = sqlx::query_scalar("select secret from dash_totp where user_id = $1")
            .bind(user)
            .fetch_one(&st.db)
            .await
            .unwrap();
        assert!(stored.starts_with("s1:") && !stored.contains(&secret));
        assert_eq!(
            open(&st, &totp_purpose(user), &stored),
            Some(secret.clone())
        );
        for t in ["dash_session", "dash_totp"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "delete from {t} where user_id = $1"
            )))
            .bind(user)
            .execute(&st.db)
            .await
            .unwrap();
        }
    }

    /// `CF-Connecting-IP` from a sender that is not the tunnel container is dropped.
    #[tokio::test]
    async fn the_edge_header_is_dropped_from_other_senders() {
        use axum::{routing::get, Router};
        let app = Router::new()
            .route(
                "/",
                get(|h: axum::http::HeaderMap| async move {
                    h.get("cf-connecting-ip").is_some().to_string()
                }),
            )
            .layer(axum::middleware::from_fn(edge_only));
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            axum::serve(l, app.into_make_service_with_connect_info::<SocketAddr>()).await
        });
        let body = reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .get(&base)
            .header("cf-connecting-ip", "1.2.3.4")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap();
        assert_eq!(body, "false");
    }

    #[test]
    fn csrf_token_required_on_writes() {
        for m in [Method::POST, Method::PUT, Method::DELETE, Method::PATCH] {
            assert!(!csrf_ok(&m, None, "t"));
            assert!(!csrf_ok(&m, Some("x"), "t"));
            assert!(csrf_ok(&m, Some("t"), "t"));
        }
        assert!(csrf_ok(&Method::GET, None, "t"));
    }

    /// Runs only on a scratch Postgres. The lockout and the replay guard live in the database, so a
    /// dashboard restart keeps them (security review 2026-11-22).
    #[tokio::test]
    async fn totp_locks_after_five_misses_and_refuses_replay() {
        let Some((st, _, _)) = crate::api::g3_handler_tests::setup(9_497_200_000).await else {
            return;
        };
        let u = 9_498_000_000 + std::process::id() as i64;
        sqlx::query("delete from dash_fails where user_id = $1")
            .bind(u)
            .execute(&st.db)
            .await
            .unwrap();
        sqlx::query("insert into dash_totp (user_id, secret, confirmed) values ($1, 'x', true) on conflict (user_id) do update set last_step = null")
            .bind(u)
            .execute(&st.db)
            .await
            .unwrap();
        let wrong =
            |r: Result<(), ApiError>| matches!(r, Err(ApiError::Forbidden(m)) if m == WRONG_CODE);
        let locked = |r: Result<(), ApiError>| matches!(r, Err(ApiError::TooMany(_)));
        assert!(attempt(&st, u, Some(100), false).await.is_ok());
        assert!(
            wrong(attempt(&st, u, Some(100), false).await),
            "same step twice"
        );
        assert!(wrong(attempt(&st, u, Some(99), false).await), "older step");
        assert!(attempt(&st, u, Some(101), false).await.is_ok());
        for _ in 0..3 {
            assert!(wrong(attempt(&st, u, None, false).await));
        }
        assert!(locked(attempt(&st, u, Some(102), false).await));
        sqlx::query("update dash_fails set at = now() - interval '11 minutes' where kind = 'totp' and user_id = $1")
            .bind(u)
            .execute(&st.db)
            .await
            .unwrap();
        assert!(
            attempt(&st, u, Some(102), false).await.is_ok(),
            "misses expire"
        );
        // A step used on the dashboard is spent for MCP too; MCP misses lock MCP only.
        assert!(attempt(&st, u, Some(103), false).await.is_ok());
        assert!(
            wrong(attempt(&st, u, Some(103), true).await),
            "replay across paths"
        );
        for _ in 1..TOTP_FAILS {
            assert!(wrong(attempt(&st, u, None, true).await));
        }
        assert!(locked(attempt(&st, u, Some(104), true).await));
        assert!(attempt(&st, u, Some(104), false).await.is_ok());
        sqlx::query("delete from dash_fails where user_id = $1")
            .bind(u)
            .execute(&st.db)
            .await
            .unwrap();
        sqlx::query("delete from dash_totp where user_id = $1")
            .bind(u)
            .execute(&st.db)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn sealed_secrets_open_only_with_the_same_key_and_purpose() {
        let st = |secret: &str| AppState {
            db: sqlx::postgres::PgPoolOptions::new()
                .connect_lazy("postgres://x@127.0.0.1:1/x")
                .unwrap(),
            discord: crate::discord::Discord {
                http: reqwest::Client::new(),
                client_id: String::new(),
                client_secret: secret.into(),
                bot_token: String::new(),
                redirect_uri: String::new(),
                api: String::new(),
                memo: Default::default(),
                limits: Default::default(),
            },
            secure: false,
            rate: Default::default(),
            ips: Default::default(),
            vpn_logged: Default::default(),
        };
        let a = st("app-secret");
        let sealed = seal(&a, "totp:1", "JBSWY3DPEHPK3PXP");
        assert!(sealed.starts_with("s1:") && !sealed.contains("JBSWY3DPEHPK3PXP"));
        assert_ne!(
            sealed,
            seal(&a, "totp:1", "JBSWY3DPEHPK3PXP"),
            "a new nonce each time"
        );
        assert_eq!(
            open(&a, "totp:1", &sealed).as_deref(),
            Some("JBSWY3DPEHPK3PXP")
        );
        assert_eq!(open(&a, "totp:2", &sealed), None, "another user's row");
        assert_eq!(
            open(&st("new-secret"), "totp:1", &sealed),
            None,
            "the client secret changed"
        );
        let mut bad = sealed.clone();
        let last = bad.pop().unwrap();
        bad.push(if last == '0' { '1' } else { '0' });
        assert_eq!(open(&a, "totp:1", &bad), None, "a changed tag");
        assert_eq!(
            open(&a, "totp:1", "PLAIN").as_deref(),
            Some("PLAIN"),
            "rows from before sealing"
        );
        assert_ne!(sid_hash("abc"), "abc");
    }

    /// The `Set-Cookie` lines of a jar's changes.
    fn set_cookies(jar: CookieJar) -> Vec<String> {
        let r = (jar, ()).into_response();
        r.headers()
            .get_all(axum::http::header::SET_COOKIE)
            .iter()
            .map(|v| v.to_str().unwrap().to_string())
            .collect()
    }

    fn jar_of(cookies: &str) -> CookieJar {
        let mut h = axum::http::HeaderMap::new();
        h.insert(axum::http::header::COOKIE, cookies.parse().unwrap());
        CookieJar::from_headers(&h)
    }

    #[test]
    fn removal_cookie_has_the_login_path() {
        let set = set_cookies(drop_sid(jar_of("sid=x"), false));
        assert!(
            set.len() == 1
                && set[0].starts_with("sid=;")
                && set[0].contains("Path=/")
                && set[0].contains("Max-Age=0"),
            "{set:?}"
        );
    }

    /// On https the session cookie is `__Host-sid` (Secure, `Path=/`, no Domain); the plain names stay
    /// on a local http run. A logout removes both names, a new login sets the new one and removes
    /// the old one.
    #[test]
    fn https_cookies_have_the_host_prefix() {
        assert_eq!(name("sid", true), "__Host-sid");
        assert_eq!(name("oauth_state", true), "__Host-oauth_state");
        assert_eq!(name("login_next", true), "__Host-login_next");
        assert_eq!(name("sid", false), "sid");
        let set = set_cookies(set_sid(jar_of("sid=old"), "new".into(), true));
        assert!(
            set.iter().any(|c| c.starts_with("__Host-sid=new;")
                && c.contains("Secure")
                && c.contains("Path=/")
                && !c.contains("Domain")),
            "{set:?}"
        );
        assert!(
            set.iter()
                .any(|c| c.starts_with("sid=;") && c.contains("Max-Age=0") && c.contains("Secure")),
            "{set:?}"
        );
        let set = set_cookies(drop_sid(jar_of("__Host-sid=a; sid=b"), true));
        assert_eq!(set.len(), 2, "{set:?}");
        assert_eq!(
            sid_of(&jar_of("__Host-sid=a; sid=b"), true),
            Some(("a".into(), false))
        );
        assert_eq!(sid_of(&jar_of("sid=b"), true), Some(("b".into(), true)));
        assert_eq!(sid_of(&jar_of("sid=b"), false), Some(("b".into(), false)));
        assert_eq!(sid_of(&jar_of("__Host-sid=a"), false), None);
    }

    /// The move to `__Host-sid` (migration 4270): a session from before the move still opens with its
    /// old `sid` cookie, so nobody is logged out by the update; a newer session planted under the
    /// old name is refused. "Log out everywhere" ends every session of the person, and only theirs.
    #[tokio::test]
    async fn old_cookie_only_for_old_sessions_and_log_out_everywhere() {
        let Some((st, _, _)) = crate::api::g3_handler_tests::setup(9_499_300_000).await else {
            return;
        };
        let st = AppState { secure: true, ..st };
        let user = 9_499_400_000 + std::process::id() as i64;
        let other = user + 1;
        let sess = |cookie: String| {
            let (mut parts, _) = axum::http::Request::builder()
                .header("cookie", cookie)
                .body(())
                .unwrap()
                .into_parts();
            let st = st.clone();
            async move { Sess::from_request_parts(&mut parts, &st).await }
        };
        let rows = [
            (format!("before-{user}"), user, true),
            (format!("after-{user}"), user, false),
            (format!("phone-{user}"), user, false),
            (format!("theirs-{user}"), other, false),
        ];
        for (sid, u, old) in &rows {
            sqlx::query("insert into dash_session (id, user_id, username, access_token, csrf, expires_at, old_cookie) values ($1, $2, 't', 'tok', 'c', now() + interval '1 day', $3)")
                .bind(sid_hash(sid)).bind(u).bind(old).execute(&st.db).await.unwrap();
        }
        let (before, after) = (&rows[0].0, &rows[1].0);
        assert!(
            sess(format!("sid={before}")).await.is_ok(),
            "logged in at the update"
        );
        assert!(
            matches!(
                sess(format!("sid={after}")).await,
                Err(ApiError::Unauthorized)
            ),
            "a newer session under the old name"
        );
        let s = sess(format!("__Host-sid={after}")).await.unwrap();
        let (jar, Json(v)) =
            logout_all(State(st.clone()), s, jar_of(&format!("__Host-sid={after}")))
                .await
                .unwrap();
        assert_eq!(v["ended"], 3);
        assert!(set_cookies(jar)[0].starts_with("__Host-sid=;"));
        let left: Vec<i64> =
            sqlx::query_scalar("select user_id from dash_session where user_id = any($1)")
                .bind(vec![user, other])
                .fetch_all(&st.db)
                .await
                .unwrap();
        assert_eq!(left, vec![other], "another person's login stays");
        sqlx::query("delete from dash_session where user_id = $1")
            .bind(other)
            .execute(&st.db)
            .await
            .unwrap();
    }
}
