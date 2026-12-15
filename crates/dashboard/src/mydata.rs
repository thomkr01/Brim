//! The web page where a person gets a file of their data or deletes it: `/my-data`. It signs
//! them in with Discord for this page only, like web verification, so a person in no server can
//! use it too. Both happen at once. The file is the one data file of `/mydata show`
//! (`brim_core::datareq::collect`), built when asked and never stored; the delete is the same
//! request as `/mydata delete` (`brim_core::datareq::ask`).
use crate::{auth::Sess, ApiError, AppState};
use axum::{
    extract::State,
    http::{header, HeaderMap},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
    Json, Router,
};
use brim_core::datareq::{self, Asked};
use serde_json::{json, Value};

pub const PATH: &str = "/my-data";
pub const FILE: &str = "/my-data/file";

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(PATH, get(page).post(delete))
        .route(FILE, post(file))
}

fn esc(t: &str) -> String {
    t.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Where the person's newest delete stands, as the page shows it.
#[derive(Debug, PartialEq)]
enum Delete {
    /// No delete in the last day: the page offers one.
    Offer,
    /// It runs now: the page waits and looks again.
    Running,
    /// It ended in the last hour: the page shows the result once.
    Done(String),
    /// Done earlier today: one delete a day, so the page offers none.
    Today,
}

fn delete_state(latest: &[datareq::Latest]) -> Delete {
    let now = chrono::Utc::now();
    let Some((_, status, _, done)) = latest.iter().find(|(kind, ..)| kind == "delete") else {
        return Delete::Offer;
    };
    match (status.as_str(), done) {
        ("pending" | "approved", _) => Delete::Running,
        ("done", Some(d)) if *d > now - chrono::Duration::hours(1) => {
            Delete::Done(d.format("%Y-%m-%d").to_string())
        }
        ("done", Some(d)) if *d > now - chrono::Duration::days(1) => Delete::Today,
        _ => Delete::Offer,
    }
}

/// What a delete does, in short groups, on the page before and after it. The Privacy page has
/// the full text.
const WHAT: &str = r#"<div class="left what">
<h3>Deleted</h3><ul>
<li>Cases, notes, reports and appeals about you</li>
<li>Tickets, strikes, verification and join records</li>
<li>Your stored name and avatar, staff roles and dashboard login</li>
</ul>
<h3>Kept without your ID</h3><ul>
<li>Entries that keep you banned or blocked</li>
</ul>
<h3>Kept until it ends</h3><ul>
<li>A warning that still counts (at most one month)</li>
<li>A running quarantine</li>
<li>What anti-nuke did to you (90 days)</li>
</ul>
<h3>Comes back</h3><ul>
<li>New data in servers with Brim you are still in</li>
<li>New data when you join or verify in a server with Brim again</li>
</ul></div>"#;

async fn page(
    State(st): State<AppState>,
    sess: Result<Sess, ApiError>,
) -> Result<Response, ApiError> {
    let Ok(s) = sess else {
        return Ok(Redirect::to(&format!("/auth/login?next={PATH}")).into_response());
    };
    let state = delete_state(&datareq::latest(&st.db, s.user_id).await?);
    let link = r#"<p><a href="/#/privacy">All details on the Privacy page</a></p>"#;
    let main = match &state {
        Delete::Running => {
            r#"<p>Brim is deleting your data. This page shows the result in a moment.</p>"#
                .to_string()
        }
        Delete::Done(day) => format!("<p>Your data was deleted on {day}.</p>{WHAT}{link}"),
        Delete::Offer | Delete::Today => {
            let delete = if state == Delete::Offer {
                r#"<p><label><input type="checkbox" id="sure"> I understand that this cannot be undone.</label></p>
<p><button id="go" class="danger" disabled>Delete my data</button></p>"#
            } else {
                ""
            };
            format!(
                r#"<p>Download what Brim stores about you, or delete it. Both happen at once.</p>{WHAT}{link}
<p><button id="file">Download my data</button></p>{delete}<p id="msg" role="alert"></p>
<p class="small">You can also DM Brim <code>/mydata show</code> or <code>/mydata delete</code>.</p>"#
            )
        }
    };
    let nonce = crate::auth::token();
    let running = state == Delete::Running;
    let body = format!(
        r#"<span class="tag">Brim</span><h1>YOUR DATA</h1><p class="sub">Signed in as {name}.</p>{main}
<script nonce="{nonce}">const post=(path,body)=>fetch(path,{{method:'POST',headers:{{'content-type':'application/json','x-csrf-token':'{csrf}'}},body}});
const fail=async(b,r)=>{{if(r&&r.status===401){{location.href='/auth/login?next={PATH}';return}}const j=r?await r.json().catch(()=>({{}})):{{}};msg.textContent=j.error||'Could not reach the server. Try again.';b.disabled=false}};
if(window.file){{file.onclick=async()=>{{file.disabled=true;let r;try{{r=await post('{FILE}','{{}}')}}catch(e){{return fail(file)}}
if(!r.ok)return fail(file,r);const a=document.createElement('a');a.href=URL.createObjectURL(await r.blob());a.download='brim-your-data.json';a.click();file.disabled=false}}}}
if(window.go){{sure.onchange=()=>{{go.disabled=!sure.checked}};go.onclick=async()=>{{go.disabled=true;let r;try{{r=await post('{PATH}','{{}}')}}catch(e){{return fail(go)}}
if(r.ok)location.reload();else fail(go,r)}}}}
if({running}){{setTimeout(()=>location.reload(),2000)}}</script>"#,
        name = esc(&s.username),
        csrf = s.csrf,
    );
    // The login the delete kept for this page ends once the page has shown the result.
    if matches!(state, Delete::Done(_)) {
        sqlx::query("DELETE FROM dash_session WHERE id = $1")
            .bind(&s.id)
            .execute(&st.db)
            .await?;
    }
    let page = crate::verify::shell_with("Your data", &body);
    let csp = crate::nonce_csp(&nonce, "");
    Ok(([(header::CONTENT_SECURITY_POLICY, csp)], page).into_response())
}

/// At most this many downloads and deletes from one address an hour; the database allows one new
/// delete a day for each person.
const PER_HOUR: f64 = 5.0;

fn too_many(st: &AppState, headers: &HeaderMap, peer: Option<std::net::IpAddr>) -> bool {
    let ip = brim_core::ratelimit::ip_key(&crate::auth::client_of(headers, peer));
    !brim_core::ratelimit::take(
        &st.rate,
        &format!("mydata:{ip}"),
        PER_HOUR,
        PER_HOUR / 3600.0,
    )
}

type Peer = Option<axum::Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>;

/// Tells the bot owner, as `/mydata` does. Only a note: nothing waits for an answer.
async fn tell_owner(st: &AppState, s: &Sess, kind: &str) {
    let Ok(owner) = st.discord.bot_owner().await else {
        return;
    };
    let Ok(owner) = owner.parse::<i64>() else {
        return;
    };
    let who = brim_core::people::gone(&s.username, s.user_id);
    let text = datareq::owner_notice(&who, kind, "on the web page");
    if let Err(e) = st
        .discord
        .dm(&st.db, None, owner, "dm.security", &[("text", &text)])
        .await
    {
        tracing::info!(?e, "data request: the bot owner's DM was not sent");
    }
}

/// The data file, built now and sent as a download; only its row counts are kept, as the record.
async fn file(
    State(st): State<AppState>,
    headers: HeaderMap,
    peer: Peer,
    s: Sess,
) -> Result<Response, ApiError> {
    if too_many(&st, &headers, peer.map(|p| p.0 .0.ip())) {
        return Err(ApiError::TooMany(
            "Too many requests from this address. Try again in an hour.".into(),
        ));
    }
    let data = datareq::collect(&st.db, s.user_id).await?;
    datareq::record_download(&st.db, s.user_id, &s.username, &datareq::counts_of(&data)).await?;
    tracing::info!(user = s.user_id, "data file downloaded on the web");
    tell_owner(&st, &s, "show").await;
    let bytes = serde_json::to_vec_pretty(&data).map_err(anyhow::Error::from)?;
    Ok((
        [
            (header::CONTENT_TYPE, "application/json"),
            (
                header::CONTENT_DISPOSITION,
                "attachment; filename=\"brim-your-data.json\"",
            ),
            (header::CACHE_CONTROL, "no-store"),
        ],
        bytes,
    )
        .into_response())
}

async fn delete(
    State(st): State<AppState>,
    headers: HeaderMap,
    peer: Peer,
    s: Sess,
) -> Result<Json<Value>, ApiError> {
    if too_many(&st, &headers, peer.map(|p| p.0 .0.ip())) {
        return Err(ApiError::TooMany(
            "Too many requests from this address. Try again in an hour.".into(),
        ));
    }
    // The delete ends every other login at once; this one lasts only until the page has shown
    // the result, at most an hour.
    sqlx::query("UPDATE dash_session SET verify_only = true, expires_at = LEAST(expires_at, now() + interval '1 hour') WHERE id = $1")
        .bind(&s.id)
        .execute(&st.db)
        .await?;
    if datareq::ask(&st.db, s.user_id, &s.username, "delete", Some(&s.id)).await? == Asked::Already
    {
        return Err(ApiError::BadRequest(datareq::ALREADY.into()));
    }
    tracing::info!(user = s.user_id, "data delete asked on the web");
    tell_owner(&st, &s, "delete").await;
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_delete_sets_the_page() {
        let at = |h: i64| chrono::Utc::now() - chrono::Duration::hours(h);
        let one = |status: &str, done: Option<i64>| {
            delete_state(&[("delete".into(), status.into(), at(30), done.map(at))])
        };
        assert_eq!(delete_state(&[]), Delete::Offer);
        assert_eq!(one("approved", None), Delete::Running);
        assert!(matches!(one("done", Some(0)), Delete::Done(_)));
        assert_eq!(one("done", Some(5)), Delete::Today);
        assert_eq!(one("done", Some(30)), Delete::Offer);
        assert_eq!(one("failed", Some(0)), Delete::Offer);
    }

    /// Without a login the page sends the person to the Discord login and back. With one, the
    /// file comes at once and leaves a record; a delete is queued at once and a second is refused.
    #[tokio::test]
    async fn the_file_and_the_delete_come_at_once() {
        let Some((st, mut s, _)) = crate::api::g3_handler_tests::setup(9_483_000_000).await else {
            return;
        };
        let r = page(State(st.clone()), Err(ApiError::Unauthorized))
            .await
            .unwrap();
        assert_eq!(r.headers()["location"], "/auth/login?next=/my-data");
        s.user_id = 9_484_000_000 + std::process::id() as i64;
        let clear = || async {
            for sql in [
                "DELETE FROM data_requests WHERE user_id = $1",
                "DELETE FROM scheduled_jobs WHERE kind = 'data_request' AND payload ->> 'by' = $1::text",
            ] {
                sqlx::query(sql).bind(s.user_id).execute(&st.db).await.unwrap();
            }
        };
        clear().await;
        let r = file(State(st.clone()), HeaderMap::new(), None, s.clone())
            .await
            .unwrap();
        assert!(r.headers()[header::CONTENT_DISPOSITION]
            .to_str()
            .unwrap()
            .starts_with("attachment"));
        let press = || delete(State(st.clone()), HeaderMap::new(), None, s.clone());
        assert!(press().await.is_ok());
        assert!(matches!(press().await, Err(ApiError::BadRequest(_))));
        let kinds: Vec<(String, String)> = sqlx::query_as(
            "SELECT kind, status FROM data_requests WHERE user_id = $1 ORDER BY kind",
        )
        .bind(s.user_id)
        .fetch_all(&st.db)
        .await
        .unwrap();
        assert_eq!(
            kinds,
            [
                ("delete".into(), "approved".into()),
                ("show".into(), "done".into())
            ]
        );
        let r = page(State(st.clone()), Ok(s.clone())).await.unwrap();
        let body = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        let body = String::from_utf8_lossy(&body);
        assert!(body.contains("Brim is deleting your data"), "{body}");
        assert!(!body.contains(r#"id="go""#) && !body.contains(r#"id="file""#));
        clear().await;
    }
}
