//! Web verification: a member signs in with Discord, passes Cloudflare Turnstile,
//! and the bot is told (as a `verify_grant` job) to hand out the roles.
use crate::{auth::Sess, store, ApiError, AppState};
use axum::{
    extract::{Path, State},
    response::{Html, IntoResponse, Redirect, Response},
    routing::get,
    Json, Router,
};
use axum_extra::extract::cookie::{Cookie, CookieJar};
use brim_automod::{iplist::IpLists, join::AltAction};
use brim_core::verify_pass::QUARANTINED;
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::IpAddr;

pub fn routes() -> Router<AppState> {
    Router::new().route("/verify/{guild}", get(page).post(submit))
}

pub(crate) fn keys() -> Option<(String, String)> {
    let k = |n| std::env::var(n).ok().filter(|v| !v.is_empty());
    Some((k("TURNSTILE_SITE_KEY")?, k("TURNSTILE_SECRET_KEY")?))
}

fn gate(cfg: &Value, have_keys: bool) -> Result<(), &'static str> {
    let v = &cfg["verification"];
    if v["enabled"] != true || v["mode"] != "Web" || cfg["modules"]["server_joins"] == false {
        return Err("Web verification is not turned on for this server.");
    }
    if brim_automod::join::verify_roles_of(cfg).is_empty() {
        return Err("This server has no verification roles set.");
    }
    if !have_keys {
        return Err("The captcha is not configured on this bot. Ask the server staff.");
    }
    Ok(())
}

fn shell(body: &str) -> Html<String> {
    shell_with("Verify", body)
}

/// The labels and buttons of every page the server makes itself. The box ends at the letters, so
/// the padding is the same above and below them in every font.
pub(crate) const LABEL_CSS: &str =
    "button,.tag{display:inline-block;text-box:trim-both cap alphabetic}";

