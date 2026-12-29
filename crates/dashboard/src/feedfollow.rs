//! Followed GitHub repositories: a GitHub feed with no webhook (no secret). Anyone can follow a
//! public repository this way, with no admin rights on it.
//!
//! Every 30 s the dashboard reads the due feeds (see `every`, or asked for by Send latest) from
//! GitHub's public list of the repository's events, and turns each new event into the body the
//! webhook would have sent. Then the same `feedhooks::github_post` makes the post, and the same
//! `feed_events` queue takes it, so a followed repository posts the same events, with the same
//! switches and the same look, as a webhook feed. The bot posts the queue.
//!
//! Pushes are the exception: GitHub's list adds them hours or days late and out of order, so the
//! pushes to the default branch are read from its newest commits instead (`commits`).
//!
//! Limits (said in the dialog): GitHub's list can be some minutes late, it holds only the newest
//! events, and it has no check results (CI). Without `GITHUB_TOKEN`, GitHub allows 60 requests an
//! hour from the server, and an unchanged answer (304) counts too; with it, 5000 an hour and an
//! unchanged answer is free.
//! Requests start only at api.github.com, through the guarded feed client (a redirect must
//! still go to a public https address).
use crate::{feedhooks, AppState};
use brim_automod::feed;
use reqwest::{header, StatusCode};
use serde_json::{json, Value};
use sqlx::Connection;
use std::{collections::HashMap, sync::OnceLock, time::Duration};

const API: &str = "https://api.github.com/";
/// Failed checks in a row before the feed stops, as for RSS feeds.
const MAX_FAILS: i32 = 5;
/// Events turned into posts per check: each can cost one more request.
const PER_CHECK: usize = 20;
/// Requests of one check with nothing new: the events list and the commits.
const PER_FEED: u64 = 2;

/// Seconds between two checks of one followed repository: as short as GitHub allows, inside its
/// limits for all followed repositories together. Without a token: 40 of the 60 requests an hour
/// (the rest is for new events and the Update page). With one: GitHub's own poll interval (60 s),
/// and at most 500 requests a minute (its limit for many requests in a short time is 900).
fn every(feeds: u64, token: bool) -> u64 {
    let (least, per_hour) = if token { (60, 30_000) } else { (180, 40) };
    (feeds * PER_FEED * 3600).div_ceil(per_hour).max(least)
}

/// Send latest on a webhook feed whose repository Brim cannot read.
const NO_REPO: &str = "Brim cannot read this repository: it is private, or no event has come yet. To test the webhook, open it in GitHub's settings, then Recent Deliveries, and click Redeliver";
/// Send latest reads at most this many of the newest events to find one the feed posts.
const LATEST_TRIES: usize = 5;

fn client() -> &'static reqwest::Client {
    static C: OnceLock<reqwest::Client> = OnceLock::new();
    C.get_or_init(feed::client)
}

/// `owner/repo` from a pasted link or from `owner/repo` itself; `None` when it names no repository.
pub fn repo_of(input: &str) -> Option<String> {
    let t = input.trim().trim_end_matches('/');
    let rest = t
        .strip_prefix("https://")
        .or_else(|| t.strip_prefix("http://"))
        .unwrap_or(t);
    let rest = rest
        .strip_prefix("www.github.com/")
        .or_else(|| rest.strip_prefix("github.com/"))
        .unwrap_or(rest);
    let mut parts = rest.split(['/', '?', '#']);
    let owner = parts.next()?;
    let repo = parts.next()?;
    let repo = repo.strip_suffix(".git").unwrap_or(repo);
    let ok = |p: &str| {
        !p.is_empty()
            && p.len() <= 100
            && p != "."
            && p != ".."
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
    };
    (ok(owner) && ok(repo)).then(|| format!("{owner}/{repo}"))
}

/// The answer of one GitHub API request.
enum Got {
    Json(Value, Option<String>),
    Same,
}

/// Why a request failed, in words for the feed's row. `Limit`: GitHub's hourly limit is used up.
enum Why {
    Limit,
    /// 404, 410 or 422: the thing is gone (a deleted comment, a force-pushed branch).
    Gone,
    Other(String),
}

