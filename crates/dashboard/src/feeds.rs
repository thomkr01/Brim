//! Feeds page: RSS/Atom and YouTube feeds a server follows. Anyone
//! with dashboard access may look; Owner, Extra Owners and Trusted Admins add, change, pause and
//! delete (choice P1), each change audited. The bot polls and posts (`bot/src/feeds.rs`); Send latest
//! and the check after a feed is turned on ask it through `feeds.asked`. The webhook token never reaches this page.
use crate::{
    access::Level,
    api::{self, Res},
    auth::Sess,
    embeds::discord,
    lockdown::audit,
    ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use brim_automod::feed::{self, Got, YouTube};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::OnceLock;

/// Feeds per server and per channel (choice L1).
pub const MAX_FEEDS: i64 = 10;
pub const MAX_PER_CHANNEL: i64 = 3;

/// Fetches at the same time from this page (each one is a request to a site staff named).
static FETCHES: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(feed::client)
}

pub fn routes() -> Router<AppState> {
    let g = "/api/guilds/{guild}/feeds";
    Router::new()
        .route(g, get(list).post(add))
        .route(&format!("{g}/{{id}}"), post(save))
        .route(&format!("{g}/{{id}}/state"), post(state))
        .route(&format!("{g}/{{id}}/ask"), post(ask))
        .route(&format!("{g}/{{id}}/message"), post(message))
        .route(&format!("{g}/{{id}}/delete"), post(delete))
        .route(&format!("{g}/{{id}}/secret"), post(secret))
        .route(&format!("{g}/gone/{{id}}/dismiss"), post(dismiss))
}

#[derive(sqlx::FromRow)]
struct FeedRow {
    id: i64,
    kind: String,
    target: String,
    channel_id: i64,
    ping_role: Option<i64>,
    name: Option<String>,
    picture: Option<String>,
    source_name: String,
    source_picture: Option<String>,
    send_as_bot: bool,
    message: Option<Value>,
    state: String,
    last_check: Option<f64>,
    last_post: Option<f64>,
    last_error: Option<String>,
    asked: Option<String>,
    events: Vec<String>,
    primed: bool,
    webhook: bool,
    routes: Value,
    main_only: bool,
}

/// GitHub and GitLab feeds: events come in, nothing is fetched.
fn hooked(kind: &str) -> bool {
    matches!(kind, "github" | "gitlab")
}

async fn rows(st: &AppState, guild: i64, id: Option<i64>) -> Result<Vec<Value>, ApiError> {
    let r: Vec<FeedRow> = sqlx::query_as(
        "select id, kind, target, channel_id, ping_role, name, picture, source_name, source_picture,
                send_as_bot, message, state, extract(epoch from last_check)::float8 as last_check,
                extract(epoch from last_post)::float8 as last_post, last_error,
                case when kind in ('github', 'gitlab') and secret is not null then null else asked end as asked,
                events, primed, routes, main_only,
                secret is not null as webhook
         from feeds where guild_id = $1 and ($2::bigint is null or id = $2) order by id",
    )
    .bind(guild)
    .bind(id)
    .fetch_all(&st.db)
    .await?;
    let base = crate::msghooks::base(st);
    // Refused webhook calls of the last 30 days. A paused feed's "off" is shown only while it is off.
    let refused: Vec<(i64, String, i32, f64)> = sqlx::query_as(
        "select r.feed_id, r.why, r.n, extract(epoch from r.last_at)::float8
         from feed_refused r join feeds f on f.id = r.feed_id
         where r.guild_id = $1 and r.n > 0 and r.last_at > now() - interval '30 days'
           and (r.why <> 'off' or f.state <> 'on')",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    Ok(r.into_iter()
        .map(|r| {
            // The secret is never listed: it is shown once, when it is made.
            let hook = (hooked(&r.kind) && r.webhook).then(|| format!("{base}/hooks/feed/{}", r.id));
            let entry = (!hooked(&r.kind)).then(|| format!("feed.{}", r.kind));
            let refused = refused.iter().find(|x| x.0 == r.id).map(|x| json!({"why": x.1, "n": x.2, "last": x.3 as i64}));
            json!({
                "refused": refused,
                "id": r.id, "kind": r.kind, "target": r.target, "channel": r.channel_id.to_string(),
                "ping_role": r.ping_role.map(|p| p.to_string()), "name": r.name, "picture": r.picture,
                "source_name": r.source_name, "source_picture": r.source_picture,
                "send_as_bot": r.send_as_bot, "message": r.message, "state": r.state,
                "last_check": r.last_check.map(|t| t as i64), "last_post": r.last_post.map(|t| t as i64),
                "last_error": r.last_error, "asked": r.asked, "entry": entry,
                "events": r.events, "routes": r.routes, "main_only": r.main_only, "connected": r.primed, "hook_url": hook, "webhook": r.webhook,
            })
        })
        .collect())
}

