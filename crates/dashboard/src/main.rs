mod access;
mod api;
mod appeals;
mod auth;
mod auto_setup;
mod botmsgs;
mod channel_access;
mod channels;
mod datareq;
mod diff;
mod discord;
mod discord_edit;
mod embeds;
mod exempt_roles;
mod feedfollow;
mod feedhooks;
mod feeds;
mod forms;
mod forms_web;
mod give_all;
mod give_role;
mod giveaway_plans;
mod giveaways;
mod greetings;
mod layout;
mod layout_file;
mod lockdown;
mod mcp;
mod msgauto;
mod msgcats;
mod msgdead;
mod msghooks;
mod msgrules;
mod msgsticky;
mod msgtags;
mod msgtrig;
mod mydata;
mod ops;
mod otp;
mod overview;
mod overview_on;
mod packed;
mod plan;
mod profile;
mod push_queue;
mod raiders;
mod reaction_roles;
mod records;
mod recovery;
mod roles;
mod rowmodel;
mod savedcolours;
mod schema;
mod sections;
mod secure;
mod security_setup;
#[cfg(test)]
mod speed_tests;
mod staff_role;
mod stats;
mod store;
#[cfg(test)]
mod strict_discord;
mod tickets;
mod update;
mod verify;
mod voice;
mod way_in;

use axum::{
    extract::DefaultBodyLimit,
    http::{
        header::{
            CACHE_CONTROL, CONTENT_SECURITY_POLICY, REFERRER_POLICY, STRICT_TRANSPORT_SECURITY,
            X_CONTENT_TYPE_OPTIONS, X_FRAME_OPTIONS,
        },
        HeaderValue, StatusCode,
    },
    middleware,
    response::{IntoResponse, Response},
    routing::{get, post, put},
    Json, Router,
};
use serde_json::json;
use sqlx::PgPool;
use tower_http::{
    services::ServeDir,
    set_header::SetResponseHeaderLayer,
    trace::{DefaultOnResponse, TraceLayer},
};
use tracing::Level;

// shortcut: in-memory state, correct only while the dashboard runs as one process; move to the DB if it scales out.
pub type Shared<K, V> = std::sync::Arc<std::sync::Mutex<std::collections::HashMap<K, V>>>;

#[derive(Clone)]
pub struct AppState {
    pub db: PgPool,
    pub discord: discord::Discord,
    pub secure: bool,
    /// Per-session request buckets.
    pub rate: Shared<String, auth::Bucket>,
    /// Tor, VPN and hosting ranges for web verification's VPN block.
    pub ips: std::sync::Arc<brim_automod::iplist::IpLists>,
    /// When a member's VPN refusal was last logged, per (guild, user).
    pub vpn_logged: Shared<(i64, i64), i64>,
}