async fn get(path: &str, etag: Option<&str>) -> Result<Got, Why> {
    // Only GitHub's API: `path` comes from Brim or from GitHub's own answer, checked here.
    let url = if path.starts_with(API) {
        path.to_string()
    } else {
        format!("{API}{path}")
    };
    let only_api = reqwest::Url::parse(&url).is_ok_and(|u| {
        u.scheme() == "https"
            && u.host_str() == Some("api.github.com")
            && u.port().is_none()
            && u.username().is_empty()
            && u.password().is_none()
    });
    if !only_api {
        return Err(Why::Other(
            "GitHub sent an address Brim does not follow".into(),
        ));
    }
    let mut rq = client()
        .get(&url)
        .header(header::ACCEPT, "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28");
    if let Ok(t) = std::env::var("GITHUB_TOKEN") {
        if !t.trim().is_empty() {
            rq = rq.bearer_auth(t.trim());
        }
    }
    if let Some(e) = etag {
        rq = rq.header(header::IF_NONE_MATCH, e);
    }
    let r = rq
        .send()
        .await
        .map_err(|_| Why::Other("GitHub could not be reached".into()))?;
    let left = r
        .headers()
        .get("x-ratelimit-remaining")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u32>().ok());
    match r.status() {
        StatusCode::NOT_MODIFIED => return Ok(Got::Same),
        // 409: a repository with no commits yet.
        StatusCode::NOT_FOUND
        | StatusCode::GONE
        | StatusCode::CONFLICT
        | StatusCode::UNPROCESSABLE_ENTITY => return Err(Why::Gone),
        // The hourly limit, or GitHub's limit on requests in a short time.
        StatusCode::TOO_MANY_REQUESTS => return Err(Why::Limit),
        StatusCode::FORBIDDEN if left == Some(0) || r.headers().contains_key("retry-after") => {
            return Err(Why::Limit)
        }
        StatusCode::UNAUTHORIZED => {
            return Err(Why::Other(
                "GitHub refused GITHUB_TOKEN: fix it or remove it".into(),
            ))
        }
        s if !s.is_success() => return Err(Why::Other(format!("GitHub answered {}", s.as_u16()))),
        _ => {}
    }
    let etag = r
        .headers()
        .get(header::ETAG)
        .and_then(|v| v.to_str().ok())
        .map(String::from);
    let body = brim_automod::sites::read_capped(r, 4 << 20)
        .await
        .map_err(|_| Why::Other("GitHub's answer is larger than 4 MB".into()))?;
    let v = serde_json::from_slice(&body)
        .map_err(|_| Why::Other("GitHub's answer could not be read".into()))?;
    Ok(Got::Json(v, etag))
}

async fn json(path: &str) -> Result<Value, Why> {
    match get(path, None).await? {
        Got::Json(v, _) => Ok(v),
        Got::Same => Err(Why::Other("GitHub sent no answer".into())),
    }
}

/// Checks the repository when a feed is added: (owner/repo as GitHub spells it, owner's picture).
pub async fn check_repo(repo: &str) -> Result<(String, String), String> {
    let v = json(&format!("repos/{repo}")).await.map_err(|w| match w {
        Why::Limit => "GitHub's hourly limit for Brim is used up: try again in an hour".into(),
        Why::Gone => "GitHub has no public repository with that name".into(),
        Why::Other(e) => e,
    })?;
    if v["private"] == true {
        return Err("GitHub has no public repository with that name".into());
    }
    let name = v["full_name"].as_str().unwrap_or(repo).to_string();
    let picture = v["owner"]["avatar_url"].as_str().unwrap_or("").to_string();
    Ok((name, picture))
}

/// One user as the webhook sends it, from an event's `actor`.
fn user(a: &Value) -> Value {
    let login = a["login"].as_str().unwrap_or("");
    json!({
        "login": login,
        "html_url": format!("https://github.com/{login}"),
        "avatar_url": a["avatar_url"],
    })
}

/// The webhook's name for an event of GitHub's public list, and its action as the webhook says it.
fn webhook_name(kind: &str, action: &str) -> Option<(&'static str, String)> {
    let name = match kind {
        "PushEvent" => "push",
        "PullRequestEvent" => "pull_request",
        "IssuesEvent" => "issues",
        "IssueCommentEvent" => "issue_comment",
        "CommitCommentEvent" => "commit_comment",
        "PullRequestReviewEvent" => "pull_request_review",
        "PullRequestReviewCommentEvent" => "pull_request_review_comment",
        "ReleaseEvent" => "release",
        "CreateEvent" => "create",
        "DeleteEvent" => "delete",
        "WatchEvent" => "watch",
        "ForkEvent" => "fork",
        "MemberEvent" => "member",
        "PublicEvent" => "public",
        "DiscussionEvent" => "discussion",
        _ => return None,
    };
    // The list says "merged" where the webhook says "closed" (with merged true on the pull request).
    let action = match (name, action) {
        ("pull_request", "merged") => "closed",
        // The list says "created" for a review; the webhook says "submitted".
        ("pull_request_review", "created") => "submitted",
        _ => action,
    };
    Some((name, action.to_string()))
}