async fn list(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    // Admin like the page: a private feed address can hold a key.
    api::require(&st, &s, guild, Level::Admin, false).await?;
    // Calls to feeds that were deleted: the webhook is still set at GitHub or GitLab.
    let gone: Vec<(i64, String, String, i32, f64)> = sqlx::query_as(
        "select feed_id, kind, label, n, extract(epoch from last_at)::float8 from feed_refused
         where guild_id = $1 and gone and n > 0 and last_at > now() - interval '30 days'
         order by last_at desc limit 20",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    let gone: Vec<Value> = gone
        .into_iter()
        .map(|g| json!({"id": g.0, "kind": g.1, "label": g.2, "n": g.3, "last": g.4 as i64}))
        .collect();
    Ok(Json(json!({
        "gone": gone,
        "feeds": rows(&st, guild, None).await?,
        "max": MAX_FEEDS, "per_channel": MAX_PER_CHANNEL,
    })))
}

fn bad(s: impl Into<String>) -> ApiError {
    ApiError::BadRequest(s.into())
}

fn id_of(v: &Option<String>) -> Result<Option<i64>, ApiError> {
    v.as_deref()
        .filter(|s| !s.is_empty())
        .map(|s| {
            s.parse::<i64>()
                .map_err(|_| bad("that is not a Discord id"))
        })
        .transpose()
}

/// A text channel or announcement channel of this server that Brim may post in (the one "may Brim
/// post here" rule). Feeds, forms, giveaways and reaction roles post there, never in a thread.
pub(crate) async fn check_channel(st: &AppState, guild: i64, channel: i64) -> Result<(), ApiError> {
    let ch = discord(st, Method::GET, &format!("/channels/{channel}"), None)
        .await?
        .unwrap_or_default();
    crate::embeds::may_post(st, guild, &ch, false, true).await
}

/// A role of this server to ping, not @everyone.
pub(crate) async fn check_role(
    st: &AppState,
    guild: i64,
    role: Option<i64>,
) -> Result<(), ApiError> {
    let Some(role) = role else { return Ok(()) };
    if role == guild {
        return Err(bad("@everyone cannot be the ping role"));
    }
    if st
        .discord
        .role_name(guild, &role.to_string())
        .await?
        .is_none()
    {
        return Err(bad("that role is not in this server"));
    }
    Ok(())
}

/// The owner's own webhook name and picture, cleaned: (name, picture), each None for the source's.
fn check_look(
    st: &AppState,
    name: &Option<String>,
    picture: &Option<String>,
) -> Result<(Option<String>, Option<String>), ApiError> {
    let name = name.as_deref().map(str::trim).filter(|n| !n.is_empty());
    let picture = picture.as_deref().map(str::trim).filter(|p| !p.is_empty());
    let v = crate::msghooks::clean(
        &json!({"name": name.unwrap_or("Feed"), "avatar": picture}),
        crate::msghooks::base(st),
    )
    .map_err(ApiError::BadRequest)?;
    Ok((
        name.map(String::from),
        v["avatar"].as_str().map(String::from),
    ))
}

/// Room for one more feed in the server and in `channel` (`except`: the feed being moved).
async fn check_room(
    st: &AppState,
    guild: i64,
    channel: i64,
    except: Option<i64>,
) -> Result<(), ApiError> {
    let (all, here): (i64, i64) = sqlx::query_as(
        "select count(*), count(*) filter (where channel_id = $2) from feeds
         where guild_id = $1 and id is distinct from $3",
    )
    .bind(guild)
    .bind(channel)
    .bind(except)
    .fetch_one(&st.db)
    .await?;
    if except.is_none() && all >= MAX_FEEDS {
        return Err(bad(format!(
            "this server already has {MAX_FEEDS} feeds: delete one first"
        )));
    }
    if here >= MAX_PER_CHANNEL {
        return Err(bad(format!(
            "that channel already has {MAX_PER_CHANNEL} feeds: pick another channel"
        )));
    }
    Ok(())
}

/// What the owner typed, checked and read once: (target, source name, source picture).
async fn read_source(
    kind: &str,
    input: &str,
) -> Result<(String, String, Option<String>), ApiError> {
    let _slot = FETCHES.acquire().await.map_err(anyhow::Error::from)?;
    let c = client();
    let (target, url, mut name, picture) = match kind {
        "rss" => {
            let u = feed::check_url(input).map_err(ApiError::BadRequest)?;
            (u.to_string(), u.to_string(), String::new(), None)
        }
        "youtube" => {
            let (id, name, pic) = match feed::youtube_input(input).map_err(ApiError::BadRequest)? {
                YouTube::Id(id) => (id, String::new(), None),
                YouTube::Page(p) => feed::youtube_page(c, &p)
                    .await
                    .map_err(ApiError::BadRequest)?,
            };
            (id.clone(), feed::youtube_feed(&id), name, pic)
        }
        _ => return Err(bad("pick RSS, YouTube, GitHub or GitLab")),
    };
    // A website's own address works too: Brim reads the feed the page names.
    let got = if kind == "rss" {
        feed::find(c, &url).await.map(|(a, f)| (a, Got::Feed(f)))
    } else {
        feed::fetch(c, &url, None, None).await.map(|g| (target, g))
    };
    let (target, f) = match got {
        Ok((a, Got::Feed(f))) => (a, f),
        Ok((_, Got::Same)) => return Err(bad("the site did not send the feed")),
        Err(e) if kind == "youtube" && e.contains("404") => {
            return Err(bad("YouTube has no channel with that id"))
        }
        Err(e) => return Err(bad(format!("Brim could not read that feed: {e}"))),
    };
    if !f.title.is_empty() {
        name = f.title;
    }
    Ok((target, name, f.picture.or(picture)))
}

#[derive(Deserialize)]
struct Add {
    kind: String,
    target: String,
    channel: String,
    #[serde(default)]
    ping_role: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    picture: Option<String>,
    #[serde(default)]
    send_as_bot: bool,
    /// GitHub and GitLab: the event types that post; none given = the defaults.
    #[serde(default)]
    events: Option<Vec<String>>,
    /// GitHub and GitLab webhook: event type -> channel, for the types that post elsewhere.
    #[serde(default)]
    routes: Option<std::collections::BTreeMap<String, String>>,
    /// Webhook feeds: post a push only when it goes to the default branch; left out = on.
    #[serde(default)]
    main_only: Option<bool>,
    /// GitHub: through a webhook (the repository's admin sets it up). False: Brim follows the
    /// public repository itself (`feedfollow`).
    #[serde(default)]
    webhook: bool,
}

/// The event types a GitHub or GitLab feed posts, checked.
fn check_events(events: &Option<Vec<String>>) -> Result<Vec<String>, ApiError> {
    use crate::feedhooks::{DEFAULT_ON, TOGGLES};
    let Some(list) = events else {
        return Ok(DEFAULT_ON.iter().map(|e| e.to_string()).collect());
    };
    let mut out: Vec<String> = Vec::new();
    for e in list {
        if !TOGGLES.iter().any(|t| t.0 == e) {
            return Err(bad("that is not an event type Brim posts"));
        }
        if !out.contains(e) {
            out.push(e.clone());
        }
    }
    Ok(out)
}

/// The channel of each event type that has its own (`routes`), checked like the feed's channel.
/// An empty channel means the feed's channel and is not kept. Only webhook feeds have routes.
async fn check_routes(
    st: &AppState,
    guild: i64,
    routes: &Option<std::collections::BTreeMap<String, String>>,
    had: &Value,
) -> Result<Value, ApiError> {
    use crate::feedhooks::TOGGLES;
    let mut out = serde_json::Map::new();
    for (event, channel) in routes.iter().flatten().filter(|(_, c)| !c.is_empty()) {
        if !TOGGLES.iter().any(|t| t.0 == event) {
            return Err(bad("that is not an event type Brim posts"));
        }
        let id: i64 = channel.parse().map_err(|_| bad("pick a channel"))?;
        // A route that did not change stays, even when its channel is gone now: the Overview names
        // it and its Fix removes it, and no other save may fail because of it.
        if had[event].as_str() != Some(&id.to_string()) {
            check_channel(st, guild, id).await?;
        }
        out.insert(event.clone(), json!(id.to_string()));
    }
    Ok(Value::Object(out))
}

/// "group/project" from a GitLab project link (also self-hosted); `None` for anything else.
fn gitlab_path(link: &str) -> Option<String> {
    let u = reqwest::Url::parse(link.trim()).ok()?;
    let path = u.path().split("/-/").next()?.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    (path.contains('/') && path.len() <= 100).then(|| path.to_string())
}

/// Adds a feed. The first check only remembers the items already there, so nothing old is posted.
async fn add(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Add>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    let channel: i64 = b.channel.parse().map_err(|_| bad("pick a channel"))?;
    let role = id_of(&b.ping_role)?;
    let (name, picture) = check_look(&st, &b.name, &b.picture)?;
    if let Some(n) = &name {
        crate::msghooks::not_staff_name(&st, guild, n).await?;
    }
    check_room(&st, guild, channel, None).await?;
    check_channel(&st, guild, channel).await?;
    check_role(&st, guild, role).await?;
    let events = check_events(&b.events)?;
    let routes = if b.webhook || b.kind == "gitlab" {
        check_routes(&st, guild, &b.routes, &json!({})).await?
    } else {
        json!({})
    };
    // A webhook: nothing to read; the repository's name comes with its first event. A followed
    // GitHub repository is read once here, so a wrong name is said now.
    let (target, source_name, source_picture, secret) = match b.kind.as_str() {
        "github" if !b.webhook => {
            let repo = crate::feedfollow::repo_of(&b.target).ok_or_else(|| {
                bad("paste the link of a GitHub repository, like https://github.com/owner/name")
            })?;
            let (repo, picture) = crate::feedfollow::check_repo(&repo)
                .await
                .map_err(ApiError::BadRequest)?;
            (
                repo.clone(),
                repo,
                Some(picture).filter(|p| p.starts_with("https://")),
                None,
            )
        }
        // The pasted link, if any, names the repository at once; else its first event does.
        "github" => (
            String::new(),
            crate::feedfollow::repo_of(&b.target).unwrap_or_else(|| "GitHub".into()),
            None,
            Some(crate::feedhooks::new_secret()),
        ),
        "gitlab" => (
            String::new(),
            gitlab_path(&b.target).unwrap_or_else(|| "GitLab".into()),
            None,
            Some(crate::feedhooks::new_secret()),
        ),
        _ => {
            let (t, n, p) = read_source(&b.kind, &b.target).await?;
            (t, n, p, None)
        }
    };
    let mut tx = st.db.begin().await?;
    // One add at a time per server, so two at once cannot pass the limit together.
    sqlx::query("select pg_advisory_xact_lock(hashtext('feeds'), $1::int)")
        .bind((guild % i64::from(i32::MAX)) as i32)
        .execute(&mut *tx)
        .await?;
    if secret.is_none() {
        not_twice(&mut tx, guild, channel, &b.kind, &target, 0).await?;
    }
    let (all, here): (i64, i64) = sqlx::query_as(
        "select count(*), count(*) filter (where channel_id = $2) from feeds where guild_id = $1",
    )
    .bind(guild)
    .bind(channel)
    .fetch_one(&mut *tx)
    .await?;
    if all >= MAX_FEEDS || here >= MAX_PER_CHANNEL {
        return Err(bad("the feed limit was reached meanwhile: reload the page"));
    }
    // The id first: the secret is sealed for this one row.
    let id: i64 = sqlx::query_scalar("select nextval(pg_get_serial_sequence('feeds', 'id'))")
        .fetch_one(&mut *tx)
        .await?;
    let sealed = secret
        .as_deref()
        .map(|p| crate::feedhooks::seal_secret(&st, id, p));
    sqlx::query(
        "insert into feeds (id, guild_id, channel_id, kind, target, ping_role, name, picture, source_name,
                            source_picture, send_as_bot, created_by, secret, events, routes, main_only)
         values ($14, $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $15, $16)",
    )
    .bind(guild)
    .bind(channel)
    .bind(&b.kind)
    .bind(&target)
    .bind(role)
    .bind(&name)
    .bind(&picture)
    .bind(&source_name)
    .bind(&source_picture)
    .bind(b.send_as_bot)
    .bind(s.user_id)
    .bind(&sealed)
    .bind(&events)
    .bind(id)
    .bind(&routes)
    .bind(b.main_only.unwrap_or(true))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    let what = if source_name.is_empty() {
        target.clone()
    } else {
        source_name.clone()
    };
    audit(
        &st,
        &s,
        guild,
        format!("added the feed “{what}” in <#{channel}>"),
    )
    .await?;
    let mut row = json!(rows(&st, guild, Some(id)).await?.pop());
    // The only time the secret is shown, with [`secret`] (a new one).
    if let Some(secret) = secret {
        row["secret"] = secret.into();
    }
    Ok(Json(row))
}