/// The small page frame of the pages the server makes itself (verification, your data).
pub(crate) fn shell_with(title: &str, body: &str) -> Html<String> {
    Html(format!(
        r#"<!doctype html><html lang="en"><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>{title}</title><style>{LABEL_CSS}body{{overflow-wrap:anywhere;background:#1c1c1c;color:#eee;font:16px Poppins,system-ui,sans-serif;display:grid;place-items:center;min-height:100vh;margin:0;padding:1rem;box-sizing:border-box}}
main>:last-child{{margin-bottom:0}}main{{background:#212121;padding:2rem;border-radius:1rem;max-width:26rem;text-align:center}}button{{background:#1be725;color:#111;border:0;border-radius:.5rem;padding:1rem 1.4rem;font:inherit;font-weight:600;cursor:pointer;text-transform:uppercase}}
#close{{background:#e71b1b;color:#fff}}.tag{{background:#2f2f2f;border-radius:.4rem;padding:.4rem .6rem;font-size:.8rem;color:#bbb}}h1{{letter-spacing:.15em;padding-left:.15em;margin:.8rem 0 .3rem}}.sub{{color:#bbb;margin:0 0 1.2rem;text-wrap:balance}}.ok{{font-size:3rem;color:#1be725}}.left{{text-align:left}}.what h3{{font-size:.95rem;margin:1rem 0 .3rem}}.what ul{{margin:0;padding-left:1.2rem}}.small{{font-size:.85rem;color:#bbb;line-height:2}}code{{background:#2f2f2f;border:1px solid #3a3a3a;border-radius:.3rem;padding:.1rem .35rem;color:#eee;white-space:nowrap}}a{{color:#8ab4ff}}button.danger{{background:#e71b1b;color:#fff}}button:disabled{{opacity:.5;cursor:default}}</style>
<main>{body}</main>"#
    ))
}

/// What a member on hold reads: never why.
const HOLD: &str = r#"<span class="tag">Brim</span><h1>ON HOLD</h1><p class="sub">The staff of this server will look at your account. You do not need to do anything.</p>"#;

/// Whether this member waits for staff, while the server verifies its members.
async fn on_hold(st: &AppState, guild: i64, cfg: &Value, user: i64) -> Result<bool, ApiError> {
    Ok(crate::overview::on(cfg, "verification")
        && brim_core::verify_pass::waits_for_staff(&st.db, guild, user).await?)
}

async fn page(
    State(st): State<AppState>,
    Path(guild): Path<i64>,
    sess: Result<Sess, ApiError>,
) -> Result<Response, ApiError> {
    let Ok(s) = sess else {
        return Ok(Redirect::to(&format!("/auth/login?next=/verify/{guild}")).into_response());
    };
    let (_, cfg) = store::current(&st.db, guild).await?;
    if on_hold(&st, guild, &cfg, s.user_id).await? {
        let more = r#"<p class="small"><a href="/my-data">Delete my data</a></p>"#;
        return Ok(shell(&format!("{HOLD}{more}")).into_response());
    }
    let keys = keys();
    if let Err(m) = gate(&cfg, keys.is_some()) {
        return Ok(shell(&format!("<p>{m}</p>")).into_response());
    }
    // The page's own scripts carry a new nonce each time (security review 2026-11-22).
    let nonce = crate::auth::token();
    let widget = match &keys {
        Some((site, _)) => format!(
            r#"<script nonce="{nonce}" src="https://challenges.cloudflare.com/turnstile/v0/api.js" async defer></script><div class="cf-turnstile" data-sitekey="{site}"></div>"#
        ),
        None => String::new(),
    };
    // The browser id and the device check: one line before the button that says what Verify
    // compares, and a way to verify without the device code.
    let finder = Finder::of(&cfg);
    let device = finder.device;
    let note = match (finder.browser, device) {
        (false, false) => String::new(),
        (b, d) => format!(
            "<p>This server checks for alt accounts. Verify compares {} with the other members of this server. Brim keeps only hashes, and deletes them when you leave or ask.</p>",
            match (b, d) {
                (true, true) => "a random id this page keeps in your browser and a code made from this device",
                (true, false) => "a random id this page keeps in your browser",
                _ => "a code made from this device",
            }
        ),
    };
    let skip = if device {
        r#"<p class="small"><a href="" id="nodev">Verify without the device check</a></p>"#
    } else {
        ""
    };
    let page = shell(&format!(
        r#"<span class="tag">Brim</span><h1>VERIFICATION</h1><p class="sub">You are required to pass the captcha to get access to the server.</p><p>Signed in as {}.</p>{widget}{note}<p><button id="go">&#10003; Verify</button></p>{skip}<p id="msg" role="alert"></p><p class="small"><a href="/my-data">Delete my data</a></p>
<script nonce="{nonce}">{DEVICE_JS}
const send=async(dev)=>{{go.disabled=true;
const t=document.querySelector('[name=cf-turnstile-response]');
const device={device}&&dev?await code().catch(()=>null):null;
let r;try{{r=await fetch(location.pathname,{{method:'POST',headers:{{'content-type':'application/json','x-csrf-token':'{}'}},body:JSON.stringify({{token:t?t.value:'',device}})}})}}catch(e){{msg.textContent='Could not reach the server. Check your connection and try again.';go.disabled=false;return}}
const j=await r.json().catch(()=>({{}}));
if(r.ok){{document.querySelector('main').innerHTML=j.held?'{HOLD}<button id="close">Close</button>':j.checked?'<h1>THANK YOU</h1><p class="sub">Brim now checks your account.</p><button id="close">Close</button>':j.quarantined?'<span class="tag">Brim</span><h1>ON HOLD</h1><p class="sub">{QUARANTINED}</p><button id="close">Close</button>':'<div class="ok">&#10003;</div><h1>VERIFIED!</h1><p class="sub">Your roles arrive in a few seconds.</p><button id="close">Close</button>';document.getElementById('close').onclick=()=>window.close()}}
else if(r.status===401){{location.href='/auth/login?next='+location.pathname}}else{{msg.textContent=j.error||'Something went wrong.';go.disabled=false;window.turnstile&&turnstile.reset()}}}};
go.onclick=()=>send(true);const nd=document.getElementById('nodev');if(nd)nd.onclick=e=>{{e.preventDefault();if(!go.disabled)send(false)}};</script>"#,
        s.username.replace('&', "&amp;").replace('<', "&lt;"),
        s.csrf
    ));
    let csp = crate::nonce_csp(&nonce, " https://challenges.cloudflare.com");
    Ok(([(axum::http::header::CONTENT_SECURITY_POLICY, csp)], page).into_response())
}

#[derive(Deserialize)]
struct Body {
    token: String,
    /// The device code the page made (a SHA-256 in hex). None when the member chose to verify
    /// without the device check, or the server does not use it.
    #[serde(default)]
    device: Option<String>,
}

/// The device code: a SHA-256, made in the browser, of traits that stay the same on one device
/// (screen, pixel ratio, time zone, languages, platform, cores, memory, touch points, the graphics
/// card's name and how it draws a short text). The server never sees the traits. Phones of one model
/// often give the same code, so a device match alone is only a hint.
const DEVICE_JS: &str = r#"const code=async()=>{const n=navigator,s=screen;let gl='';try{const c=document.createElement('canvas').getContext('webgl');const d=c&&c.getExtension('WEBGL_debug_renderer_info');gl=d?c.getParameter(d.UNMASKED_RENDERER_WEBGL):''}catch(e){}
let px='';try{const c=document.createElement('canvas');c.width=220;c.height=30;const x=c.getContext('2d');x.textBaseline='top';x.font='16px Arial';x.fillStyle='#f60';x.fillRect(0,0,60,20);x.fillStyle='#069';x.fillText('Brim verify \u2713',2,2);px=c.toDataURL()}catch(e){}
const t=[s.width,s.height,s.colorDepth,devicePixelRatio,Intl.DateTimeFormat().resolvedOptions().timeZone,(n.languages||[]).join(','),n.platform,n.hardwareConcurrency,n.deviceMemory,n.maxTouchPoints,gl,px].join('|');
const h=await crypto.subtle.digest('SHA-256',new TextEncoder().encode(t));return [...new Uint8Array(h)].map(b=>b.toString(16).padStart(2,'0')).join('')};"#;

/// A device code as the page sends it: 64 hex digits. Anything else is left out.
fn device_code(raw: Option<&str>) -> Option<&str> {
    raw.filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Whether Cloudflare passed the captcha on this dashboard's own site. A token solved on another site
/// that uses the same site key (a copied key) is refused.
fn turnstile_pass(v: &Value, host: Option<&str>) -> bool {
    v["success"] == true && host.is_none_or(|h| v["hostname"].as_str() == Some(h))
}

async fn turnstile_ok(
    st: &AppState,
    secret: &str,
    token: &str,
    ip: Option<&str>,
) -> Result<bool, ApiError> {
    let mut form = vec![("secret", secret), ("response", token)];
    // The visitor's address lets Cloudflare check that the one who solved it is the one who sends it.
    if let Some(ip) = ip {
        form.push(("remoteip", ip));
    }
    let r = st
        .discord
        .http
        .post("https://challenges.cloudflare.com/turnstile/v0/siteverify")
        .form(&form)
        .send()
        .await;
    let host = reqwest::Url::parse(crate::msghooks::base(st))
        .ok()
        .and_then(|u| u.host_str().map(String::from));
    // A failed check service is not a wrong answer, and "internal error" would say neither.
    match r {
        Ok(r) => match r.json::<Value>().await {
            Ok(v) => return Ok(turnstile_pass(&v, host.as_deref())),
            Err(e) => tracing::warn!(?e, "turnstile answer was not JSON"),
        },
        Err(e) => tracing::warn!(?e, "turnstile check could not be reached"),
    }
    Err(ApiError::BadRequest(
        "The captcha check could not be reached. Try again in a minute.".into(),
    ))
}

async fn submit(
    State(st): State<AppState>,
    Path(guild): Path<i64>,
    headers: axum::http::HeaderMap,
    jar: CookieJar,
    s: Sess,
    Json(b): Json<Body>,
) -> Result<(CookieJar, Json<Value>), ApiError> {
    let (_, cfg) = store::current(&st.db, guild).await?;
    let keys = keys();
    gate(&cfg, keys.is_some()).map_err(|m| ApiError::BadRequest(m.into()))?;
    // Cloudflare's tunnel sets this; without it (local runs) the alt check is skipped.
    let ip = headers
        .get("cf-connecting-ip")
        .and_then(|v| v.to_str().ok());
    if let Some((_, secret)) = &keys {
        if !turnstile_ok(&st, secret, &b.token, ip).await? {
            return Err(ApiError::BadRequest("Captcha failed, try again.".into()));
        }
    }
    let in_guild = crate::auth::user_guilds(&st, &s)
        .await?
        .iter()
        .any(|g| g.id == guild.to_string());
    if !in_guild {
        return Err(ApiError::BadRequest("Join the server first.".into()));
    }
    if let Some(list) = vpn_hit(&st.ips, &cfg, ip).map_err(|m| ApiError::BadRequest(m.into()))? {
        if first_in_10_min(&st, guild, s.user_id) {
            brim_core::jobs::enqueue(
                &st.db,
                guild,
                "verify_blocked",
                json!({ "user": s.user_id, "list": list }),
                0,
            )
            .await?;
        }
        return Err(ApiError::BadRequest(
            "Verification is blocked from VPNs, proxies and hosting networks. Turn yours off and try again."
                .into(),
        ));
    }
    let finder = Finder::of(&cfg);
    // The browser id: the one this browser already holds, else a new one. Only set when the
    // finder looks at browsers.
    let browser = finder.browser.then(|| {
        jar.get(BROWSER_COOKIE)
            .map(|c| c.value().to_string())
            .filter(|v| v.len() == 64 && v.bytes().all(|b| b.is_ascii_hexdigit()))
            .unwrap_or_else(|| {
                let b: [u8; 32] = rand::random();
                b.iter().map(|b| format!("{b:02x}")).collect()
            })
    });
    let none = || (vec![], false);
    let (same_device, device_banned) =
        match device_code(b.device.as_deref()).filter(|_| finder.device) {
            Some(code) => matches(&st, guild, s.user_id, Signal::Device, code).await?,
            None => none(),
        };
    let ((same_ip, ip_banned), (same_browser, browser_banned)) = match finder.on {
        true => (
            match ip {
                Some(ip) => {
                    let net = network(ip);
                    matches(&st, guild, s.user_id, Signal::Net, &net).await?
                }
                None => none(),
            },
            match &browser {
                Some(id) => matches(&st, guild, s.user_id, Signal::Browser, id).await?,
                None => none(),
            },
        ),
        false => (none(), none()),
    };
    brim_core::jobs::enqueue(
        &st.db,
        guild,
        "verify_grant",
        json!({ "user": s.user_id, "same_ip": same_ip, "same_browser": same_browser,
                "same_device": same_device }),
        0,
    )
    .await?;
    // A login made for this page ends with the pass: a second press needs a new login and captcha.
    sqlx::query("delete from dash_session where id = $1 and verify_only")
        .bind(&s.id)
        .execute(&st.db)
        .await?;
    let jar = match (finder.on, browser) {
        (true, Some(id)) => jar.add(browser_cookie(id, st.secure)),
        _ => jar,
    };
    let strong = !(same_ip.is_empty() && same_browser.is_empty());
    let action = finder.action(strong, ip_banned || browser_banned || device_banned);
    Ok((
        jar,
        Json(answer(&st, guild, &cfg, s.user_id, action).await?),
    ))
}

/// What the page says after a pass. No roles come to a member on hold, in a quarantine or with a
/// kick or ban: the page must not say so.
async fn answer(
    st: &AppState,
    guild: i64,
    cfg: &Value,
    user: i64,
    action: AltAction,
) -> Result<Value, ApiError> {
    let held = action == AltAction::Hold || on_hold(st, guild, cfg, user).await?;
    let checked = matches!(action, AltAction::Kick | AltAction::Ban);
    // Verification's own join quarantine ends with this pass.
    let quarantined: bool = sqlx::query_scalar(
        "select exists(select 1 from quarantines where guild_id = $1 and user_id = $2 and not on_join)",
    )
    .bind(guild)
    .bind(user)
    .fetch_one(&st.db)
    .await?;
    Ok(json!({"ok": true, "held": held, "checked": checked, "quarantined": quarantined}))
}

/// The cookie that keeps the verify page's random browser id. Only for the verify pages, and never
/// read for anything else. It lasts 400 days (the most a browser keeps a cookie); its hash in the
/// database goes when the member leaves the server.
const BROWSER_COOKIE: &str = "brim_verify_browser";
const BROWSER_COOKIE_DAYS: i64 = 400;

fn browser_cookie(id: String, secure: bool) -> Cookie<'static> {
    let secure = if secure { "; Secure" } else { "" };
    let text = format!(
        "{BROWSER_COOKIE}={id}; Max-Age={}; Path=/verify; HttpOnly; SameSite=Strict{secure}",
        BROWSER_COOKIE_DAYS * 86_400
    );
    Cookie::parse(text).expect("the cookie text is built here")
}

/// The server's alt account finder settings (`verification.alt_finder`, `alt_browser`,
/// `alt_device`). The finder is off by default (`VerifyCfg::alt_finder`); turned off, nothing is
/// stored and nothing is compared.
struct Finder {
    on: bool,
    browser: bool,
    /// The device check: the page makes a code from this device's screen, time zone, language and
    /// graphics, hashed in the browser. The member can verify without it.
    device: bool,
    /// What a match does (`alt_action`).
    act: AltAction,
    /// What a match with a banned member does (`alt_ban_action`, else `alt_action`).
    act_banned: AltAction,
}

impl Finder {
    fn of(cfg: &Value) -> Self {
        let v = &cfg["verification"];
        let on = v["alt_finder"]
            .as_bool()
            .unwrap_or(brim_automod::join::VerifyCfg::default().alt_finder);
        let action = |k: &str| serde_json::from_value::<AltAction>(v[k].clone()).ok();
        let act = action("alt_action").unwrap_or_default();
        Self {
            on,
            browser: on
                && v["alt_browser"]
                    .as_bool()
                    .unwrap_or(brim_automod::join::VerifyCfg::default().alt_browser),
            device: on && v["alt_device"] == true,
            act,
            act_banned: action("alt_ban_action").unwrap_or(act),
        }
    }

    /// What the bot does with this pass, as `web_grant` picks it: `strong` is a network or browser
    /// match. The page never says what the finder found.
    fn action(&self, strong: bool, banned: bool) -> AltAction {
        match (self.on && strong, banned) {
            (false, _) => AltAction::Log,
            (true, true) => self.act_banned,
            (true, false) => self.act,
        }
    }
}

/// The network an address belongs to: an IPv4 address as it is, an IPv6 address as its first half
/// (`/64`). One home or phone gets one /64, and the rest of the address changes often.
fn network(ip: &str) -> String {
    match ip.trim().parse::<IpAddr>() {
        Ok(IpAddr::V6(v6)) if v6.to_ipv4_mapped().is_none() => {
            let s = v6.segments();
            format!("{:x}:{:x}:{:x}:{:x}::/64", s[0], s[1], s[2], s[3])
        }
        Ok(IpAddr::V6(v6)) => v6
            .to_ipv4_mapped()
            .map_or_else(String::new, |v4| v4.to_string()),
        Ok(IpAddr::V4(v4)) => v4.to_string(),
        Err(_) => ip.trim().to_string(),
    }
}

/// What a row of `verify_ips` hashes.
#[derive(Clone, Copy)]
enum Signal {
    Net,
    Browser,
    Device,
}

impl Signal {
    fn kind(self) -> &'static str {
        match self {
            Signal::Net => "net",
            Signal::Browser => "browser",
            Signal::Device => "device",
        }
    }
}