/// The body the webhook would have sent for one event of the list. The list leaves out most of each
/// object, so each one is read again from its own `url` (one request each).
async fn body(e: &Value, repo: &Value) -> Result<Option<(&'static str, Value)>, Why> {
    let kind = e["type"].as_str().unwrap_or("");
    let mut p = e["payload"].clone();
    let Some((name, action)) = webhook_name(kind, p["action"].as_str().unwrap_or("")) else {
        return Ok(None);
    };
    if !p.is_object() {
        return Ok(None);
    }
    p["action"] = json!(action);
    p["repository"] = repo.clone();
    p["sender"] = user(&e["actor"]);
    for k in [
        "pull_request",
        "issue",
        "comment",
        "review",
        "release",
        "forkee",
        "member",
    ] {
        let part = &p[k];
        if part.is_object() && part["html_url"].is_null() {
            if let Some(u) = part["url"].as_str() {
                let full = json(u).await?;
                p[k] = full;
            }
        }
    }
    if name == "push" {
        let full = repo["full_name"].as_str().unwrap_or("");
        let (before, head) = (
            p["before"].as_str().unwrap_or("").to_string(),
            p["head"].as_str().unwrap_or("").to_string(),
        );
        let zero = |s: &str| s.chars().all(|c| c == '0');
        let hex = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_hexdigit());
        if !hex(&before) || !hex(&head) {
            return Ok(None);
        }
        // A deleted branch has no commits; a new branch shows its newest commit.
        let commits: Vec<Value> = if zero(&head) {
            Vec::new()
        } else if zero(&before) {
            vec![json(&format!("repos/{full}/commits/{head}")).await?]
        } else {
            json(&format!("repos/{full}/compare/{before}...{head}")).await?["commits"]
                .as_array()
                .cloned()
                .unwrap_or_default()
        };
        let commits: Vec<Value> = commits.iter().map(commit).collect();
        p["head_commit"] = commits.last().cloned().unwrap_or(Value::Null);
        p["commits"] = json!(commits);
        p["after"] = json!(head);
        p["compare"] = json!(format!(
            "https://github.com/{full}/compare/{}...{}",
            before.get(..12).unwrap_or(&before),
            head.get(..12).unwrap_or(&head)
        ));
    }
    Ok(Some((name, p)))
}

/// One commit of GitHub's API as the webhook's push sends it.
fn commit(c: &Value) -> Value {
    json!({
        "id": c["sha"],
        "url": c["html_url"],
        "message": c["commit"]["message"],
        "author": {"name": c["commit"]["author"]["name"], "username": c["author"]["login"]},
    })
}

/// The ETags of the last answers, per feed: the events list (`false`) and the commits (`true`).
type Etags = HashMap<(i64, bool), String>;

#[derive(sqlx::FromRow)]
struct Due {
    id: i64,
    target: String,
    events: Vec<String>,
    primed: bool,
    asked: Option<String>,
    fails: i32,
    source_picture: Option<String>,
    /// A webhook feed: only Send latest reads its repository here (its events come by webhook).
    hook: bool,
}

/// Checks the due followed repositories every 30 s; never returns.
pub async fn run(st: AppState) {
    let mut tick = tokio::time::interval(Duration::from_secs(30));
    let mut etags = Etags::new();
    loop {
        tick.tick().await;
        if let Err(e) = round(&st, &mut etags).await {
            tracing::warn!(?e, "followed repository round failed");
        }
    }
}

async fn round(st: &AppState, etags: &mut Etags) -> anyhow::Result<()> {
    let feeds: i64 = sqlx::query_scalar(
        "select count(*) from feeds where kind = 'github' and secret is null and state = 'on'",
    )
    .fetch_one(&st.db)
    .await?;
    let secs = every(feeds.max(0) as u64, crate::update::has_token()) as f64;
    for r in due(&st.db, secs).await? {
        let res = check(st, &r, etags).await;
        let (error, limit) = match &res {
            Ok(()) => (None, false),
            Err(Why::Limit) => (
                Some(
                    "GitHub's hourly limit for Brim is used up: Brim checks again later"
                        .to_string(),
                ),
                true,
            ),
            Err(Why::Other(e)) => (Some(e.clone()), false),
            Err(Why::Gone) => (
                Some("GitHub has no public repository with that name".to_string()),
                false,
            ),
        };
        // The hourly limit is not the feed's fault: it does not count toward stopping it.
        // Nor does a failed Send latest: the timer's own checks decide.
        let count = !limit && r.asked.as_deref() != Some("test");
        let stop = error.is_some() && count && r.fails + 1 >= MAX_FAILS;
        let mut db = st.db.acquire().await?;
        record(&mut db, &r, error.as_deref(), stop, count).await?;
        if limit {
            break;
        }
    }
    Ok(())
}