/// The feed's name for the audit line, or 404.
async fn label(st: &AppState, guild: i64, id: i64) -> Result<String, ApiError> {
    let r: Option<(Option<String>, String, String)> = sqlx::query_as(
        "select name, source_name, target from feeds where id = $1 and guild_id = $2",
    )
    .bind(id)
    .bind(guild)
    .fetch_optional(&st.db)
    .await?;
    let (name, source, target) = r.ok_or(ApiError::NotFound)?;
    Ok(name
        .filter(|n| !n.is_empty())
        .or(Some(source).filter(|n| !n.is_empty()))
        .unwrap_or(target))
}

/// Refuses a source that another feed than `but` posts to `channel` already. Webhook feeds are
/// not asked: each has an address of its own.
async fn not_twice(
    db: &mut sqlx::PgConnection,
    guild: i64,
    channel: i64,
    kind: &str,
    target: &str,
    but: i64,
) -> Result<(), ApiError> {
    let twice: bool = sqlx::query_scalar(
        "select exists(select 1 from feeds where guild_id = $1 and channel_id = $2 and kind = $3 and target = $4 and id <> $5)",
    )
    .bind(guild)
    .bind(channel)
    .bind(kind)
    .bind(target)
    .bind(but)
    .fetch_one(db)
    .await?;
    match twice {
        true => Err(bad("that channel already follows this feed")),
        false => Ok(()),
    }
}