/// The list that refuses this visitor when the VPN block is on. Err when it is on and the address is missing
/// (the request did not come through Cloudflare). Lists not loaded yet let everyone through, so a failed
/// download never stops every server's verification.
fn vpn_hit(
    lists: &IpLists,
    cfg: &Value,
    ip: Option<&str>,
) -> Result<Option<&'static str>, &'static str> {
    let v = &cfg["verification"];
    if v["block_vpn"] != true {
        return Ok(None);
    }
    let Some(ip) = ip.and_then(|s| s.trim().parse::<IpAddr>().ok()) else {
        return Err("Your connection could not be checked. Try again later.");
    };
    if !lists.loaded() {
        tracing::warn!("VPN block is on but no IP list is loaded yet; letting the member through");
        return Ok(None);
    }
    Ok(lists.verdict(ip, v["block_hosting"] != false))
}

/// One refusal log per member per 10 minutes, so pressing Verify in a loop does not flood the log.
fn first_in_10_min(st: &AppState, guild: i64, user: i64) -> bool {
    const GAP: i64 = 600_000;
    let now = chrono::Utc::now().timestamp_millis();
    let mut m = st.vpn_logged.lock().unwrap();
    if m.len() > 10_000 {
        m.retain(|_, t| *t > now - GAP);
        if m.len() > 10_000 {
            m.clear();
        }
    }
    match m.get(&(guild, user)) {
        Some(t) if *t > now - GAP => false,
        _ => {
            m.insert((guild, user), now);
            true
        }
    }
}