/// Saves the outcome of one check. A feed that stops now gets its "Feed Broken" log from the bot,
/// queued in the same transaction.
async fn record(
    db: &mut sqlx::PgConnection,
    r: &Due,
    error: Option<&str>,
    stop: bool,
    count: bool,
) -> anyhow::Result<()> {
    let mut tx = db.begin().await?;
    let was: Option<(String, i64)> = sqlx::query_as(
        "update feeds f set last_check = now(), last_error = $2,
                asked = case when f.asked is not distinct from $5 then null else f.asked end,
                fails = case when $2::text is null then 0 when $4 then f.fails else f.fails + 1 end,
                state = case when $3 and f.state = 'on' then 'broken'
                             when $2::text is null and f.state = 'broken' then 'on'
                             else f.state end
         from (select state from feeds where id = $1 for update) old where f.id = $1
         returning old.state, f.guild_id",
    )
    .bind(r.id)
    .bind(error)
    .bind(stop)
    .bind(!count)
    .bind(&r.asked)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((_, guild)) = was.filter(|w| stop && w.0 == "on") {
        let job = json!({"feed": r.id, "why": error});
        let now = chrono::Utc::now().timestamp();
        brim_core::jobs::enqueue(&mut *tx, guild, "feed_broken_log", job, now).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// The followed repositories to check now: at most every `secs` seconds, or when asked.
async fn due(db: impl sqlx::PgExecutor<'_>, secs: f64) -> sqlx::Result<Vec<Due>> {
    sqlx::query_as(
        "select id, case when secret is null then target else source_name end as target, events,
                primed, asked, fails, source_picture, secret is not null as hook from feeds
         where kind = 'github' and guild_id not in (select guild_id from guild_left)
           and ((state <> 'paused' and (asked = 'test' or (secret is null and asked is not null)))
             or (secret is null and state = 'on'
                 and (last_check is null or last_check < now() - make_interval(secs => $1))
                 -- The Messages module is off: no timed checks, as RSS feeds.
                 and coalesce((select c.config->'modules'->>'messages' from guild_config c
                               where c.guild_id = feeds.guild_id order by c.version desc limit 1), 'true') <> 'false'))
         order by last_check nulls first limit 50",
    )
    .bind(secs)
    .fetch_all(db)
    .await
}

/// Reads one repository's new events and commits and queues their posts.
async fn check(st: &AppState, r: &Due, etags: &mut Etags) -> Result<(), Why> {
    events(st, r, etags).await?;
    // A webhook feed gets its pushes by webhook.
    if r.hook {
        return Ok(());
    }
    commits(st, r, etags).await
}

/// Reads one repository's new events and queues their posts (pushes only for Send latest).
async fn events(st: &AppState, r: &Due, etags: &mut Etags) -> Result<(), Why> {
    let db = |e: sqlx::Error| Why::Other(format!("the database failed: {e}"));
    let latest = r.asked.as_deref() == Some("test");
    // A webhook feed knows its repository from its first delivery (`feedhooks::take`).
    let named = repo_of(&r.target).filter(|n| *n == r.target);
    let Some(target) = named else {
        return Err(Why::Other(NO_REPO.into()));
    };
    let path = format!("repos/{target}/events?per_page=100");
    // A first check and Send latest read the whole list; otherwise only a changed one.
    let etag = (r.primed && !latest)
        .then(|| etags.get(&(r.id, false)).cloned())
        .flatten();
    let got = get(&path, etag.as_deref()).await.map_err(|w| match w {
        Why::Gone if r.hook => Why::Other(NO_REPO.into()),
        Why::Gone => Why::Other("GitHub has no public repository with that name".into()),
        w => w,
    })?;
    let (list, tag) = match got {
        Got::Same => return Ok(()),
        Got::Json(v, tag) => (v, tag),
    };
    let Some(list) = list.as_array() else {
        return Err(Why::Other("GitHub's answer could not be read".into()));
    };
    let seen: Vec<String> = sqlx::query_scalar("select item from feed_seen where feed_id = $1")
        .bind(r.id)
        .fetch_all(&st.db)
        .await
        .map_err(db)?;
    // Newest first in the list: post oldest first.
    let new: Vec<&Value> = list
        .iter()
        .filter(|e| {
            e["id"]
                .as_str()
                .is_some_and(|id| !seen.iter().any(|s| s == &format!("gh:{id}")))
        })
        .collect();
    let remember = |id: String| {
        sqlx::query("insert into feed_seen (feed_id, item) values ($1, $2) on conflict do nothing")
            .bind(r.id)
            .bind(id)
            .execute(&st.db)
    };
    let repo = repo_of_feed(r);
    if latest {
        // Send latest: the newest event of a kind this feed posts, now, even if it was posted
        // before. It is remembered, so the timer does not post it again (`remember_latest`).
        // A followed repository's pushes in the list are late: its newest commit stands in.
        let mut pick: Option<(feedhooks::Out, String, String)> = None;
        for e in list.iter().take(LATEST_TRIES) {
            if !r.hook && e["type"] == "PushEvent" {
                continue;
            }
            let read = match body(e, &repo).await {
                Err(Why::Gone) => None,
                Err(w) => return Err(w),
                Ok(b) => b,
            };
            let Some((name, p)) = read else { continue };
            if let Some(out) =
                feedhooks::github_post(name, &p).filter(|o| r.events.iter().any(|t| t == o.toggle))
            {
                let at = e["created_at"].as_str().unwrap_or("").to_string();
                pick = Some((out, e["id"].as_str().unwrap_or("").to_string(), at));
                break;
            }
        }
        if !r.hook && r.events.iter().any(|t| t == "push") {
            let target = &r.target;
            let newest = json(&format!("repos/{target}/commits?per_page=1")).await;
            if let Some(c) = newest.ok().as_ref().and_then(|v| v.get(0)) {
                // GitHub's times are all UTC in one format, so they compare as text.
                let at = c["commit"]["committer"]["date"].as_str().unwrap_or("");
                if pick.as_ref().is_none_or(|p| at > p.2.as_str()) {
                    let branch = json(&format!("repos/{target}")).await?["default_branch"]
                        .as_str()
                        .unwrap_or("")
                        .to_string();
                    if let Some(out) = feedhooks::github_post("push", &push_of(r, &branch, &[c])) {
                        let sha = c["sha"].as_str().unwrap_or("");
                        pick = Some((out, format!("c:{sha}"), at.to_string()));
                    }
                }
            }
        }
        let sent = pick.is_some();
        let picked = pick.as_ref().map(|p| p.1.clone());
        if let Some((out, id, _)) = pick {
            // A new delivery key each time, so a second Send latest posts again.
            let key = format!("gh:{id}:latest:{}", chrono::Utc::now().timestamp_millis());
            feedhooks::queue(st, r.id, &key, out.entry, &out.vars, None, None)
                .await
                .map_err(db)?;
            if let Some(sha) = id.strip_prefix("c:") {
                remember_sent_commit(&st.db, r.id, sha).await.map_err(db)?;
            }
        }
        // A webhook feed's `primed` means "connected", and its events come by webhook: no list.
        if !r.hook {
            let picked = picked.as_deref();
            let mut conn = st.db.acquire().await.map_err(db)?;
            remember_latest(&mut conn, r, &new, picked)
                .await
                .map_err(db)?;
        }
        if !sent {
            return Err(Why::Other(format!(
                "none of the repository's {LATEST_TRIES} newest events is a kind this feed posts"
            )));
        }
    } else if !r.primed {
        // The first check remembers what is there and posts nothing, as for RSS feeds.
        for e in &new {
            remember(format!("gh:{}", e["id"].as_str().unwrap_or("")))
                .await
                .map_err(db)?;
        }
        sqlx::query("update feeds set primed = true where id = $1")
            .bind(r.id)
            .execute(&st.db)
            .await
            .map_err(db)?;
    } else {
        // Over PER_CHECK new events: the oldest are skipped, as the webhook's limit skips some.
        let skip = new.len().saturating_sub(PER_CHECK);
        for (i, e) in new.iter().rev().enumerate() {
            let id = e["id"].as_str().unwrap_or("").to_string();
            // Pushes come from the commits (`commits`); here they are only remembered.
            if i >= skip && e["type"] != "PushEvent" {
                // Gone since (a deleted comment, a force-pushed branch): only that event is skipped,
                // so it cannot stop the feed. Any other failure stops the check; it is read again.
                let read = match body(e, &repo).await {
                    Err(Why::Gone) => None,
                    Err(w) => return Err(w),
                    Ok(b) => b,
                };
                if let Some((name, p)) = read {
                    if let Some(out) = feedhooks::github_post(name, &p)
                        .filter(|o| r.events.iter().any(|t| t == o.toggle))
                    {
                        feedhooks::queue(
                            st,
                            r.id,
                            &format!("gh:{id}"),
                            out.entry,
                            &out.vars,
                            None,
                            None,
                        )
                        .await
                        .map_err(db)?;
                    }
                }
            }
            // Remembered only once queued or skipped: a stopped check reads it again.
            remember(format!("gh:{id}")).await.map_err(db)?;
        }
        // Keep the newest 300 remembered events and the newest 100 commits, each apart, so many
        // events never push out the commits that are still listed (they would post again).
        sqlx::query(
            "delete from feed_seen where feed_id = $1 and item not in
               ((select item from feed_seen where feed_id = $1 and item not like 'c:%'
                 order by seen_at desc limit 300)
                union all
                (select item from feed_seen where feed_id = $1 and item like 'c:%'
                 order by seen_at desc limit 100))",
        )
        .bind(r.id)
        .execute(&st.db)
        .await
        .map_err(db)?;
    }
    // Send latest left events unread: the next check must get the list, not "not changed".
    if let Some(t) = tag.filter(|_| !(latest && r.primed)) {
        etags.insert((r.id, false), t);
    }
    Ok(())
}

/// The repository as the webhook sends it, from the feed's own row (no request).
fn repo_of_feed(r: &Due) -> Value {
    let full = &r.target;
    let owner = full.split('/').next().unwrap_or("");
    json!({
        "full_name": full,
        "name": full.split('/').nth(1).unwrap_or(""),
        "html_url": format!("https://github.com/{full}"),
        "owner": {"login": owner, "avatar_url": r.source_picture.clone()
            .unwrap_or_else(|| format!("https://github.com/{owner}.png"))},
    })
}

/// The webhook's push body for new commits of `branch`, listed newest first as GitHub lists them.
fn push_of(r: &Due, branch: &str, new: &[&Value]) -> Value {
    let full = &r.target;
    let (newest, oldest) = (new[0], new[new.len() - 1]);
    let head = newest["sha"].as_str().unwrap_or("");
    let before = oldest["parents"][0]["sha"].as_str().unwrap_or("");
    let commits: Vec<Value> = new.iter().rev().map(|c| commit(c)).collect();
    // The pusher is not listed: the newest commit's GitHub user stands in for it.
    let sender = if newest["author"].is_object() {
        &newest["author"]
    } else {
        &newest["committer"]
    };
    json!({
        "ref": format!("refs/heads/{branch}"),
        "before": before,
        "after": head,
        "repository": repo_of_feed(r),
        "sender": user(sender),
        "head_commit": commits.last(),
        "commits": commits,
        "compare": format!(
            "https://github.com/{full}/compare/{}...{}",
            before.get(..12).unwrap_or(before),
            head.get(..12).unwrap_or(head)
        ),
    })
}

/// What Send latest remembers of the events list. A feed that has read the list before keeps the
/// other new events for the next check; the first read takes them all, as a timed check does.
async fn remember_latest(
    db: &mut sqlx::PgConnection,
    r: &Due,
    new: &[&Value],
    picked: Option<&str>,
) -> sqlx::Result<()> {
    let ids = new.iter().filter_map(|e| e["id"].as_str());
    for id in ids.filter(|id| !r.primed || picked == Some(*id)) {
        sqlx::query("insert into feed_seen (feed_id, item) values ($1, $2) on conflict do nothing")
            .bind(r.id)
            .bind(format!("gh:{id}"))
            .execute(&mut *db)
            .await?;
    }
    sqlx::query("update feeds set primed = true where id = $1")
        .bind(r.id)
        .execute(db)
        .await?;
    Ok(())
}

/// The commit that Send latest posted is not new to [`commits`]. Only for a feed that has read the
/// commits before: the first read of another feed would take the older ones as new.
async fn remember_sent_commit(
    db: impl sqlx::PgExecutor<'_>,
    feed: i64,
    sha: &str,
) -> sqlx::Result<()> {
    sqlx::query(
        "insert into feed_seen (feed_id, item) select $1, $2
         where exists (select 1 from feed_seen where feed_id = $1 and item like 'c:%')
         on conflict do nothing",
    )
    .bind(feed)
    .bind(format!("c:{sha}"))
    .execute(db)
    .await?;
    Ok(())
}

/// Posts the new commits of the default branch as one push, oldest first. The first read only
/// remembers the listed commits (also for a feed made before this read existed).
async fn commits(st: &AppState, r: &Due, etags: &mut Etags) -> Result<(), Why> {
    let db = |e: sqlx::Error| Why::Other(format!("the database failed: {e}"));
    let full = &r.target;
    let seen: Vec<String> =
        sqlx::query_scalar("select item from feed_seen where feed_id = $1 and item like 'c:%'")
            .bind(r.id)
            .fetch_all(&st.db)
            .await
            .map_err(db)?;
    let primed = !seen.is_empty();
    let etag = primed.then(|| etags.get(&(r.id, true)).cloned()).flatten();
    let (list, tag) = match get(
        &format!("repos/{full}/commits?per_page={PER_CHECK}"),
        etag.as_deref(),
    )
    .await
    {
        Ok(Got::Same) | Err(Why::Gone) => return Ok(()),
        Ok(Got::Json(v, tag)) => (v, tag),
        Err(w) => return Err(w),
    };
    let Some(list) = list.as_array() else {
        return Err(Why::Other("GitHub's answer could not be read".into()));
    };
    // Newest first in the list.
    let new: Vec<&Value> = list
        .iter()
        .filter(|c| {
            c["sha"]
                .as_str()
                .is_some_and(|id| !seen.iter().any(|s| s.strip_prefix("c:") == Some(id)))
        })
        .collect();
    if primed && !new.is_empty() {
        // The list does not name the branch: one more request, only when there is something new.
        let branch = json(&format!("repos/{full}")).await?["default_branch"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let p = push_of(r, &branch, &new);
        let head = p["after"].as_str().unwrap_or("");
        if let Some(out) =
            feedhooks::github_post("push", &p).filter(|o| r.events.iter().any(|t| t == o.toggle))
        {
            feedhooks::queue(
                st,
                r.id,
                &format!("gh:c:{head}"),
                out.entry,
                &out.vars,
                None,
                None,
            )
            .await
            .map_err(db)?;
        }
    }
    // Remembered only once queued: a failed check reads them again.
    for c in &new {
        sqlx::query("insert into feed_seen (feed_id, item) values ($1, $2) on conflict do nothing")
            .bind(r.id)
            .bind(format!("c:{}", c["sha"].as_str().unwrap_or("")))
            .execute(&st.db)
            .await
            .map_err(db)?;
    }
    if let Some(t) = tag {
        etags.insert((r.id, true), t);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_stay_inside_githubs_limits() {
        // Without a token: one repository every 3 minutes, more repositories share 40 an hour.
        assert_eq!(every(0, false), 180);
        assert_eq!(every(1, false), 180);
        assert_eq!(every(10, false), 1800);
        for n in [1, 7, 100, 10_000] {
            let per_hour = 3600 / every(n, false) * n * PER_FEED;
            assert!(per_hour <= 40, "{n}: {per_hour}");
            let per_minute = 60 * n * PER_FEED / every(n, true);
            assert!(per_minute <= 500, "{n}: {per_minute}");
        }
        // With a token: every minute up to 250 repositories.
        assert_eq!(every(250, true), 60);
        assert!(every(1000, true) > 60);
    }

    #[test]
    fn repository_names() {
        for (input, want) in [
            ("https://github.com/rust-lang/rust", Some("rust-lang/rust")),
            ("github.com/a/b.git", Some("a/b")),
            ("https://www.github.com/a/b/tree/main", Some("a/b")),
            ("a/b", Some("a/b")),
            ("https://github.com/a", None),
            ("https://github.com/../x", None),
            ("https://github.com/a/b%2f", None),
            ("", None),
        ] {
            assert_eq!(repo_of(input).as_deref(), want, "{input}");
        }
    }

    #[test]
    fn list_names_match_the_webhook() {
        assert_eq!(
            webhook_name("PullRequestEvent", "merged"),
            Some(("pull_request", "closed".into()))
        );
        assert_eq!(
            webhook_name("PullRequestReviewEvent", "created"),
            Some(("pull_request_review", "submitted".into()))
        );
        assert_eq!(
            webhook_name("WatchEvent", "started"),
            Some(("watch", "started".into()))
        );
        assert_eq!(webhook_name("GollumEvent", ""), None);
    }

    /// New commits read from the branch make one push post, oldest commit first.
    #[test]
    fn new_commits_post_as_one_push() {
        let r = Due {
            id: 1,
            target: "a/b".into(),
            events: vec!["push".into()],
            primed: true,
            asked: None,
            fails: 0,
            source_picture: None,
            hook: false,
        };
        let c = |sha: &str, parent: &str, msg: &str| {
            json!({"sha": sha, "html_url": format!("https://github.com/a/b/commit/{sha}"),
                   "commit": {"message": msg, "author": {"name": "X"}},
                   "author": {"login": "x", "avatar_url": "https://a.example/x.png"},
                   "parents": [{"sha": parent}]})
        };
        let (c2, c1) = (c("2222", "1111", "v0.2.5"), c("1111", "0000aaaa", "v0.2.4"));
        let p = push_of(&r, "main", &[&c2, &c1]);
        assert_eq!(p["before"], "0000aaaa");
        assert_eq!(p["after"], "2222");
        assert_eq!(p["head_commit"]["id"], "2222");
        let out = feedhooks::github_post("push", &p).unwrap();
        assert_eq!(out.toggle, "push");
        assert_eq!(out.vars["headline"], "[b:main] 2 new commits");
        let text = out.vars["summary"].as_str().unwrap_or("");
        assert!(text.find("v0.2.4") < text.find("v0.2.5"), "{text}");
        assert_eq!(out.vars["author"], "x");
    }

    /// The feed of a server Brim has left is not read.
    #[tokio::test]
    async fn a_left_server_has_no_feed_to_read() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let mut tx = db.begin().await.unwrap();
        for q in [
            "insert into guild_left (guild_id) values (9710000001)",
            "insert into feeds (id, guild_id, channel_id, kind, target, created_by)
             select -i, 9710000000 + i, 1, 'github', 'a/b', 1 from generate_series(1, 2) i",
        ] {
            sqlx::query(q).execute(&mut *tx).await.unwrap();
        }
        let due = due(&mut *tx, 60.0).await.unwrap();
        let ours: Vec<i64> = due.iter().map(|d| d.id).filter(|id| *id < 0).collect();
        assert_eq!(ours, [-2]);
    }

    /// A followed repository that stops queues its "Feed Broken" log, once.
    #[tokio::test]
    async fn a_followed_repository_that_stops_queues_its_log_once() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let mut tx = db.begin().await.unwrap();
        sqlx::query(
            "insert into feeds (id, guild_id, channel_id, kind, target, created_by, fails)
             values (-12, 9710000012, 1, 'github', 'a/b', 1, 4)",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        let feed = due(&mut *tx, 60.0).await.unwrap();
        let feed = feed.iter().find(|d| d.id == -12).unwrap();
        for _ in 0..2 {
            record(&mut tx, feed, Some("gone"), true, true)
                .await
                .unwrap();
        }
        let jobs: Vec<Value> = sqlx::query_scalar(
            "select payload from scheduled_jobs
             where guild_id = 9710000012 and kind = 'feed_broken_log'",
        )
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        assert_eq!(jobs, [json!({"feed": -12, "why": "gone"})]);
    }

    /// The commit of Send latest is remembered, but never as the first one of a feed.
    #[tokio::test]
    async fn a_commit_sent_as_latest_is_not_posted_again() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let mut tx = db.begin().await.unwrap();
        sqlx::query(
            "insert into feeds (id, guild_id, channel_id, kind, target, created_by)
             values (-11, 9710000011, 1, 'github', 'a/b', 1)",
        )
        .execute(&mut *tx)
        .await
        .unwrap();
        let seen = "select item from feed_seen where feed_id = -11 order by item";
        remember_sent_commit(&mut *tx, -11, "bbb").await.unwrap();
        let got: Vec<String> = sqlx::query_scalar(seen).fetch_all(&mut *tx).await.unwrap();
        assert!(got.is_empty(), "{got:?}");
        sqlx::query("insert into feed_seen (feed_id, item) values (-11, 'c:aaa')")
            .execute(&mut *tx)
            .await
            .unwrap();
        remember_sent_commit(&mut *tx, -11, "bbb").await.unwrap();
        let got: Vec<String> = sqlx::query_scalar(seen).fetch_all(&mut *tx).await.unwrap();
        assert_eq!(got, ["c:aaa", "c:bbb"]);
    }

    /// Send latest posts one event: the other new ones stay for the next check. A first read
    /// takes them all.
    #[tokio::test]
    async fn send_latest_keeps_the_waiting_events() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let mut tx = db.begin().await.unwrap();
        for (id, primed) in [(-13, true), (-14, false)] {
            sqlx::query(
                "insert into feeds (id, guild_id, channel_id, kind, target, created_by, primed)
                 values ($1, 9710000013, 1, 'github', 'a/b', 1, $2)",
            )
            .bind(id)
            .bind(primed)
            .execute(&mut *tx)
            .await
            .unwrap();
        }
        let feeds = due(&mut *tx, 60.0).await.unwrap();
        let list = [json!({"id": "2"}), json!({"id": "1"})];
        let new: Vec<&Value> = list.iter().collect();
        for (id, want) in [(-13, vec!["gh:2"]), (-14, vec!["gh:1", "gh:2"])] {
            let feed = feeds.iter().find(|d| d.id == id).unwrap();
            remember_latest(&mut tx, feed, &new, Some("2"))
                .await
                .unwrap();
            let got: Vec<String> =
                sqlx::query_scalar("select item from feed_seen where feed_id = $1 order by item")
                    .bind(id)
                    .fetch_all(&mut *tx)
                    .await
                    .unwrap();
            assert_eq!(got, want, "{id}");
        }
    }

    /// A push read from the list makes the webhook's push post.
    #[tokio::test]
    async fn a_listed_push_posts_like_the_webhook() {
        let repo = json!({"full_name": "a/b", "name": "b", "html_url": "https://github.com/a/b",
                          "owner": {"login": "a", "avatar_url": "https://github.com/a.png"}});
        // A deleted branch: no request, no post.
        let e = json!({"type": "PushEvent", "actor": {"login": "x"},
                       "payload": {"ref": "refs/heads/old", "before": "abc1", "head": "0000"}});
        let (name, p) = body(&e, &repo).await.ok().flatten().unwrap();
        assert_eq!(name, "push");
        assert!(feedhooks::github_post(name, &p).is_none());
        // A star needs no request and posts as the webhook's star.
        let e = json!({"type": "WatchEvent", "actor": {"login": "x", "avatar_url": "https://a.example/x.png"},
                       "payload": {"action": "started"}});
        let (name, p) = body(&e, &repo).await.ok().flatten().unwrap();
        let out = feedhooks::github_post(name, &p).unwrap();
        assert_eq!(out.toggle, "star");
        assert_eq!(out.vars["author"], "x");
        assert_eq!(out.vars["headline"], "[a/b] New star added");
    }
}