#[derive(Deserialize)]
struct Save {
    channel: String,
    #[serde(default)]
    ping_role: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    picture: Option<String>,
    #[serde(default)]
    send_as_bot: bool,
    #[serde(default)]
    events: Option<Vec<String>>,
    /// Webhook feeds: event type -> channel; left out = unchanged.
    #[serde(default)]
    routes: Option<std::collections::BTreeMap<String, String>>,
    /// Webhook feeds: post a push only when it goes to the default branch; left out = unchanged.
    #[serde(default)]
    main_only: Option<bool>,
}

/// Changes where and how a feed posts.
async fn save(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
    Json(b): Json<Save>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    let what = label(&st, guild, id).await?;
    let channel: i64 = b.channel.parse().map_err(|_| bad("pick a channel"))?;
    let role = id_of(&b.ping_role)?;
    let (name, picture) = check_look(&st, &b.name, &b.picture)?;
    if let Some(n) = &name {
        crate::msghooks::not_staff_name(&st, guild, n).await?;
    }
    let (old, kind, target, had, had_routes, webhook): (i64, String, String, Vec<String>, Value, bool) = sqlx::query_as(
        "select channel_id, kind, target, events, routes, secret is not null from feeds where id = $1 and guild_id = $2",
    )
    .bind(id)
    .bind(guild)
    .fetch_one(&st.db)
    .await?;
    // Only GitHub and GitLab feeds have event types; left out = unchanged.
    let events = match (&b.events, hooked(&kind)) {
        (Some(_), true) => check_events(&b.events)?,
        _ => had,
    };
    // Only a webhook feed has routes; a followed repository, RSS and YouTube keep none.
    let routes = match (&b.routes, hooked(&kind) && webhook) {
        (Some(_), true) => check_routes(&st, guild, &b.routes, &had_routes).await?,
        _ => had_routes,
    };
    check_role(&st, guild, role).await?;
    let mut tx = st.db.begin().await?;
    if old != channel {
        check_channel(&st, guild, channel).await?;
        // The same lock as add, so two changes at once cannot pass the channel limit together.
        sqlx::query("select pg_advisory_xact_lock(hashtext('feeds'), $1::int)")
            .bind((guild % i64::from(i32::MAX)) as i32)
            .execute(&mut *tx)
            .await?;
        if !webhook {
            not_twice(&mut tx, guild, channel, &kind, &target, id).await?;
        }
        check_room(&st, guild, channel, Some(id)).await?;
    }
    // A broken feed whose channel was changed is tried again.
    sqlx::query(
        "update feeds set channel_id = $3, ping_role = $4, name = $5, picture = $6, send_as_bot = $7,
                events = $8, routes = $9, route_errors = '{}',
                main_only = case when $10::bool is null then main_only else $10 end,
                state = case when state = 'broken' and channel_id <> $3 then 'on' else state end,
                fails = case when channel_id <> $3 then 0 else fails end
         where id = $1 and guild_id = $2",
    )
    .bind(id)
    .bind(guild)
    .bind(channel)
    .bind(role)
    .bind(&name)
    .bind(&picture)
    .bind(b.send_as_bot)
    .bind(&events)
    .bind(&routes)
    .bind(b.main_only.filter(|_| hooked(&kind) && webhook))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    audit(&st, &s, guild, format!("changed the feed “{what}”")).await?;
    if old != channel {
        crate::msghooks::forget_unused(&st, guild).await?;
    }
    Ok(Json(json!(rows(&st, guild, Some(id)).await?.pop())))
}