/// Keyed per server, so the hash says nothing outside it and no raw IP or browser id is stored. The key
/// comes from `FORMS_KEY` (`forms::derived_key`): it is never in the database, so a dump or a database
/// role cannot turn a row back into an address, and it stays the same after an update, so a member
/// who comes back later still matches. Only someone with both `.env` and the database could try
/// every address. Without `FORMS_KEY`, a key held only in this process's memory is used, and a
/// restart starts the matches over.
fn signal_hash(guild: i64, signal: Signal, value: &str) -> Vec<u8> {
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;
    static KEY: std::sync::OnceLock<[u8; 32]> = std::sync::OnceLock::new();
    let key = KEY
        .get_or_init(|| brim_core::forms::derived_key("alt-finder").unwrap_or_else(rand::random));
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("HMAC takes any key length");
    // The address keeps its old input, so a check right after an update still finds the day's rows.
    match signal {
        Signal::Net => m.update(format!("{guild}:{value}").as_bytes()),
        Signal::Browser => m.update(format!("{guild}:browser:{value}").as_bytes()),
        Signal::Device => m.update(format!("{guild}:device:{value}").as_bytes()),
    }
    m.finalize().into_bytes().to_vec()
}

/// Other members of this server who verified with the same signal (and banned members, for the ban
/// evasion mark); records this visit. A row stays while its member is in the server or banned from
/// it (`verify::on_leave` in the bot).
async fn matches(
    st: &AppState,
    guild: i64,
    user: i64,
    signal: Signal,
    value: &str,
) -> Result<(Vec<String>, bool), ApiError> {
    let hash = signal_hash(guild, signal, value);
    let others: Vec<(i64, bool)> = sqlx::query_as(
        "select user_id, banned from verify_ips v where guild_id = $1 and ip_hash = $2 and kind = $3
           and user_id <> $4 and (left_at is null or banned)
           and not exists (select 1 from alt_allowed a where a.guild_id = $1
                           and a.user_id = least(v.user_id, $4) and a.other_id = greatest(v.user_id, $4))",
    )
    .bind(guild)
    .bind(&hash)
    .bind(signal.kind())
    .bind(user)
    .fetch_all(&st.db)
    .await?;
    sqlx::query(
        "insert into verify_ips (guild_id, ip_hash, user_id, kind) values ($1, $2, $3, $4)
         on conflict (guild_id, ip_hash, user_id) do update set at = now(), left_at = null",
    )
    .bind(guild)
    .bind(&hash)
    .bind(user)
    .bind(signal.kind())
    .execute(&st.db)
    .await?;
    let banned = others.iter().any(|o| o.1);
    Ok((others.iter().map(|o| o.0.to_string()).collect(), banned))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The page speaks of the action the bot takes on the pass.
    #[test]
    fn a_ban_match_has_its_own_action() {
        use AltAction::{Hold, Kick, Log};
        let of = |v: Value| Finder::of(&json!({"verification": v}));
        let f = of(json!({"alt_finder": true, "alt_action": "Log", "alt_ban_action": "Hold"}));
        assert_eq!(f.action(true, true), Hold);
        assert_eq!((f.action(true, false), f.action(false, true)), (Log, Log));
        let f = of(json!({"alt_finder": true, "alt_action": "Hold", "alt_ban_action": "Log"}));
        assert_eq!((f.action(true, false), f.action(true, true)), (Hold, Log));
        let f = of(json!({"alt_finder": true, "alt_action": "Kick", "alt_ban_action": ""}));
        assert_eq!(f.action(true, true), Kick);
        let f = of(json!({"alt_finder": false, "alt_action": "Kick"}));
        assert_eq!(f.action(true, false), Log);
    }

    /// The page of a member on hold says so, never why, and has no captcha to pass. Nobody else's
    /// page does.
    #[tokio::test]
    async fn a_member_on_hold_reads_it_on_their_page() {
        let Some((st, mut s, g)) = crate::api::g3_handler_tests::setup(9_968_100_000).await else {
            return;
        };
        sqlx::query("delete from guild_config where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        sqlx::query("insert into guild_config (guild_id, version, config) values ($1, 1, $2)")
            .bind(g)
            .bind(json!({"verification": {"enabled": true, "mode": "Web", "roles": ["1"]}}))
            .execute(&st.db)
            .await
            .unwrap();
        let hold = json!({"user": 851, "staff": true});
        let kind = brim_core::verify_pass::DEADLINE;
        brim_core::jobs::enqueue(&st.db, g, kind, hold, i64::from(u32::MAX))
            .await
            .unwrap();
        let mut read = async |user: i64| {
            s.user_id = user;
            let r = page(State(st.clone()), Path(g), Ok(s.clone()))
                .await
                .unwrap();
            let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
            String::from_utf8_lossy(&body).to_string()
        };
        let held = read(851).await;
        assert!(
            held.contains("ON HOLD") && !held.contains(r#"id="go""#),
            "{held}"
        );
        assert!(!held.contains("alt"), "{held}");
        assert!(!read(852).await.contains(&HOLD[40..]));
        // With Server Joins off nothing holds anyone.
        sqlx::query("update guild_config set config = config || '{\"modules\": {\"server_joins\": false}}' where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        assert!(!read(851).await.contains("ON HOLD"));
        // The answer to a pass: a quarantine that verifying cannot end gives no role. Verification's
        // join quarantine ends with the pass.
        sqlx::query(
            "insert into quarantines (guild_id, user_id, saved_roles, on_join)
             values ($1, 853, '{}', false), ($1, 854, '{}', true)",
        )
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
        let cfg = json!({"verification": {"enabled": true}});
        for (user, quarantined) in [(853, true), (854, false), (852, false)] {
            let a = answer(&st, g, &cfg, user, AltAction::Log).await.unwrap();
            assert_eq!(a["quarantined"], quarantined, "{user}");
        }
        for sql in [
            "delete from quarantines where guild_id = $1",
            "delete from scheduled_jobs where guild_id = $1",
            "delete from guild_config where guild_id = $1",
        ] {
            sqlx::query(sql).bind(g).execute(&st.db).await.unwrap();
        }
    }

    #[test]
    fn gate_follows_mode_roles_and_keys() {
        let cfg = |mode, roles: Value| json!({"verification": {"enabled": true, "mode": mode, "roles": roles}});
        assert!(gate(&cfg("Web", json!(["1"])), false).is_err());
        assert_eq!(gate(&cfg("Web", json!(["1"])), true), Ok(()));
        assert!(gate(&cfg("ThirdParty", json!(["1"])), true).is_err());
        assert!(gate(&cfg("Captcha", json!(["1"])), true).is_err());
        assert!(gate(&cfg("Web", json!([])), true).is_err());
        assert!(gate(&json!({}), true).is_err());
        // Roles from the main roles, as the bot and the save read them.
        let mut main = cfg("Web", json!([]));
        main["lockdown"] = json!({"main_roles": ["2"]});
        assert_eq!(gate(&main, true), Ok(()));
    }

    #[test]
    fn vpn_block_refuses_listed_and_unknown_addresses() {
        let lists = IpLists::from_texts("1.1.1.1\n", "2.2.2.0/24\n", "3.3.0.0/16\n").unwrap();
        let on =
            |hosting: Value| json!({"verification": {"block_vpn": true, "block_hosting": hosting}});
        assert_eq!(
            vpn_hit(&lists, &json!({}), Some("1.1.1.1")),
            Ok(None),
            "off by default"
        );
        assert_eq!(vpn_hit(&lists, &json!({}), None), Ok(None));
        assert_eq!(
            vpn_hit(&lists, &on(Value::Null), Some("1.1.1.1")),
            Ok(Some("Tor"))
        );
        assert_eq!(
            vpn_hit(&lists, &on(Value::Null), Some(" 2.2.2.2 ")),
            Ok(Some("VPN"))
        );
        assert_eq!(
            vpn_hit(&lists, &on(Value::Null), Some("3.3.3.3")),
            Ok(Some("hosting network")),
            "hosting on by default"
        );
        assert_eq!(
            vpn_hit(&lists, &on(json!(false)), Some("3.3.3.3")),
            Ok(None)
        );
        assert_eq!(vpn_hit(&lists, &on(Value::Null), Some("8.8.8.8")), Ok(None));
        assert!(
            vpn_hit(&lists, &on(Value::Null), None).is_err(),
            "no address: refused"
        );
        assert!(vpn_hit(&lists, &on(Value::Null), Some("garbage")).is_err());
        assert_eq!(
            vpn_hit(&IpLists::default(), &on(Value::Null), Some("1.1.1.1")),
            Ok(None),
            "not loaded: let through"
        );
    }

    #[test]
    fn turnstile_needs_success_on_this_site() {
        let ok = json!({"success": true, "hostname": "dash.example.com"});
        assert!(turnstile_pass(&ok, Some("dash.example.com")));
        assert!(
            !turnstile_pass(&ok, Some("other.example.com")),
            "solved on another site"
        );
        assert!(!turnstile_pass(
            &json!({"success": true}),
            Some("dash.example.com")
        ));
        assert!(!turnstile_pass(
            &json!({"success": false, "hostname": "dash.example.com"}),
            Some("dash.example.com")
        ));
        assert!(
            turnstile_pass(&ok, None),
            "no site address set (local runs)"
        );
    }

    #[test]
    fn signal_hash_is_per_server_and_kind() {
        let h = |g, s, v| signal_hash(g, s, v);
        assert_eq!(h(1, Signal::Net, "1.2.3.4"), h(1, Signal::Net, "1.2.3.4"));
        assert_ne!(h(1, Signal::Net, "1.2.3.4"), h(2, Signal::Net, "1.2.3.4"));
        assert_ne!(h(1, Signal::Net, "1.2.3.4"), h(1, Signal::Net, "1.2.3.5"));
        assert_ne!(h(1, Signal::Net, "x"), h(1, Signal::Browser, "x"));
    }

    /// A match is the same signal in the same server only, with no time limit while both are members.
    #[tokio::test]
    async fn matches_stay_in_one_server_and_signal() {
        let Some((st, _, g)) = crate::api::g3_handler_tests::setup(9_731_000_000).await else {
            return;
        };
        let (a, b) = (g * 10 + 1, g * 10 + 2);
        let net = async |u| {
            let found = matches(&st, g, u, Signal::Net, "203.0.113.7").await;
            found.map(|f| f.0)
        };
        assert!(net(a).await.unwrap().is_empty());
        // Weeks later: still a match.
        sqlx::query("update verify_ips set at = now() - interval '60 days' where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        assert_eq!(net(b).await.unwrap(), [a.to_string()]);
        assert!(
            matches(&st, g, b, Signal::Browser, "203.0.113.7")
                .await
                .unwrap()
                .0
                .is_empty(),
            "a browser id never matches a network"
        );
        assert!(
            matches(&st, g + 1, b, Signal::Net, "203.0.113.7")
                .await
                .unwrap()
                .0
                .is_empty(),
            "another server never matches"
        );
        // Marked "Not an alt": the pair never matches again, either way round.
        sqlx::query("insert into alt_allowed (guild_id, user_id, other_id, added_by) values ($1, $2, $3, 1)")
            .bind(g)
            .bind(a)
            .bind(b)
            .execute(&st.db)
            .await
            .unwrap();
        assert!(
            net(b).await.unwrap().is_empty(),
            "a marked pair does not match"
        );
        let c = g * 10 + 3;
        assert_eq!(
            net(c).await.unwrap().len(),
            2,
            "a third member still matches both"
        );
        sqlx::query("update verify_ips set banned = true where guild_id = $1 and user_id = $2")
            .bind(g)
            .bind(a)
            .execute(&st.db)
            .await
            .unwrap();
        let found = matches(&st, g, c, Signal::Net, "203.0.113.7").await;
        assert!(found.unwrap().1, "one of the matches is banned");
        for t in ["verify_ips", "alt_allowed"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "delete from {t} where guild_id in ($1, $2)"
            )))
            .bind(g)
            .bind(g + 1)
            .execute(&st.db)
            .await
            .unwrap();
        }
    }

    #[test]
    fn a_device_code_is_64_hex_digits() {
        let ok = "ab".repeat(32);
        assert_eq!(device_code(Some(&ok)), Some(ok.as_str()));
        assert_eq!(device_code(Some("abc")), None);
        assert_eq!(device_code(Some(&"zz".repeat(32))), None);
        assert_eq!(device_code(None), None);
    }

    #[test]
    fn the_device_check_needs_its_switch() {
        let f = Finder::of(&json!({"verification": {}}));
        assert!(!f.device, "off by default");
        let f = Finder::of(&json!({"verification": {"alt_finder": true, "alt_device": true}}));
        assert!(f.device);
        let f = Finder::of(&json!({"verification": {"alt_finder": false, "alt_device": true}}));
        assert!(!f.device, "the device check needs the finder on");
    }

    #[test]
    fn the_browser_cookie_is_only_for_the_verify_pages() {
        let c = browser_cookie("ab".repeat(32), true);
        assert_eq!(c.path(), Some("/verify"));
        assert_eq!(c.http_only(), Some(true));
        assert_eq!(c.secure(), Some(true));
        assert_eq!(c.max_age().map(|d| d.whole_days()), Some(400));
    }

    #[test]
    fn an_ipv6_address_counts_by_its_first_half() {
        assert_eq!(
            network("2001:db8:1:2:aaaa::1"),
            network("2001:db8:1:2:bbbb::9")
        );
        assert_ne!(network("2001:db8:1:2::1"), network("2001:db8:1:3::1"));
        assert_eq!(network(" 203.0.113.7 "), "203.0.113.7");
        assert_eq!(network("::ffff:203.0.113.7"), "203.0.113.7");
    }

    #[test]
    fn the_finder_is_off_by_default() {
        let f = Finder::of(&json!({"verification": {"mode": "Web"}}));
        assert!(!f.on && !f.browser, "off, so no browser id either");
        let f = Finder::of(&json!({"verification": {"alt_finder": true}}));
        assert!(
            f.on && f.browser && f.act == AltAction::Log,
            "turned on: browsers on, a match only logs"
        );
        let f = Finder::of(&json!({"verification": {"alt_finder": false, "alt_browser": true}}));
        assert!(!f.browser, "the browser signal needs the finder on");
        let f = Finder::of(&json!({"verification": {"alt_finder": true, "alt_browser": false}}));
        assert!(
            f.on && !f.browser && f.act == AltAction::Log,
            "a match only logs by default"
        );
        let f = Finder::of(&json!({"verification": {"alt_finder": true, "alt_action": "Kick"}}));
        assert!(f.act != AltAction::Log);
    }
}