#[derive(Debug)]
pub enum ApiError {
    Unauthorized,
    Forbidden(&'static str),
    /// Needs a fresh TOTP code (or enrollment) before this write.
    StepUp,
    NotFound,
    /// 429 with its own message: says which limit was hit and for how long.
    TooMany(String),
    Conflict(i32),
    /// Discord holds Brim's calls back for this long.
    Wait(std::time::Duration),
    /// 409 with its own message.
    Busy(&'static str),
    BadRequest(String),
    Internal(anyhow::Error),
}

impl<E: Into<anyhow::Error>> From<E> for ApiError {
    fn from(e: E) -> Self {
        let e = e.into();
        match discord::asked_to_wait(&e) {
            Some(wait) => ApiError::Wait(wait),
            None => ApiError::Internal(e),
        }
    }
}

impl ApiError {
    /// `other` for a failed call to Discord, but a wait stays a wait.
    pub fn or_wait(e: &anyhow::Error, other: ApiError) -> Self {
        discord::asked_to_wait(e).map_or(other, ApiError::Wait)
    }

    /// A failed send of the shared send path (`brim_core::msgsend`): a reason staff can act on is
    /// shown as it is.
    pub fn of(e: brim_core::msgsend::Fail) -> Self {
        use brim_core::msgsend::Fail;
        match e {
            Fail::Refused(t) => ApiError::BadRequest(t),
            Fail::NotFound => ApiError::NotFound,
            Fail::Other(e) => e.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let (code, body) = match self {
            ApiError::Unauthorized => {
                (StatusCode::UNAUTHORIZED, json!({"error": "login required"}))
            }
            ApiError::Forbidden(m) => (StatusCode::FORBIDDEN, json!({"error": m})),
            ApiError::StepUp => (StatusCode::FORBIDDEN, json!({"error": "step_up_required"})),
            ApiError::NotFound => (StatusCode::NOT_FOUND, json!({"error": "not found"})),
            ApiError::TooMany(m) => (StatusCode::TOO_MANY_REQUESTS, json!({"error": m})),
            ApiError::Wait(wait) => (
                StatusCode::TOO_MANY_REQUESTS,
                json!({"error": discord::wait_text(wait)}),
            ),
            ApiError::Conflict(v) => (
                StatusCode::CONFLICT,
                json!({"error": "config changed, reload", "current_version": v}),
            ),
            ApiError::Busy(m) => (StatusCode::CONFLICT, json!({"error": m})),
            ApiError::BadRequest(m) => (StatusCode::BAD_REQUEST, json!({"error": m})),
            ApiError::Internal(e) => {
                // The cause stays in the log (inside the request span: method and path); the user
                // gets only the random code that finds this line through logs_tail. The UI keeps a toast
                // with this code up (ui/src/common.rs `run`).
                let id = error_id();
                tracing::error!(error_id = %id, "{e:#}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    json!({"error": internal_text(&e, &id)}),
                )
            }
        };
        (code, Json(body)).into_response()
    }
}

impl ApiError {
    /// The error as words for a page that reads it later (a background run's state).
    pub(crate) fn said(self) -> String {
        match self {
            ApiError::Forbidden(m) | ApiError::Busy(m) => m.into(),
            ApiError::TooMany(m) | ApiError::BadRequest(m) => m,
            ApiError::Wait(wait) => discord::wait_text(wait),
            ApiError::Conflict(_) => "the settings changed meanwhile; run it again".into(),
            ApiError::Internal(e) => {
                let id = error_id();
                tracing::error!(error_id = %id, "{e:#}");
                internal_text(&e, &id)
            }
            ApiError::Unauthorized | ApiError::StepUp => "your login or 2FA ran out".into(),
            ApiError::NotFound => "something it needs no longer exists".into(),
        }
    }
}

/// 8 random characters without look-alikes (0/O, 1/I): 32 symbols, so a byte maps without bias.
fn error_id() -> String {
    const ABC: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut b = [0u8; 8];
    rand::fill(&mut b);
    b.iter().map(|x| ABC[usize::from(x % 32)] as char).collect()
}

/// What an unexpected error says to the user: the issue in plain words, never "internal
/// error" (owner decision 2026-11-15). Never the URL: a webhook path holds its token.
fn internal_text(e: &anyhow::Error, id: &str) -> String {
    let status = e
        .chain()
        .find_map(|c| c.downcast_ref::<reqwest::Error>())
        .and_then(|e| e.status());
    let plain = match status.map(|s| s.as_u16()) {
        Some(404) => "Discord says something this needs no longer exists (a deleted channel or role). Reload the page and try again.".into(),
        Some(403) => "Discord refused: Brim lacks a permission for this, or a role sits above Brim's role.".into(),
        Some(429) => "Discord is limiting requests right now. Try again in a minute.".into(),
        Some(s) => format!("Discord answered with error {s}. Try again in a minute."),
        None => return format!("Server error, code {id}. The cause is in the dashboard log."),
    };
    format!("{plain} (code {id})")
}

/// The UI page with the site's address in its link preview tags (they need a full URL).
fn site_page(html: &str, redirect_uri: &str) -> String {
    let base = redirect_uri.trim_end_matches("/auth/callback");
    html.replace("__SITE__", &base.replace(['"', '<', '>', '&'], ""))
}

/// The browser's script rule: only the UI's own files and the inline scripts of `page` (by their
/// hash), so markup injected into a page can not run a script (security review 2026-11-22).
fn script_csp(page: Option<&str>) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use sha2::{Digest, Sha256};
    let hashes: String = inline_scripts(page.unwrap_or(""))
        .iter()
        .map(|s| format!(" 'sha256-{}'", STANDARD.encode(Sha256::digest(s))))
        .collect();
    format!("script-src 'self' 'wasm-unsafe-eval'{hashes}; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'")
}

/// The bodies of the `<script>` elements without a `src`.
fn inline_scripts(html: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut rest = html;
    while let Some(at) = rest.find("<script") {
        rest = &rest[at..];
        let Some(open) = rest.find('>') else { break };
        let Some(close) = rest.find("</script>") else {
            break;
        };
        if close > open && !rest[..open].contains(" src=") {
            out.push(&rest[open + 1..close]);
        }
        rest = &rest[close.max(open)..];
        rest = rest.get(1..).unwrap_or("");
    }
    out
}

/// The script rule of a page the server makes itself: only scripts that carry `nonce`, plus `hosts`.
pub(crate) fn nonce_csp(nonce: &str, hosts: &str) -> HeaderValue {
    HeaderValue::from_str(&format!(
        "script-src 'nonce-{nonce}'{hosts}; object-src 'none'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'"
    ))
    .expect("a nonce and hosts are header-safe")
}

/// Whether trunk named this built file by a hash of its content (`name-1a2b3c4d5e6f7a8b.js`,
/// `name-1a2b3c4d5e6f7a8b_bg.wasm`): a file of that name never changes. Copied assets keep their names.
fn hashed_asset(path: &str) -> bool {
    let Some((stem, ext)) = path.rsplit_once('.') else {
        return false;
    };
    let stem = stem.strip_suffix("_bg").unwrap_or(stem);
    matches!(ext, "js" | "wasm" | "css")
        && stem.rsplit_once('-').is_some_and(|(_, h)| {
            (8..=16).contains(&h.len()) && h.bytes().all(|b| b.is_ascii_hexdigit())
        })
}

/// A hashed UI file is kept by the browser, so a page load asks only for index.html again.
async fn cache_hashed(req: axum::extract::Request, next: middleware::Next) -> Response {
    let hashed = hashed_asset(req.uri().path());
    let mut res = next.run(req).await;
    if hashed && res.status() == StatusCode::OK {
        res.headers_mut().insert(
            CACHE_CONTROL,
            HeaderValue::from_static("public, max-age=31536000, immutable"),
        );
    }
    res
}

pub fn router(st: AppState, dist: &str) -> Router {
    let g = "/api/guilds/{guild}";
    let html = std::fs::read_to_string(std::path::Path::new(dist).join("index.html"))
        .ok()
        .map(|h| site_page(&h, &st.discord.redirect_uri));
    let csp = HeaderValue::from_str(&script_csp(html.as_deref()))
        .expect("hashes and keywords are header-safe");
    let page = html.map(axum::response::Html);
    let secure = st.secure;
    let files = packed::table(dist);
    let root = Router::new();
    // Without a built UI the fallback below answers / with its "not built" message.
    let root = match page {
        Some(p) => root.route("/", get(move || async move { p })),
        None => root,
    };
    root
        .route("/auth/login", get(auth::login))
        .route("/invite", get(auth::invite))
        .route("/auth/callback", get(auth::callback))
        .route("/auth/logout", post(auth::logout))
        .route("/auth/logout-all", post(auth::logout_all))
        .route("/api/me", get(auth::me))
        .route("/api/totp/enroll", post(auth::totp_enroll))
        .route("/api/totp/verify", post(auth::totp_verify))
        .route("/api/guilds", get(api::guilds))
        .route("/api/permit-catalog", get(api::permit_catalog))
        .route("/api/limits", get(api::limits))
        .route("/api/previews", get(api::previews))
        .route("/api/commands", get(api::commands))
        .route("/api/legal/{doc}", get(api::legal))
        .route(&format!("{g}/config"), get(api::get_config))
        .route(&format!("{g}/access"), get(api::page_access))
        .route(
            &format!("{g}/config/{{section}}"),
            put(api::put_section).layer(DefaultBodyLimit::max(256 * 1024)),
        )
        .route(&format!("{g}/permits"), put(api::put_permits))
        .route(
            &format!("{g}/import"),
            post(api::import).layer(DefaultBodyLimit::max(1024 * 1024)),
        )
        .route(&format!("{g}/history"), get(api::history))
        .route(&format!("{g}/history/actions"), get(api::history_actions))
        .route(&format!("{g}/mcp-reads"), get(api::mcp_reads))
        .route(
            &format!("{g}/history/{{from}}/{{to}}"),
            get(api::diff_versions),
        )
        .route(
            &format!("{g}/history/{{version}}/rollback"),
            post(api::rollback).layer(DefaultBodyLimit::max(16 * 1024)),
        )
        .route(&format!("{g}/purge"), post(api::purge))
        .merge(sections::routes())
        .merge(auto_setup::routes())
        .merge(discord_edit::routes())
        .merge(ops::routes())
        .merge(lockdown::routes())
        .merge(recovery::routes())
        .merge(channels::routes())
        .merge(staff_role::routes())
        .merge(layout::routes())
        .merge(appeals::routes())
        .merge(forms_web::routes())
        .merge(records::routes())
        .merge(raiders::routes())
        .merge(datareq::routes())
        .merge(verify::routes())
        .merge(mydata::routes())
        .merge(embeds::routes())
        .merge(msghooks::routes())
        .merge(msgrules::routes())
        .merge(msgauto::routes())
        .merge(msgtrig::routes())
        .merge(msgsticky::routes())
        .merge(feeds::routes())
        .merge(forms::routes())
        .merge(reaction_roles::routes())
        .merge(give_all::routes())
        .merge(giveaways::routes())
        .merge(giveaway_plans::routes())
        .merge(feedhooks::routes())
        .merge(msgtags::routes())
        .merge(msgcats::routes())
        .merge(savedcolours::routes())
        .merge(botmsgs::routes())
        .merge(stats::routes())
        .merge(update::routes())
        .merge(mcp::routes())
        .merge(profile::routes())
        .merge(secure::routes())
        .merge(layout_file::routes())
        // Only routes, not the static UI: one page load fetches many assets.
        .route_layer(middleware::from_fn_with_state(st.clone(), auth::rate_limit))
        .route_layer(middleware::from_fn(discord::mark_known))
        // Outside the limiter, which keys on the address this leaves.
        .layer(middleware::from_fn(auth::edge_only))
        // Hash routing means the server never needs an index.html fallback; one would also hide
        // missing assets by answering a stale hashed .js/.wasm request with HTML.
        .fallback_service(
            tower::ServiceBuilder::new()
                .layer(middleware::from_fn(cache_hashed))
                .layer(middleware::from_fn(move |q, n| packed::serve(files.clone(), q, n)))
                .service(ServeDir::new(dist).not_found_service(axum::routing::any(|| async {
                    (StatusCode::NOT_FOUND, "Not found. If this is the dashboard root, the web UI was not built into the image. Build it as DEPLOY.md in the Brim repository on GitHub says, section 5 \"Updating\", paragraph \"To build on the server instead of pulling\".")
                }))),
        )
        .layer(SetResponseHeaderLayer::if_not_present(
            CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        ))
        .layer(SetResponseHeaderLayer::overriding(
            X_FRAME_OPTIONS,
            HeaderValue::from_static("DENY"),
        ))
        // Scripts only; images, styles and frames stay open for the message previews. if_not_present:
        // /media, the verify page and the raid page set their own.
        .layer(SetResponseHeaderLayer::if_not_present(
            CONTENT_SECURITY_POLICY,
            csp,
        ))
        .layer(SetResponseHeaderLayer::overriding(
            X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        ))
        // HTTPS only from now on (a year), also when the edge does not add it. Not on a local http run,
        // where a browser would then refuse the plain address. Not for subdomains: the dashboard may
        // be on a domain whose other sites the owner runs on plain http.
        .layer(SetResponseHeaderLayer::overriding(
            STRICT_TRANSPORT_SECURITY,
            move |_: &Response| {
                secure.then(|| HeaderValue::from_static("max-age=31536000"))
            },
        ))
        .layer(SetResponseHeaderLayer::overriding(
            REFERRER_POLICY,
            HeaderValue::from_static("same-origin"),
        ))
        .layer(
            TraceLayer::new_for_http()
                // Path only: the query holds the Discord login code and state, and member search text.
                .make_span_with(|req: &axum::extract::Request| {
                    tracing::info_span!("request", method = %req.method(), path = req.uri().path(), version = ?req.version())
                })
                .on_response(DefaultOnResponse::new().level(Level::INFO)),
        )
        .with_state(st)
}

/// Loads the emoji ids again each time the bot uploads new or changed emojis (`NOTIFY
/// app_emojis`, the bot's `app_emojis.rs`), so the dashboard needs no restart for them.
async fn emojis_reload(st: AppState) {
    async fn heard(st: &AppState) -> sqlx::Result<()> {
        let mut l = sqlx::postgres::PgListener::connect_with(&st.db).await?;
        l.listen(brim_core::bot_noted::EMOJIS_CHANGED).await?;
        loop {
            l.recv().await?;
            for wait in [0, 5, 30] {
                tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
                match st.discord.load_emojis().await {
                    Ok(()) => break,
                    Err(e) => tracing::warn!(?e, "loading the new emoji ids failed"),
                }
            }
        }
    }
    loop {
        if let Err(e) = heard(&st).await {
            tracing::warn!(
                ?e,
                "the emoji listener stopped; it starts again in a minute"
            );
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let _log = brim_core::log::init(
        "dashboard",
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
    );
    let env = |k: &str| std::env::var(k).map_err(|_| anyhow::anyhow!("{k} not set"));
    let base = env("DASHBOARD_URL")?;
    // The session cookie is always Secure, except on a local test run (security review t-ds-session-scope).
    let secure = base.starts_with("https://");
    let local = ["http://localhost", "http://127.0.0.1", "http://[::1]"]
        .iter()
        .any(|l| {
            base.strip_prefix(l)
                .is_some_and(|r| r.is_empty() || r.starts_with([':', '/']))
        });
    if !secure && !local {
        anyhow::bail!(
            "DASHBOARD_URL must start with https:// (only a local run may use http://localhost)"
        );
    }
    let db = brim_core::db::connect(&env("DATABASE_URL")?).await?;
    let st = AppState {
        db,
        secure,
        rate: Default::default(),
        ips: Default::default(),
        vpn_logged: Default::default(),
        discord: discord::Discord {
            // A hung Discord call would otherwise hold a dashboard request forever.
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(15))
                .user_agent(concat!(
                    "DiscordBot (https://github.com/thomkr01/Brim, ",
                    env!("CARGO_PKG_VERSION"),
                    ")"
                ))
                .build()?,
            client_id: env("DISCORD_CLIENT_ID")?,
            client_secret: env("DISCORD_CLIENT_SECRET")?,
            bot_token: brim_core::config::discord_token()?,
            redirect_uri: format!("{}/auth/callback", base.trim_end_matches('/')),
            api: std::env::var("DISCORD_API_BASE")
                .unwrap_or_else(|_| "https://discord.com/api/v10".into()),
            memo: Default::default(),
            limits: Default::default(),
        },
    };
    // Before the first call to Discord: a wait of the bot counts here too.
    tokio::spawn(brim_automod::waits::share(
        st.db.clone(),
        st.discord.limiter().clone(),
    ));
    let ips = st.ips.clone();
    tokio::spawn(async move {
        let mut failures = 0;
        loop {
            let loaded = ips.refresh().await;
            let wait = brim_automod::sites::next_refresh(loaded, &mut failures);
            tokio::time::sleep(wait).await;
        }
    });
    tokio::spawn(feedfollow::run(st.clone()));
    tokio::spawn(auth::prune_sessions_hourly(st.db.clone()));
    // Feed secrets stored before sealing (migration of existing rows; a no-op after the first start).
    match feedhooks::seal_old(&st).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(n, "sealed the old feed secrets"),
        Err(e) => tracing::warn!(
            ?e,
            "sealing the old feed secrets failed; they are tried again at the next start"
        ),
    }
    if let Err(e) = st.discord.load_emojis().await {
        tracing::warn!(?e, "custom emojis not loaded, using Unicode fallbacks");
    }
    tokio::spawn(emojis_reload(st.clone()));
    // A setup the last stop of the dashboard cut off goes on.
    tokio::spawn(auto_setup::go_on(st.clone()));
    let dist =
        std::env::var("DASHBOARD_DIST").unwrap_or_else(|_| "crates/dashboard/ui/dist".into());
    if !std::path::Path::new(&dist).join("index.html").is_file() {
        tracing::error!(
            "no index.html in {dist}: the web UI was not built or copied, pages will be blank"
        );
    }
    let bind = std::env::var("BIND").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&bind).await?;
    tracing::info!("dashboard listening on {bind}, UI from {dist}, public URL {base}");
    // The peer address lets `auth::edge_only` tell the tunnel from other senders.
    axum::serve(
        listener,
        router(st, &dist).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn site_page_puts_the_site_address_in_the_preview_tags() {
        let html = r#"<meta property="og:image" content="__SITE__/link-preview.png" />"#;
        assert_eq!(
            super::site_page(html, "https://brim.example.com/auth/callback"),
            r#"<meta property="og:image" content="https://brim.example.com/link-preview.png" />"#
        );
        assert!(!super::site_page(html, "https://x\"><script>/auth/callback").contains("\"><"));
    }

    use super::*;

    #[test]
    fn the_script_rule_allows_only_the_page_own_inline_scripts() {
        let html = r#"<script type="module">init('/a.wasm')</script><script src="/x.js"></script><p></p><script>
  var a = 1;
</script>"#;
        assert_eq!(
            inline_scripts(html),
            ["init('/a.wasm')", "\n  var a = 1;\n"]
        );
        let csp = script_csp(Some(html));
        assert_eq!(csp.matches("'sha256-").count(), 2, "{csp}");
        assert!(csp.starts_with("script-src 'self' 'wasm-unsafe-eval' 'sha256-"));
        assert!(!csp.contains("unsafe-inline"));
        assert_eq!(script_csp(None).matches("'sha256-").count(), 0);
    }

    #[tokio::test]
    async fn internal_error_shows_only_a_code_that_is_in_the_log() {
        let r = ApiError::Internal(anyhow::anyhow!("secret cause 404 Not Found")).into_response();
        assert_eq!(r.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = axum::body::to_bytes(r.into_body(), 1024).await.unwrap();
        let msg = serde_json::from_slice::<serde_json::Value>(&body).unwrap()["error"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(!msg.contains("secret cause"), "{msg}");
        let id = msg
            .strip_prefix("Server error, code ")
            .and_then(|m| m.strip_suffix(". The cause is in the dashboard log."))
            .unwrap();
        assert_eq!(id.len(), 8);
        assert!(id
            .bytes()
            .all(|c| b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789".contains(&c)));
        assert_ne!(error_id(), error_id());
    }

    #[tokio::test]
    async fn api_routes_are_rate_limited_and_every_response_has_security_headers() {
        let st = AppState {
            db: sqlx::postgres::PgPoolOptions::new()
                .acquire_timeout(std::time::Duration::from_millis(200))
                .connect_lazy("postgres://x@127.0.0.1:1/x")
                .unwrap(),
            discord: discord::Discord {
                http: reqwest::Client::new(),
                client_id: String::new(),
                client_secret: String::new(),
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
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let dist = std::env::temp_dir().join(format!("brim-dist-{}", std::process::id()));
        std::fs::create_dir_all(&dist).unwrap();
        std::fs::write(dist.join("ui-0123456789abcdef_bg.wasm"), "w").unwrap();
        std::fs::write(dist.join("logo.svg"), "s").unwrap();
        // The same router on https: every answer, static files too, carries HSTS.
        let https = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let https_base = format!("http://{}", https.local_addr().unwrap());
        let app = router(
            AppState {
                secure: true,
                ..st.clone()
            },
            dist.to_str().unwrap(),
        );
        tokio::spawn(async move { axum::serve(https, app).await });
        let app = router(st, dist.to_str().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await });
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        // /auth/login answers without the database, so only the limiter decides the status.
        let get = |path: &str| {
            http.get(format!("{base}{path}"))
                .header("cookie", "sid=x")
                .send()
        };
        for _ in 0..auth::BURST as usize {
            assert_ne!(get("/auth/login").await.unwrap().status(), 429);
        }
        // The bucket refills while the loop runs, so allow a few more before the refusal.
        let mut limited = get("/auth/login").await.unwrap();
        for _ in 0..10 {
            if limited.status() == 429 {
                break;
            }
            limited = get("/auth/login").await.unwrap();
        }
        assert_eq!(limited.status(), 429);
        assert_eq!(limited.headers()["x-frame-options"], "DENY");
        let asset = get("/app.wasm").await.unwrap();
        assert_eq!(asset.status(), 404, "static files are not rate limited");
        assert_eq!(
            asset.headers()["content-security-policy"],
            script_csp(None).as_str()
        );
        assert_eq!(asset.headers()["x-content-type-options"], "nosniff");
        assert_eq!(asset.headers()["referrer-policy"], "same-origin");
        assert_eq!(asset.headers()["cache-control"], "no-cache");
        assert!(
            asset.headers().get("strict-transport-security").is_none(),
            "never on a local http run"
        );
        for path in ["/app.wasm", "/auth/login"] {
            let r = http
                .get(format!("{https_base}{path}"))
                .send()
                .await
                .unwrap();
            assert_eq!(
                r.headers()["strict-transport-security"],
                "max-age=31536000",
                "{path}"
            );
        }
        // Only a file named by its content hash is kept; a copied asset is checked on each load.
        let wasm = get("/ui-0123456789abcdef_bg.wasm").await.unwrap();
        assert_eq!(wasm.status(), 200);
        assert_eq!(
            wasm.headers()["cache-control"],
            "public, max-age=31536000, immutable"
        );
        assert_eq!(wasm.headers()["x-content-type-options"], "nosniff");
        assert_eq!(
            get("/logo.svg").await.unwrap().headers()["cache-control"],
            "no-cache"
        );
        std::fs::remove_dir_all(dist).unwrap();
    }

    #[test]
    fn only_trunk_hashed_names_count_as_hashed() {
        for yes in [
            "/brim-ui-0123456789abcdef.js",
            "/brim-ui-0123456789abcdef_bg.wasm",
            "/style-89abcdef01234567.css",
            "/a-1234abcd.js",
        ] {
            assert!(hashed_asset(yes), "{yes}");
        }
        for no in [
            "/logo.svg",
            "/app.wasm",
            "/emoji.json",
            "/fonts/poppins-700-latin.woff2",
            "/snippets/x-0123456789abcdef/inline0.js",
            "/x-notahash.js",
            "/a-0123456789abcdef0.js",
            "/x-0123456789abcdef.png",
        ] {
            assert!(!hashed_asset(no), "{no}");
        }
    }
}