#[derive(Deserialize)]
struct State_ {
    on: bool,
}

/// Pause or resume. Resuming a broken feed checks it again.
async fn state(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
    Json(b): Json<State_>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    let what = label(&st, guild, id).await?;
    sqlx::query(
        "update feeds set state = $3, fails = 0,
                asked = case when $3 = 'on' and (kind not in ('github', 'gitlab') or secret is null) then 'check' when asked = 'check' then null else asked end
         where id = $1 and guild_id = $2",
    )
    .bind(id)
    .bind(guild)
    .bind(if b.on { "on" } else { "paused" })
    .execute(&st.db)
    .await?;
    let did = if b.on { "resumed" } else { "paused" };
    audit(&st, &s, guild, format!("{did} the feed “{what}”")).await?;
    Ok(Json(json!(rows(&st, guild, Some(id)).await?.pop())))
}

#[derive(Deserialize)]
struct Ask {
    what: String,
}

/// The feed's state for `ask`. `asked` is null when nothing is waiting, so it needs `coalesce`.
async fn ask_row(
    db: &sqlx::PgPool,
    guild: i64,
    id: i64,
) -> Result<(bool, String, bool, bool), sqlx::Error> {
    sqlx::query_as("select state = 'paused', kind, secret is not null, coalesce(asked = 'test', false) from feeds where id = $1 and guild_id = $2")
        .bind(id)
        .bind(guild)
        .fetch_one(db)
        .await
}

/// Send latest (the newest item, now; a good one also turns a stopped feed on again) or a check.
async fn ask(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
    Json(b): Json<Ask>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    let what = label(&st, guild, id).await?;
    let (paused, kind, webhook, waiting) = ask_row(&st.db, guild, id).await?;
    if paused && b.what == "check" {
        return Err(bad("the feed is paused: turn it on to check it"));
    }
    // One Send latest at a time per feed, so it cannot flood a channel.
    if waiting && b.what == "test" {
        return Err(bad(
            "Brim is still sending this feed's latest item: wait 30 seconds",
        ));
    }
    // A followed repository posts only while on (its posts go through the event queue).
    if paused && b.what == "test" && hooked(&kind) {
        return Err(bad(
            "the feed is paused: turn it on to send its latest event",
        ));
    }
    // A webhook sends its events: nothing to check or fetch. A check only takes a stopped feed
    // back. A followed repository is read like an RSS feed.
    let sql = match (b.what.as_str(), hooked(&kind) && webhook) {
        // A GitHub webhook feed's repository is read like a followed one (`feedfollow`).
        ("test", true) if kind == "github" => "update feeds set asked = 'test' where id = $1 and guild_id = $2",
        ("test", true) => return Err(bad("GitLab sends this feed's events as they happen, so Brim cannot fetch the latest one. To test it, open the webhook in GitLab's settings and click Test.")),
        ("check", true) => "update feeds set fails = 0, last_error = null, state = case when state = 'broken' then 'on' else state end where id = $1 and guild_id = $2",
        _ => match b.what.as_str() {
        "check" => "update feeds set asked = 'check', fails = 0, state = case when state = 'broken' then 'on' else state end where id = $1 and guild_id = $2",
        "test" => "update feeds set asked = 'test' where id = $1 and guild_id = $2",
        _ => return Err(bad("ask for check or test")),
        },
    };
    sqlx::query(sql)
        .bind(id)
        .bind(guild)
        .execute(&st.db)
        .await?;
    let did = if b.what == "test" {
        "asked for the latest item of"
    } else {
        "asked for a check of"
    };
    audit(&st, &s, guild, format!("{did} the feed “{what}”")).await?;
    Ok(Json(json!(rows(&st, guild, Some(id)).await?.pop())))
}

#[derive(Deserialize)]
struct Message {
    message: Value,
    /// GitHub and GitLab feeds: the event whose entry this is (`push`, `issues` ...).
    #[serde(default)]
    event: Option<String>,
}

/// The feed's own edited version of its entry; null goes back to the server's version.
async fn message(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
    Json(b): Json<Message>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    let what = label(&st, guild, id).await?;
    let (kind, mut all): (String, Option<Value>) =
        sqlx::query_as("select kind, message from feeds where id = $1 and guild_id = $2")
            .bind(id)
            .bind(guild)
            .fetch_one(&st.db)
            .await?;
    // GitHub and GitLab feeds keep one edited version per event: {"push": {...}, ...}.
    let event = if hooked(&kind) {
        let e = b.event.as_deref().unwrap_or("");
        if !brim_logging::botmsg::GITHUB_EVENTS.iter().any(|g| g.0 == e) {
            return Err(bad("pick the event whose message this is"));
        }
        Some(e)
    } else {
        None
    };
    // Blank means default: an emptied message is no message of the feed's own.
    let m = if b.message.is_null() || crate::botmsgs::blank(&b.message) {
        Value::Null
    } else {
        let key = match event {
            Some(e) => format!("feed.github.{e}"),
            None => format!("feed.{kind}"),
        };
        if let Some(why) = crate::botmsgs::problem(&key, &b.message) {
            return Err(ApiError::BadRequest(why));
        }
        json!({"content": b.message["content"].as_str().unwrap_or(""), "embeds": b.message["embeds"].as_array().cloned().unwrap_or_default()})
    };
    let is_null = m.is_null();
    let m = match event {
        Some(e) => {
            let mut map = all
                .take()
                .filter(Value::is_object)
                .unwrap_or_else(|| json!({}));
            let o = map.as_object_mut().expect("an object");
            if is_null {
                o.remove(e);
            } else {
                o.insert(e.into(), m);
            }
            Some(map)
                .filter(|m| m.as_object().is_some_and(|o| !o.is_empty()))
                .unwrap_or(Value::Null)
        }
        None => m,
    };
    sqlx::query("update feeds set message = $3 where id = $1 and guild_id = $2")
        .bind(id)
        .bind(guild)
        .bind(&m)
        .execute(&st.db)
        .await?;
    let did = if is_null {
        "reverted the message of"
    } else {
        "changed the message of"
    };
    audit(&st, &s, guild, format!("{did} the feed “{what}”")).await?;
    Ok(Json(json!(rows(&st, guild, Some(id)).await?.pop())))
}

/// A new secret for a GitHub or GitLab feed. The old one stops working at once; the new one is
/// shown this once.
async fn secret(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    let what = label(&st, guild, id).await?;
    let new = crate::feedhooks::new_secret();
    let done = sqlx::query(
        "update feeds set secret = $3 where id = $1 and guild_id = $2 and kind in ('github', 'gitlab') and secret is not null",
    )
    .bind(id)
    .bind(guild)
    .bind(crate::feedhooks::seal_secret(&st, id, &new))
    .execute(&st.db)
    .await?;
    sqlx::query("update feed_refused set n = 0 where feed_id = $1 and guild_id = $2")
        .bind(id)
        .bind(guild)
        .execute(&st.db)
        .await?;
    if done.rows_affected() == 0 {
        return Err(bad("only GitHub and GitLab feeds have a secret"));
    }
    audit(
        &st,
        &s,
        guild,
        format!("made a new secret for the feed “{what}”"),
    )
    .await?;
    let mut row = json!(rows(&st, guild, Some(id)).await?.pop());
    row["secret"] = new.into();
    Ok(Json(row))
}

/// Hides the warning about a deleted feed's webhook. A new refused call shows it again.
async fn dismiss(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    sqlx::query("update feed_refused set n = 0 where feed_id = $1 and guild_id = $2 and gone")
        .bind(id)
        .bind(guild)
        .execute(&st.db)
        .await?;
    Ok(Json(json!({})))
}

async fn delete(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    let what = label(&st, guild, id).await?;
    // A webhook feed leaves a row, so calls that still come from GitHub or GitLab can be shown to
    // this server (the id is the only link, and ids are never used again). Old rows go.
    let mut tx = st.db.begin().await?;
    sqlx::query(
        "insert into feed_refused (feed_id, guild_id, kind, label, gone)
         select id, guild_id, kind, left($3, 80), true from feeds
         where id = $1 and guild_id = $2 and kind in ('github', 'gitlab') and secret is not null
         on conflict (feed_id) do update set gone = true, label = excluded.label, n = 0",
    )
    .bind(id)
    .bind(guild)
    .bind(&what)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "delete from feed_refused where coalesce(last_at, made_at) < now() - interval '90 days'",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::query("delete from feeds where id = $1 and guild_id = $2")
        .bind(id)
        .bind(guild)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    audit(&st, &s, guild, format!("deleted the feed “{what}”")).await?;
    // Its webhook goes too when nothing else in that channel uses it.
    crate::msghooks::forget_unused(&st, guild).await?;
    Ok(Json(json!({})))
}

/// Overview: one warning per broken feed, with the cause (a missing Manage Webhooks among them).
/// The Overview Fix of a stopped feed: the check of the Webhooks page, which turns it on again
/// when it works (W6).
pub(crate) const AGAIN: &str = "feed_again";

pub(crate) async fn try_again(st: &AppState, s: &Sess, guild: i64, feed: Option<&str>) -> Res {
    let id: i64 = feed
        .and_then(|f| f.parse().ok())
        .ok_or_else(|| bad("Reload the page and try again."))?;
    let what = label(st, guild, id).await?;
    sqlx::query(
        "update feeds set asked = case when kind in ('github', 'gitlab') and secret is not null then asked else 'check' end,
                fails = 0, last_error = null, state = 'on'
         where id = $1 and guild_id = $2 and state = 'broken'",
    )
    .bind(id)
    .bind(guild)
    .execute(&st.db)
    .await?;
    audit(
        st,
        s,
        guild,
        format!("asked for a check of the feed “{what}” from the security score"),
    )
    .await?;
    Ok(Json(json!({"ok": true})))
}

pub(crate) async fn overview_check(
    st: &AppState,
    guild: i64,
    config: &Value,
    chans: &[brim_antinuke::ChannelImg],
) -> Result<Vec<brim_antinuke::security::Check>, ApiError> {
    use brim_antinuke::security::{steps, Check, Severity};
    let rows: Vec<(i64, String, i64, Option<String>)> = sqlx::query_as(
        "select id, coalesce(nullif(name, ''), nullif(source_name, ''), target), channel_id, last_error
         from feeds where guild_id = $1 and state = 'broken' order by id",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    let mut out: Vec<brim_antinuke::security::Check> = rows
        .into_iter()
        .map(|(id, name, channel, why)| {
            let at = chans
                .iter()
                .find(|c| c.id as i64 == channel)
                .map_or("a deleted channel".to_string(), |c| format!("#{}", c.name));
            let why = why.unwrap_or_else(|| "it failed 5 checks in a row".into());
            Check {
                id: format!("feed_broken_{id}"),
                severity: Severity::Warn,
                title: "Feed stopped",
                detail: format!(
                    "The feed “{name}” in {at} stopped: {why}. Fix that, then try again."
                ),
                fix: Some(brim_antinuke::security::Fix {
                    label: "Try again",
                    role_id: None,
                    channel_id: Some(id.to_string()),
                    setting: Some(AGAIN),
                    move_under_bot: false,
                }),
                steps: steps("feed_broken"),
            }
        })
        .collect();
    // Event types posted in their own channel, where that channel is gone or Brim may not post in
    // it now: the bot posts those events in the feed's channel, and this row says so.
    let routed: Vec<(i64, String, Value, Value)> = sqlx::query_as(
        "select id, coalesce(nullif(name, ''), nullif(source_name, ''), target), routes, route_errors
         from feeds where guild_id = $1 and routes <> '{}'::jsonb and secret is not null order by id",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    for (id, name, routes, errors) in routed {
        let dead = dead_routes(st, guild, config, chans, &routes, &errors).await?;
        if dead.is_empty() {
            continue;
        }
        let list: Vec<String> = dead
            .iter()
            .map(|(e, _, why)| format!("{} ({why})", event_label(e)))
            .collect();
        out.push(brim_antinuke::security::Check {
            id: format!("feed_routes_{id}"),
            severity: brim_antinuke::security::Severity::Warn,
            title: "Feed event channel not usable",
            detail: format!(
                "The feed “{name}” posts these events in their own channel: {}. They post in the feed's channel instead.",
                list.join(", ")
            ),
            fix: Some(brim_antinuke::security::Fix {
                label: "Use the feed's channel",
                role_id: None,
                channel_id: Some(id.to_string()),
                setting: Some(ROUTES_FIX),
                move_under_bot: false,
            }),
            steps: steps("feed_routes"),
        });
    }
    Ok(out)
}

/// The Overview Fix of a feed's event channels that do not work: those events use the feed's
/// channel (the same fallback the bot uses), so the feed's rule and the Fix never disagree.
pub(crate) const ROUTES_FIX: &str = "feed_routes";

/// The routes of one feed that post nowhere now: (event type, channel id, why).
async fn dead_routes(
    st: &AppState,
    guild: i64,
    config: &Value,
    chans: &[brim_antinuke::ChannelImg],
    routes: &Value,
    errors: &Value,
) -> Result<Vec<(String, i64, String)>, ApiError> {
    let mut dead = Vec::new();
    for (event, c) in routes.as_object().into_iter().flatten() {
        let Some(id) = c.as_str().and_then(|c| c.parse::<i64>().ok()) else {
            continue;
        };
        // The bot saw this channel refuse a post (a missing permission, for example).
        let seen = errors[c.as_str().unwrap_or_default()]
            .as_str()
            .map(str::to_string);
        let why = match chans.iter().find(|x| x.id as i64 == id) {
            None => Some("the channel was deleted".to_string()),
            Some(ch) => {
                let up: Vec<i64> = ch.parent.into_iter().map(|p| p as i64).collect();
                let at = brim_core::post_here::Channel {
                    id,
                    kind: Some(u64::from(ch.kind)),
                    up: &up,
                };
                brim_core::post_here::refusal(&st.db, guild, config, &at, false)
                    .await?
                    .or(seen)
            }
        };
        if let Some(why) = why {
            dead.push((event.clone(), id, why));
        }
    }
    dead.sort();
    Ok(dead)
}

fn event_label(event: &str) -> &str {
    crate::feedhooks::TOGGLES
        .iter()
        .find(|t| t.0 == event)
        .map_or(event, |t| t.1)
}

pub(crate) async fn routes_fix(
    st: &AppState,
    s: &Sess,
    guild: i64,
    config: &Value,
    chans: &[brim_antinuke::ChannelImg],
    feed: Option<&str>,
) -> Res {
    let id: i64 = feed
        .and_then(|f| f.parse().ok())
        .ok_or_else(|| bad("Reload the page and try again."))?;
    let what = label(st, guild, id).await?;
    let (routes, errors): (Value, Value) =
        sqlx::query_as("select routes, route_errors from feeds where id = $1 and guild_id = $2")
            .bind(id)
            .bind(guild)
            .fetch_one(&st.db)
            .await?;
    let dead = dead_routes(st, guild, config, chans, &routes, &errors).await?;
    if dead.is_empty() {
        return Err(bad(
            "every event channel of this feed works now: reload the page",
        ));
    }
    let names: Vec<String> = dead.iter().map(|d| d.0.clone()).collect();
    // The routes read above may have changed meanwhile: only a route still on a dead channel goes.
    let mut changed = 0;
    for (event, channel, _) in &dead {
        changed += sqlx::query(
            "update feeds set routes = routes - $3, route_errors = route_errors - $4
             where id = $1 and guild_id = $2 and routes->>$3 = $4",
        )
        .bind(id)
        .bind(guild)
        .bind(event)
        .bind(channel.to_string())
        .execute(&st.db)
        .await?
        .rows_affected();
    }
    if changed == 0 {
        return Err(bad("the event channels changed meanwhile: reload the page"));
    }
    audit(
        st,
        s,
        guild,
        format!(
            "set the feed “{what}” to post {} in the feed's channel, from the security score",
            names
                .iter()
                .map(|e| event_label(e).to_lowercase())
                .collect::<Vec<_>>()
                .join(", ")
        ),
    )
    .await?;
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_gitlab_link_names_its_project() {
        use super::gitlab_path;
        assert_eq!(
            gitlab_path("https://gitlab.com/group/app").as_deref(),
            Some("group/app")
        );
        assert_eq!(
            gitlab_path("https://git.example/a/b/c.git/").as_deref(),
            Some("a/b/c")
        );
        assert_eq!(
            gitlab_path("https://gitlab.com/group/app/-/issues").as_deref(),
            Some("group/app")
        );
        assert_eq!(gitlab_path("https://gitlab.com/group"), None);
        assert_eq!(gitlab_path(""), None);
    }

    /// An event channel that is gone is dead; a good one is not.
    #[tokio::test]
    async fn a_route_to_a_deleted_channel_is_dead() {
        let Some((st, _, g)) = crate::api::g3_handler_tests::setup(9_498_300_000).await else {
            return;
        };
        let news = || brim_antinuke::ChannelImg {
            id: 10,
            name: "news".into(),
            kind: 0,
            parent: None,
            position: 0,
            topic: None,
            nsfw: false,
            overwrites: vec![],
            more: Default::default(),
        };
        let routes = serde_json::json!({"release": "10", "issues": "11"});
        let none = serde_json::json!({});
        let dead = super::dead_routes(&st, g, &none, &[news()], &routes, &none)
            .await
            .unwrap();
        assert_eq!(dead.len(), 1);
        assert_eq!((dead[0].0.as_str(), dead[0].1), ("issues", 11));
        // A channel the bot saw refuse a post is dead too, with the bot's reason.
        let seen = serde_json::json!({"10": "Brim may not post in that channel"});
        let dead = super::dead_routes(&st, g, &none, &[news()], &routes, &seen)
            .await
            .unwrap();
        assert_eq!(dead.len(), 2);
        assert_eq!(
            (dead[1].0.as_str(), dead[1].2.as_str()),
            ("release", "Brim may not post in that channel")
        );
    }

    /// Send latest on a feed with nothing waiting: `asked` is null and must not fail the read.
    #[tokio::test]
    async fn ask_reads_a_feed_with_nothing_waiting() {
        let Some((st, _, g)) = crate::api::g3_handler_tests::setup(9_498_000_000).await else {
            return;
        };
        let (id,): (i64,) = sqlx::query_as("insert into feeds (guild_id, channel_id, kind, target, created_by, state) values ($1, 1, 'rss', 'https://a.example/f', 7, 'on') returning id")
            .bind(g)
            .fetch_one(&st.db)
            .await
            .unwrap();
        let row = super::ask_row(&st.db, g, id).await.unwrap();
        assert_eq!(row, (false, "rss".to_string(), false, false));
        sqlx::query("update feeds set asked = 'test' where id = $1")
            .bind(id)
            .execute(&st.db)
            .await
            .unwrap();
        assert!(super::ask_row(&st.db, g, id).await.unwrap().3);
        sqlx::query("delete from feeds where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
    }

    /// An edit cannot move a feed into a channel that follows the same source already.
    #[tokio::test]
    async fn an_edit_cannot_make_a_channel_follow_a_source_twice() {
        use axum::{
            extract::{Path, State},
            Json,
        };
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_495_200_000).await else {
            return;
        };
        let channel = serde_json::json!({"id": "2", "guild_id": g.to_string(), "type": 0});
        let mock = axum::Router::new().route(
            "/channels/2",
            axum::routing::get(move || async move { Json(channel) }),
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, mock).await });
        let mut ids = vec![];
        for ch in [1i64, 2] {
            let id: i64 = sqlx::query_scalar("insert into feeds (guild_id, channel_id, kind, target, created_by) values ($1, $2, 'rss', 'https://a.example/f', 7) returning id")
                .bind(g)
                .bind(ch)
                .fetch_one(&st.db)
                .await
                .unwrap();
            ids.push(id);
        }
        let to = serde_json::from_value(serde_json::json!({"channel": "2"})).unwrap();
        let r = super::save(State(st.clone()), s, Path((g, ids[0])), Json(to)).await;
        let said = format!("{r:?}");
        assert!(said.contains("already follows this feed"), "{said}");
        brim_core::db::purge_guild(&st.db, g).await.unwrap();
    }

    /// Limits and the broken-feed warning, on a real database.
    #[tokio::test]
    async fn limits_and_broken_feeds() {
        let Some((st, _, g)) = crate::api::g3_handler_tests::setup(9_495_100_000).await else {
            return;
        };
        let add = |ch: i64, state: &'static str| {
            sqlx::query("insert into feeds (guild_id, channel_id, kind, target, created_by, state, last_error) values ($1, $2, 'rss', 'https://a.example/f', 7, $3, 'the site answered 500')")
                .bind(g)
                .bind(ch)
                .bind(state)
        };
        for _ in 0..3 {
            add(1, "on").execute(&st.db).await.unwrap();
        }
        assert!(
            super::check_room(&st, g, 1, None).await.is_err(),
            "3 per channel"
        );
        assert!(super::check_room(&st, g, 2, None).await.is_ok());
        for _ in 0..6 {
            add(2, "on").execute(&st.db).await.unwrap();
        }
        add(3, "broken").execute(&st.db).await.unwrap();
        assert!(
            super::check_room(&st, g, 4, None).await.is_err(),
            "10 per server"
        );
        let c = super::overview_check(&st, g, &serde_json::json!({}), &[])
            .await
            .unwrap();
        assert_eq!(c.len(), 1);
        assert!(c[0].detail.contains("answered 500"), "{}", c[0].detail);
        sqlx::query("delete from feeds where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
    }
}
