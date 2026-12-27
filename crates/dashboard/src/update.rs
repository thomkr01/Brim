//! Self-host updates: the bot owner picks a published release here and the updater container
//! (`scripts/updater.sh`) installs exactly that build (by image digest), writing its progress to
//! `update_runs`. The dashboard never touches Docker itself.
use crate::{api::Res, auth::Sess, ApiError, AppState};
use axum::{extract::State, routing::get, Json, Router};
use brim_core::release::{api, is_sha, is_version, version_key, ImageRun, IMAGES_RUNS, RELEASES};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    sync::Mutex,
    time::{Duration, Instant},
};

/// The package of image `img`.
fn package(img: &str) -> String {
    format!("thomkr01/brim-{img}")
}

/// GHCR keeps the 10 most recent versions of each image, one per release.
const KEPT: usize = 10;
/// The only repository a build record may name.
const REPO: &str = "https://github.com/thomkr01/Brim";
/// The images the updater installs (mcp only where it runs; the new updater last, in its own place).
const IMAGES: [&str; 4] = ["bot", "dashboard", "mcp", "updater"];
/// Files that reach the server only with the command there, with an updater that cannot move the
/// server folder itself (see `moves_files`).
const SIDE: [&str; 2] = ["scripts/updater.sh", "docker-compose.yml"];
const UA: &str = "Brim-dashboard";
/// Seconds per step until an update has finished once: check, download, database backup and restart
/// bot, restart dashboard, health check.
const DEFAULT_STEPS: [i32; 5] = [2, 60, 20, 10, 20];

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/update", get(status).post(start))
}

pub async fn is_bot_owner(st: &AppState, s: &Sess) -> bool {
    st.discord
        .bot_owner()
        .await
        .is_ok_and(|o| o == s.user_id.to_string())
}

async fn owner(st: &AppState, s: &Sess) -> Result<(), ApiError> {
    if is_bot_owner(st, s).await {
        Ok(())
    } else {
        Err(ApiError::Forbidden("only the bot owner can update Brim"))
    }
}

/// Why the last GitHub or registry call failed, for the Update page (None after a success).
static WHY: Mutex<Option<String>> = Mutex::new(None);

/// What a failed answer says to the owner: the hourly limit by name, else the status.
fn why(
    status: Option<reqwest::StatusCode>,
    reset: Option<i64>,
    left: Option<&str>,
    token: bool,
) -> String {
    match status {
        Some(s) if s.as_u16() == 401 && token => {
            "GitHub does not accept GITHUB_TOKEN in .env; fix or remove it".into()
        }
        None => "the server could not connect to GitHub".into(),
        Some(s) if s.as_u16() == 429 || (s.as_u16() == 403 && left == Some("0")) => {
            let at = reset
                .and_then(|t| chrono::DateTime::from_timestamp(t, 0))
                .map_or(String::new(), |t| {
                    format!(" until {} UTC", t.format("%H:%M"))
                });
            format!(
                "GitHub's hourly limit for this server is used up{at}{}",
                if token {
                    ""
                } else {
                    "; set GITHUB_TOKEN in .env to raise it"
                }
            )
        }
        Some(s) => format!("GitHub answered {}", s.as_u16()),
    }
}

pub(crate) fn has_token() -> bool {
    std::env::var("GITHUB_TOKEN").is_ok_and(|t| !t.trim().is_empty())
}

/// GITHUB_TOKEN (public read only) on a request to api.github.com, and on no other host.
fn with_token(r: reqwest::RequestBuilder, url: &str) -> reqwest::RequestBuilder {
    match std::env::var("GITHUB_TOKEN") {
        Ok(t) if !t.trim().is_empty() && url.starts_with("https://api.github.com/") => {
            r.bearer_auth(t.trim())
        }
        _ => r,
    }
}

/// A GET to GitHub or the registry, as JSON; None on any failure, which is logged and kept in
/// `WHY`.
async fn get_json(st: &AppState, url: &str) -> Option<Value> {
    let r = with_token(st.discord.http.get(url).header("User-Agent", UA), url);
    let out = async {
        let resp = r
            .send()
            .await
            .map_err(|_| why(None, None, None, has_token()))?;
        let h = |k: &str| {
            resp.headers()
                .get(k)
                .and_then(|v| v.to_str().ok())
                .map(String::from)
        };
        let (reset, left) = (
            h("x-ratelimit-reset").and_then(|v| v.parse().ok()),
            h("x-ratelimit-remaining"),
        );
        if !resp.status().is_success() {
            return Err(why(
                Some(resp.status()),
                reset,
                left.as_deref(),
                has_token(),
            ));
        }
        resp.json::<Value>()
            .await
            .map_err(|_| "GitHub sent an answer Brim could not read".to_string())
    }
    .await;
    match out {
        Ok(v) => {
            *WHY.lock().unwrap() = None;
            Some(v)
        }
        Err(e) => {
            tracing::warn!(url, reason = %e, "update page: call failed");
            *WHY.lock().unwrap() = Some(e);
            None
        }
    }
}

/// The published releases, newest first ({sha, version, at}), cached for a minute (GitHub allows 60 calls an
/// hour without a token). On a failure the last good list stays (a failed refresh is not tried again
/// for 30 s, so the page does not use up the hourly limit); empty when there never was one.
async fn builds(st: &AppState) -> Vec<Value> {
    image_runs(st).await.0
}

/// The published releases (as `builds`) and all Images runs of releases, from one cached answer.
async fn image_runs(st: &AppState) -> (Vec<Value>, Vec<ImageRun>) {
    type Runs = (Vec<Value>, Vec<ImageRun>);
    static CACHE: Mutex<Option<(Instant, Runs, Option<Instant>)>> = Mutex::new(None);
    let old = CACHE.lock().unwrap().clone();
    if let Some((at, v, failed)) = &old {
        let fresh = failed.unwrap_or(*at).elapsed()
            < Duration::from_secs(if failed.is_some() { 30 } else { 60 });
        if fresh {
            return v.clone();
        }
    }
    let Some(r) = get_json(st, &api(IMAGES_RUNS)).await else {
        let (at, v) = old.map_or((Instant::now(), Default::default()), |(a, v, _)| (a, v));
        *CACHE.lock().unwrap() = Some((at, v.clone(), Some(Instant::now())));
        return v;
    };
    let v = (runs_to_builds(&r), brim_core::release::image_runs(&r));
    *CACHE.lock().unwrap() = Some((Instant::now(), v.clone(), None));
    v
}

/// The longest release text sent to the page.
const MAX_NOTES: usize = 20_000;

/// The text of each GitHub release (its notes, markdown), by tag, and the tags of all published
/// releases, cached for 10 minutes. On a failure the last good list stays and is tried again after a
/// minute.
async fn release_notes(st: &AppState) -> (std::collections::HashMap<String, String>, Vec<String>) {
    type Notes = (std::collections::HashMap<String, String>, Vec<String>);
    static CACHE: Mutex<Option<(Instant, Notes, bool)>> = Mutex::new(None);
    let old = CACHE.lock().unwrap().clone();
    if let Some((at, n, failed)) = &old {
        if at.elapsed() < Duration::from_secs(if *failed { 60 } else { 600 }) {
            return n.clone();
        }
    }
    let Some(r) = get_json(st, &api(RELEASES)).await else {
        let n = old.map(|(_, n, _)| n).unwrap_or_default();
        *CACHE.lock().unwrap() = Some((Instant::now(), n.clone(), true));
        return n;
    };
    let n = (notes_by_tag(&r), brim_core::release::release_tags(&r));
    *CACHE.lock().unwrap() = Some((Instant::now(), n.clone(), false));
    n
}

/// The text of each published release by its tag, capped (drafts have no tag yet and are left out).
fn notes_by_tag(r: &Value) -> std::collections::HashMap<String, String> {
    r.as_array()
        .into_iter()
        .flatten()
        .filter(|rel| rel["draft"] != true)
        .filter_map(|rel| {
            let tag = rel["tag_name"].as_str().filter(|t| is_version(t))?;
            let body = rel["body"].as_str().filter(|b| !b.trim().is_empty())?;
            Some((tag.to_string(), body.chars().take(MAX_NOTES).collect()))
        })
        .collect()
}

/// Each successful run's release once (a re-run publishes the same release again), highest version
/// first (a re-run of an older release is not the newest), at most `KEPT`. Builds of main from
/// before releases ("Images for <sha>") are not listed.
fn runs_to_builds(r: &Value) -> Vec<Value> {
    let mut seen = std::collections::HashSet::new();
    let mut v: Vec<(Vec<u64>, Value)> = brim_core::release::image_runs(r)
        .into_iter()
        .filter(|run| run.ok == Some(true))
        .filter_map(|run| {
            seen.insert(run.sha.clone()).then(|| {
                (
                    version_key(&run.version),
                    json!({"sha": run.sha, "version": run.version, "at": run.at}),
                )
            })
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().take(KEPT).map(|(_, b)| b).collect()
}

/// Which of the `SIDE` files changed from the updater's commit to `latest`; None when GitHub cannot
/// say. Only the last pair is kept, like `newer`.
async fn behind(st: &AppState, updater: &str, latest: &str) -> Option<Vec<&'static str>> {
    static LAST: Mutex<Option<(String, String, Vec<&'static str>)>> = Mutex::new(None);
    if updater == latest {
        return Some(vec![]);
    }
    if !is_sha(updater) || !is_sha(latest) {
        return None;
    }
    if let Some((u, l, f)) = LAST.lock().unwrap().clone() {
        if u == updater && l == latest {
            return Some(f);
        }
    }
    let r = get_json(st, &api(&format!("compare/{updater}...{latest}"))).await?;
    let f = side_changes(&r)?;
    *LAST.lock().unwrap() = Some((updater.into(), latest.into(), f.clone()));
    Some(f)
}

/// Whether the updater of commit `updater` moves the server folder to the release and puts the new
/// updater in its own place (it has `scripts/updater-swap.sh`): then the Update button brings the
/// `SIDE` files too. False when GitHub cannot say.
async fn moves_files(st: &AppState, updater: &str) -> bool {
    static KNOWN: Mutex<Option<(String, bool)>> = Mutex::new(None);
    if !is_sha(updater) {
        return false;
    }
    if let Some((u, m)) = KNOWN.lock().unwrap().clone() {
        if u == updater {
            return m;
        }
    }
    // Not `get_json`: a 404 here is an answer (an older updater), not a GitHub fault for the page.
    let url = api(&format!("contents/scripts/updater-swap.sh?ref={updater}"));
    let status = with_token(st.discord.http.get(&url).header("User-Agent", UA), &url)
        .send()
        .await
        .map(|r| r.status());
    // A yes and a 404 are the answer for that commit, kept so the page's polls ask GitHub once.
    // Any other no may be a fault, and a later ask can still say yes.
    let m = status.as_ref().is_ok_and(|s| s.is_success());
    if m || status.is_ok_and(|s| s == reqwest::StatusCode::NOT_FOUND) {
        *KNOWN.lock().unwrap() = Some((updater.into(), m));
    }
    m
}

/// The `SIDE` files a compare touches. An updater newer than `latest` lags behind nothing; a file
/// list GitHub cut short (it lists at most 300) could miss one, so None.
fn side_changes(compare: &Value) -> Option<Vec<&'static str>> {
    if !matches!(compare["status"].as_str()?, "ahead" | "diverged") {
        return Some(vec![]);
    }
    let files = compare["files"].as_array()?;
    if files.len() >= 300 {
        return None;
    }
    Some(
        SIDE.into_iter()
            .filter(|f| files.iter().any(|x| x["filename"] == *f))
            .collect(),
    )
}

/// The registry digest of each image of release `version`, accepted only when GitHub holds the
/// signed build record (attestation) the Images workflow made for it. The updater pulls these
/// digests and nothing else, so a tag moved in the registry after the owner chose cannot reach the
/// server. Looked up by the version tag, not the sha tag: two releases on one commit share that.
async fn approved(st: &AppState, version: &str) -> Result<Value, String> {
    let short = version;
    let unreachable = |what: &str| {
        format!("Could not reach {what} to check release {short}. Nothing was started; try again in a minute.")
    };
    let mut out = serde_json::Map::new();
    for img in IMAGES {
        let repo = package(img);
        let token = get_json(
            st,
            &format!("https://ghcr.io/token?scope=repository:{repo}:pull"),
        )
        .await
        .and_then(|v| Some(v["token"].as_str()?.to_string()))
        .ok_or_else(|| unreachable("the image registry"))?;
        let r = st
            .discord
            .http
            .head(format!("https://ghcr.io/v2/{repo}/manifests/{version}"))
            .bearer_auth(token)
            .header("User-Agent", UA)
            .header(
                "Accept",
                "application/vnd.oci.image.manifest.v1+json, application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.v2+json",
            )
            .send()
            .await
            .map_err(|_| unreachable("the image registry"))?;
        if r.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(format!("The {img} image of release {short} is no longer in the registry (it keeps the 10 most recent releases)."));
        }
        let digest = r
            .error_for_status()
            .ok()
            .and_then(|r| {
                Some(
                    r.headers()
                        .get("docker-content-digest")?
                        .to_str()
                        .ok()?
                        .to_string(),
                )
            })
            .filter(|d| is_digest(d))
            .ok_or_else(|| unreachable("the image registry"))?;
        // shortcut: trusts GitHub's list of this repository's attestations, without checking the
        // Sigstore signature itself; check the bundle when the GitHub account is the threat.
        let url = api(&format!("attestations/{digest}"));
        let r = with_token(st.discord.http.get(&url).header("User-Agent", UA), &url)
            .send()
            .await
            .map_err(|_| unreachable("GitHub"))?;
        let signed = match r.status() {
            reqwest::StatusCode::NOT_FOUND => false,
            st if st.is_success() => r
                .json::<Value>()
                .await
                .is_ok_and(|v| attests(&v, &format!("ghcr.io/{repo}"), &digest)),
            code => {
                let left = r
                    .headers()
                    .get("x-ratelimit-remaining")
                    .and_then(|v| v.to_str().ok());
                return Err(format!(
                    "{} ({})",
                    unreachable("GitHub"),
                    why(Some(code), None, left, has_token())
                ));
            }
        };
        if !signed {
            return Err(format!("The {img} image of release {short} has no signed build record on GitHub, so it is not installed."));
        }
        out.insert(img.into(), json!(digest));
    }
    Ok(Value::Object(out))
}

/// Whether one of the attestations GitHub lists says the Images workflow on main of this repository
/// built `digest` as image `name` (`ghcr.io/<package>`): the same bytes copied into another image's
/// package (bot running the updater's image) or a record from any other workflow do not count.
fn attests(list: &Value, name: &str, digest: &str) -> bool {
    use base64::Engine;
    let hex = digest.trim_start_matches("sha256:");
    list["attestations"]
        .as_array()
        .into_iter()
        .flatten()
        .any(|a| {
            let Some(p) = a["bundle"]["dsseEnvelope"]["payload"].as_str() else {
                return false;
            };
            let Some(st) = base64::engine::general_purpose::STANDARD
                .decode(p)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            else {
                return false;
            };
            let w = &st["predicate"]["buildDefinition"]["externalParameters"]["workflow"];
            st["subject"].as_array().is_some_and(|s| {
                s.iter()
                    .any(|x| x["name"] == name && x["digest"]["sha256"] == hex)
            }) && w["repository"] == REPO
                && w["path"] == ".github/workflows/images.yml"
                && w["ref"] == "refs/heads/main"
        })
}

fn is_digest(d: &str) -> bool {
    d.strip_prefix("sha256:")
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// The most changes listed under "Newest"; the rest are behind "See what's new".
const MAX_CHANGES: usize = 10;

/// What one commit brought in: one line, and a pull request number (`pr`) only when it has one. A
/// merge commit ("Merge pull request #N from ...", the title on the next line), a squash commit
/// ("Title (#N)"), or a plain commit (its subject, no `pr`). Text from GitHub: one line, capped
/// (shown as plain text).
fn commit_change(c: &Value) -> Option<Value> {
    let msg = c["commit"]["message"].as_str()?;
    let first = msg.lines().next().unwrap_or("");
    let (pr, what) = match c["parents"].as_array().map_or(0, Vec::len) {
        // Only real merges: a branch commit can carry the same words.
        2 => {
            let pr = first.strip_prefix("Merge pull request #")?;
            let pr: u64 = pr
                .split(|ch: char| !ch.is_ascii_digit())
                .next()?
                .parse()
                .ok()?;
            let what = msg
                .lines()
                .skip(1)
                .map(str::trim)
                .find(|l| !l.is_empty())
                .unwrap_or("");
            (pr, what)
        }
        1 => match first
            .strip_suffix(')')
            .and_then(|f| f.rsplit_once(" (#"))
            .and_then(|(t, n)| Some((n.parse::<u64>().ok()?, t)))
        {
            Some((n, title)) => (n, title.trim()),
            None => {
                let what = first.trim();
                return (!what.is_empty()).then(
                    || json!({"sha": c["sha"], "what": what.chars().take(200).collect::<String>()}),
                );
            }
        },
        _ => return None,
    };
    Some(json!({"sha": c["sha"], "pr": pr, "what": what.chars().take(200).collect::<String>()}))
}

/// The most compare pages read: 1000 commits. A longer range lists no changes.
const COMPARE_PAGES: u64 = 4;

/// GitHub's compare of `base` to `head` with all its commits. One page holds at most 250 commits,
/// so a range of more takes one call per page, oldest first.
async fn compare(st: &AppState, base: &str, head: &str) -> Option<Value> {
    let url = |page: u64| api(&format!("compare/{base}...{head}?per_page=250&page={page}"));
    let mut r = get_json(st, &url(1)).await?;
    let total = r["total_commits"].as_u64().unwrap_or(0);
    for page in 2..=COMPARE_PAGES {
        let have = r["commits"].as_array().map_or(0, Vec::len) as u64;
        if have >= total {
            break;
        }
        // A failed page keeps the pages read so far: the status stays right, a cut list gives no lines.
        let Some(more) = get_json(st, &url(page)).await else {
            break;
        };
        let more = more["commits"].as_array().cloned().unwrap_or_default();
        if more.is_empty() {
            break;
        }
        r["commits"].as_array_mut()?.extend(more);
    }
    Some(r)
}

/// What each commit in a compare did, newest first. A list still cut short (more than `compare`
/// reads) would miss the newest, so none then.
fn changes(compare: &Value) -> Vec<Value> {
    let commits = compare["commits"].as_array().map_or(0, Vec::len) as u64;
    if compare["total_commits"].as_u64().unwrap_or(0) > commits {
        return vec![];
    }
    let mut out: Vec<Value> = compare["commits"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(commit_change)
        .collect();
    out.reverse();
    out
}

/// The changes each published build brought: those after the build before it up to its own
/// commit, newest first, keyed by build. One compare (oldest build to newest) covers them all.
fn changes_per_build(
    compare: &Value,
    shas: &[&str],
) -> std::collections::HashMap<String, Vec<Value>> {
    let mut out = std::collections::HashMap::new();
    let commits = compare["commits"].as_array().map_or(0, Vec::len) as u64;
    if compare["total_commits"].as_u64().unwrap_or(0) > commits {
        return out;
    }
    let mut pending: Vec<Value> = vec![];
    for c in compare["commits"].as_array().into_iter().flatten() {
        pending.extend(commit_change(c));
        if let Some(sha) = c["sha"].as_str().filter(|s| shas.contains(s)) {
            pending.reverse();
            out.insert(sha.to_string(), std::mem::take(&mut pending));
        }
    }
    out
}

/// `builds` with each build's `changes`; the oldest has none (its base is not in the list). One
/// GitHub call per new pair of oldest and newest build.
async fn with_changes(st: &AppState, builds: Vec<Value>) -> Vec<Value> {
    type PerBuild = std::collections::HashMap<String, Vec<Value>>;
    static LAST: Mutex<Option<(String, String, PerBuild)>> = Mutex::new(None);
    let shas: Vec<&str> = builds.iter().filter_map(|b| b["sha"].as_str()).collect();
    let (Some(new), Some(old)) = (shas.first(), shas.last()) else {
        return builds;
    };
    if old == new || !shas.iter().all(|s| is_sha(s)) {
        return builds;
    }
    let cached = LAST
        .lock()
        .unwrap()
        .clone()
        .filter(|(o, n, _)| o == old && n == new);
    let per = match cached {
        Some((_, _, m)) => m,
        None => {
            let Some(r) = compare(st, old, new).await else {
                return builds;
            };
            let m = changes_per_build(&r, &shas);
            *LAST.lock().unwrap() = Some((old.to_string(), new.to_string(), m.clone()));
            m
        }
    };
    builds
        .into_iter()
        .map(|mut b| {
            if let Some(c) = b["sha"].as_str().and_then(|s| per.get(s)) {
                b["changes"] = json!(c);
            }
            b
        })
        .collect()
}

/// Whether `latest` is newer than `current`, from GitHub's compare ("ahead", or "diverged" after a
/// history rewrite), with what changed; None when GitHub cannot say. Only the last pair is kept: a
/// pair's answer never changes. A finished update can run a commit newer than the newest one seen
/// here (that list is cached, and the images of a newer commit may already be out), so "not the
/// same" is not "newer".
#[allow(clippy::type_complexity)]
async fn newer(st: &AppState, current: &str, latest: &str) -> Option<(bool, Vec<Value>)> {
    static LAST: Mutex<Option<(String, String, bool, Vec<Value>)>> = Mutex::new(None);
    if current == latest {
        return Some((false, vec![]));
    }
    // Both go into a URL: commit ids only.
    if !is_sha(current) || !is_sha(latest) {
        return None;
    }
    if let Some((c, l, n, ch)) = LAST.lock().unwrap().clone() {
        if c == current && l == latest {
            return Some((n, ch));
        }
    }
    let r = compare(st, current, latest).await?;
    let n = matches!(r["status"].as_str()?, "ahead" | "diverged");
    let mut ch = if n { changes(&r) } else { vec![] };
    // A merge made without its title in the message: ask GitHub for the pull request's title
    // (only for the ones shown, once per pair; a failed call leaves "No description").
    for c in ch.iter_mut().take(MAX_CHANGES).filter(|c| c["what"] == "") {
        let Some(pr) = c["pr"].as_u64() else {
            continue;
        };
        let title = get_json(st, &api(&format!("pulls/{pr}")))
            .await
            .and_then(|v| Some(v["title"].as_str()?.chars().take(200).collect::<String>()));
        if let Some(t) = title {
            c["what"] = json!(t);
        }
    }
    *LAST.lock().unwrap() = Some((current.into(), latest.into(), n, ch.clone()));
    Some((n, ch))
}

/// Seconds each step is expected to take: the average of the last finished runs, else a default.
fn estimate(done: &[Vec<i32>]) -> Vec<i32> {
    DEFAULT_STEPS
        .iter()
        .enumerate()
        .map(|(i, d)| {
            let xs: Vec<i32> = done.iter().filter_map(|t| t.get(i).copied()).collect();
            if xs.is_empty() {
                *d
            } else {
                (xs.iter().sum::<i32>() / xs.len() as i32).max(1)
            }
        })
        .collect()
}

/// Whether the updater is running, and the commit it was built from (None for an updater from
/// before it reported one, which cannot install an approved build).
///
/// The updater sends no heartbeat while it runs an update, and its first heartbeat after the run
/// can come 30 seconds later. So a run it works on also counts: a run it holds (a step started
/// within the longest step time) and a run it ended within the last 90 seconds. Only the updater
/// sets `step_started_at`. The commit counts when the updater wrote it with the last heartbeat (an
/// older updater sets only `at`).
async fn updater(st: &AppState) -> Result<(bool, Option<String>), ApiError> {
    let r: Option<(bool, Option<String>)> = sqlx::query_as(
        "select coalesce(s.at > now() - interval '90 seconds'
            or (r.status = 'running' and r.step_started_at > now() - interval '20 minutes')
            or r.finished_at > now() - interval '90 seconds', false),
            case when s.sha_at > s.at - interval '90 seconds' then s.sha end
         from updater_seen s
         left join lateral (select status, step_started_at, finished_at from update_runs
            where step_started_at is not null order by id desc limit 1) r on true",
    )
    .fetch_optional(&st.db)
    .await?;
    Ok(r.unwrap_or((false, None)))
}

async fn status(State(st): State<AppState>, s: Sess) -> Res {
    owner(&st, &s).await?;
    let run: Option<Value> = sqlx::query_scalar(
        "select jsonb_build_object('status', status, 'step', step, 'step_times', step_times,
            'step_elapsed', extract(epoch from now() - step_started_at)::int, 'to_sha', coalesce(to_sha, target_sha), 'error', error, 'created_at', created_at, 'took', extract(epoch from finished_at - created_at)::int)
         from update_runs order by id desc limit 1",
    )
    .fetch_optional(&st.db)
    .await?;
    let done: Vec<Vec<i32>> = sqlx::query_scalar(
        "select step_times from update_runs where status = 'done' order by id desc limit 5",
    )
    .fetch_all(&st.db)
    .await?;
    // A Channel Setup push runs in the bot and goes on after the update.
    let push_running: bool =
        sqlx::query_scalar("select exists(select 1 from channel_drafts where pushing is not null)")
            .fetch_one(&st.db)
            .await?;
    let current = std::env::var("BRIM_SHA").ok().filter(|v| v.len() == 40);
    let (notes, tags) = release_notes(&st).await;
    let (builds, runs) = image_runs(&st).await;
    // The newest release while its images are not out yet: the page says where they are.
    let release = brim_core::release::newest(&tags, &runs)
        .filter(|(_, images)| *images != brim_core::release::Images::Ready)
        .map(|(version, images)| json!({"version": version, "images": images}));
    let builds: Vec<Value> = with_changes(&st, builds)
        .await
        .into_iter()
        .enumerate()
        .map(|(i, mut b)| {
            // Only the newest and the running release show their text.
            let shown = i == 0 || b["sha"].as_str() == current.as_deref();
            if let Some(n) = b["version"]
                .as_str()
                .and_then(|v| notes.get(v))
                .filter(|_| shown)
            {
                b["notes"] = json!(n);
            }
            b
        })
        .collect();
    let latest = builds.first().cloned();
    let (online, updater_sha) = updater(&st).await?;
    let behind = match (
        &updater_sha,
        latest.as_ref().and_then(|l| l["sha"].as_str()),
    ) {
        (Some(u), _) if moves_files(&st, u).await => Some(vec![]),
        (Some(u), Some(l)) => behind(&st, u, l).await,
        _ => None,
    };
    let newer = match (&current, latest.as_ref().and_then(|l| l["sha"].as_str())) {
        (Some(c), Some(l)) => newer(&st, c, l).await,
        _ => None,
    };
    let (newer, changes) = match newer {
        Some((n, ch)) => (Some(n), ch),
        None => (None, vec![]),
    };
    let run = run.filter(|r| !failed_and_past(r, current.as_deref(), latest.as_ref()));
    Ok(Json(json!({
        "current": current,
        "latest": latest,
        // true: an update is there to take; false: up to date (or running something newer).
        "newer": newer,
        // The changes it brings, newest first: {sha, what, pr (only with a pull request)}; "more"
        // are not listed.
        "changes": changes.iter().take(MAX_CHANGES).collect::<Vec<_>>(),
        "more": changes.len().saturating_sub(MAX_CHANGES),
        "updater": online,
        // None: an updater from before it reported its commit (it must be replaced on the server).
        "updater_sha": updater_sha,
        // The files only the command on the server updates that changed since the updater's commit;
        // none with an updater that moves the server folder itself.
        "behind": behind,
        // The published releases to install, newest first: {sha, version, at, changes, notes (the
        // release text, markdown, for the newest and the running release when it has one)}.
        "builds": builds,
        // The newest release while its images are not out yet: {version, images: checks | building |
        // failed}; None when they are out (the release is in `builds`).
        "release": release,
        // Why GitHub could not be asked, when the last call failed.
        "error": WHY.lock().unwrap().clone(),
        "run": run,
        "push_running": push_running,
        "estimate": estimate(&done),
    })))
}

/// A failed run is shown only until its build runs (installed another way) or a release published
/// after the run is on offer: then the old error no longer applies. Without a known newest release
/// the run stays.
fn failed_and_past(run: &Value, current: Option<&str>, latest: Option<&Value>) -> bool {
    let to = run["to_sha"].as_str();
    let time = |v: &Value| {
        v.as_str()
            .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
    };
    let newer_release = latest.is_some_and(|l| {
        l["sha"].as_str() != to
            && matches!((time(&l["at"]), time(&run["created_at"])), (Some(l), Some(r)) if l > r)
    });
    matches!(run["status"].as_str(), Some("failed" | "rolled_back"))
        && (to.is_some() && to == current || newer_release)
}

#[derive(Deserialize)]
struct Start {
    /// The commit of the release to install: one of `builds`.
    sha: String,
}

async fn start(State(st): State<AppState>, s: Sess, Json(b): Json<Start>) -> Res {
    owner(&st, &s).await?;
    if !s.stepped_up {
        return Err(ApiError::StepUp);
    }
    let (online, updater_sha) = updater(&st).await?;
    if !online {
        return Err(ApiError::BadRequest(
            "The updater is not running. Start it as DEPLOY.md in the Brim repository on GitHub says, section 5 \"Updating\", paragraph \"From the dashboard\"."
                .into(),
        ));
    }
    if updater_sha.is_none() {
        return Err(ApiError::BadRequest("The updater on the server is too old to install an approved build. Follow the steps in DEPLOY.md in the Brim repository on GitHub, section 5 \"Updating\", paragraph \"When the script is missing or old\"."
                .into()));
    }
    if std::env::var("BRIM_SHA").is_ok_and(|c| c == b.sha) {
        return Err(ApiError::BadRequest(
            "That build is the version already running.".into(),
        ));
    }
    let builds = builds(&st).await;
    if builds.is_empty() {
        return Err(ApiError::BadRequest(
            format!("Could not list the published releases: {}. Nothing was started; try again in a minute.", WHY.lock().unwrap().clone().unwrap_or_else(|| "GitHub gave no answer".into())),
        ));
    }
    let Some(version) = builds
        .iter()
        .find(|x| x["sha"] == b.sha)
        .and_then(|x| x["version"].as_str())
    else {
        return Err(ApiError::BadRequest(
            "That version is not one of the 10 most recent releases. Reload the page and pick again."
                .into(),
        ));
    };
    let digests = approved(&st, version).await.map_err(ApiError::BadRequest)?;
    let back = older(&builds, std::env::var("BRIM_SHA").ok().as_deref(), &b.sha);
    let res = queue(&st, s.user_id, &b.sha, &digests).await?;
    if back {
        // An older version does not know sealed webhook tokens. The bot seals none while the run
        // is queued or running, and seals them again after it when this version stays.
        let key = st.discord.bot_token.as_bytes();
        if let Err(e) = brim_core::msgsend::msghook::unseal_all(&st.db, key).await {
            tracing::warn!(
                ?e,
                "unsealing the webhook tokens before an older install failed"
            );
        }
    }
    Ok(res)
}

/// True when `target` is older than the running build: later in `builds` (newest first), or the
/// running build is not listed (then unsealing does no harm: the bot seals again later).
fn older(builds: &[Value], running: Option<&str>, target: &str) -> bool {
    let at = |sha: &str| builds.iter().position(|x| x["sha"] == sha);
    match (running.and_then(at), at(target)) {
        (Some(r), Some(t)) => t > r,
        _ => true,
    }
}

/// Queues the run for the updater; at most one queued or running (a unique index).
async fn queue(st: &AppState, user: i64, sha: &str, digests: &Value) -> Res {
    let id: Option<i64> = sqlx::query_scalar(
        "insert into update_runs (requested_by, target_sha, digests) values ($1, $2, $3)
         on conflict do nothing returning id",
    )
    .bind(user)
    .bind(sha)
    .bind(digests)
    .fetch_optional(&st.db)
    .await?;
    match id {
        Some(_) => {
            let build = &sha[..sha.len().min(7)];
            // The run is queued already: a failed alert is logged, not a reason to report failure.
            if let Err(e) = crate::raiders::alert_update(&st.db, user, build).await {
                tracing::warn!(?e, "update alert to the bot owner not queued");
            }
            Ok(Json(json!({"ok": true})))
        }
        None => Err(ApiError::BadRequest("An update is already running.".into())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_install_is_older_when_it_comes_after_the_running_build() {
        let b = vec![
            json!({"sha": "c"}),
            json!({"sha": "b"}),
            json!({"sha": "a"}),
        ];
        assert!(older(&b, Some("b"), "a"));
        assert!(!older(&b, Some("b"), "c"));
        assert!(older(&b, None, "c"));
        assert!(older(&b, Some("x"), "c"));
    }

    #[test]
    fn a_failed_run_shows_only_until_its_build_runs_or_a_newer_release_is_out() {
        let at = "2026-12-16T11:03:11.85+00:00";
        let run = |status: &str| json!({"status": status, "to_sha": "b", "created_at": at});
        let rel = |sha: &str, at: &str| Some(json!({"sha": sha, "at": at}));
        let (before, after) = ("2026-12-16T10:00:00Z", "2026-12-16T16:00:00Z");
        // Still the newest on offer, or no newest known (GitHub down): the error stays.
        assert!(!failed_and_past(
            &run("rolled_back"),
            Some("a"),
            rel("b", before).as_ref()
        ));
        assert!(!failed_and_past(&run("failed"), Some("a"), None));
        // An older release picked with Install failed: the newest came before the run, so it stays.
        assert!(!failed_and_past(
            &run("failed"),
            Some("a"),
            rel("c", before).as_ref()
        ));
        // A release published after the run, or the build runs now: the old error goes.
        assert!(failed_and_past(
            &run("rolled_back"),
            Some("a"),
            rel("c", after).as_ref()
        ));
        assert!(failed_and_past(
            &run("failed"),
            Some("b"),
            rel("b", before).as_ref()
        ));
        // Runs that did not fail are never dropped here.
        for s in ["queued", "running", "done"] {
            assert!(!failed_and_past(
                &run(s),
                Some("b"),
                rel("c", after).as_ref()
            ));
        }
    }

    #[test]
    fn release_notes_are_kept_by_tag_without_drafts_or_empty_texts() {
        let r = json!([
            {"tag_name": "v2.0.4", "body": "## Brim v2.0.4"},
            {"tag_name": "v2.0.3", "body": " "},
            {"tag_name": "v2.0.5", "body": "draft", "draft": true},
            {"tag_name": "nightly", "body": "x"},
            {"tag_name": "v1.0.0", "body": "a".repeat(MAX_NOTES + 5)}
        ]);
        let n = notes_by_tag(&r);
        assert_eq!(n.len(), 2);
        assert_eq!(n["v2.0.4"], "## Brim v2.0.4");
        assert_eq!(n["v1.0.0"].len(), MAX_NOTES);
    }

    /// Runs only on a scratch Postgres. `POST /api/update` makes the host pull and start new code:
    /// only the bot owner, after 2FA, with an updater online that reports its commit, for one of
    /// the published builds, one run at a time.
    #[tokio::test]
    async fn start_needs_the_bot_owner_2fa_a_new_updater_a_published_build_and_no_other_run() {
        let Some((st, mut s, _)) = crate::api::g3_handler_tests::setup(9_311_000_000).await else {
            return;
        };
        let me = 9_320_000_000 + std::process::id() as i64;
        st.discord.memo.lock().unwrap().insert(
            "/applications/@me".into(),
            (
                Instant::now() + Duration::from_secs(60),
                Some(json!({"owner": {"id": me.to_string()}})),
            ),
        );
        let sha = "ab".repeat(20);
        let start = |s: Sess| start(State(st.clone()), s, Json(Start { sha: sha.clone() }));
        let bad = |r: Res, has: &str| matches!(r, Err(ApiError::BadRequest(m)) if m.contains(has));
        // Shared tables on a scratch database: no run left active, the updater silent.
        sqlx::query(
            "update update_runs set status = 'failed' where status in ('queued', 'running')",
        )
        .execute(&st.db)
        .await
        .unwrap();
        sqlx::query("delete from updater_seen")
            .execute(&st.db)
            .await
            .unwrap();
        assert!(matches!(
            start(s.clone()).await,
            Err(ApiError::Forbidden(_))
        ));
        s.user_id = me;
        s.stepped_up = false;
        assert!(matches!(start(s.clone()).await, Err(ApiError::StepUp)));
        s.stepped_up = true;
        assert!(bad(start(s.clone()).await, "not running"));
        // An updater from before it reported its commit would pull whatever is tagged.
        sqlx::query("insert into updater_seen (at) values (now())")
            .execute(&st.db)
            .await
            .unwrap();
        assert!(bad(start(s.clone()).await, "too old"));
        // A sha a newer updater left behind, while an older one sends the heartbeat: still too old.
        sqlx::query("update updater_seen set sha = $1, sha_at = now() - interval '1 hour'")
            .bind("cd".repeat(20))
            .execute(&st.db)
            .await
            .unwrap();
        assert!(bad(start(s.clone()).await, "too old"));
        sqlx::query("update updater_seen set sha_at = now()")
            .execute(&st.db)
            .await
            .unwrap();
        // Not a published build (the list holds others, or GitHub is out of reach here): refused
        // before any lookup.
        let r = start(s.clone()).await;
        assert!(
            matches!(&r, Err(ApiError::BadRequest(m)) if m.contains("10 most recent") || m.contains("Could not list"))
        );
        let d = json!({"bot": format!("sha256:{}", "0".repeat(64))});
        assert!(queue(&st, me, &sha, &d).await.is_ok());
        // A queued update sends the bot owner a security alert.
        let alert: String = sqlx::query_scalar(
            "select payload->>'text' from scheduled_jobs where kind = 'raider_notify' and payload->>'user' = $1 order by id desc limit 1",
        )
        .bind(me.to_string())
        .fetch_one(&st.db)
        .await
        .unwrap();
        assert!(
            alert.contains("updating to build **abababa**")
                && alert.contains(&format!("<@{me}> ({me})"))
                && alert.contains("Not you?"),
            "{alert}"
        );
        let fixed: String = sqlx::query_scalar(
            "select payload->>'fixed' from scheduled_jobs where kind = 'raider_notify' and payload->>'user' = $1 order by id desc limit 1",
        )
        .bind(me.to_string())
        .fetch_one(&st.db)
        .await
        .unwrap();
        assert_eq!(fixed, "update");
        assert!(bad(queue(&st, me, &sha, &d).await, "already running"));
        sqlx::query("delete from update_runs where requested_by = $1")
            .bind(me)
            .execute(&st.db)
            .await
            .unwrap();
        // The updater sends no heartbeat while it runs an update. Just after an update its last
        // heartbeat is minutes old, and it is still running, with its commit.
        sqlx::query("update updater_seen set at = now() - interval '5 minutes', sha_at = now() - interval '5 minutes'")
            .execute(&st.db)
            .await
            .unwrap();
        // `ended`: how long ago the run ended (None: not ended).
        let ran = |status: &'static str, ended: Option<&'static str>| {
            let st = st.clone();
            async move {
                sqlx::query("delete from update_runs where requested_by = $1")
                    .bind(me)
                    .execute(&st.db)
                    .await
                    .unwrap();
                sqlx::query(
                    "insert into update_runs (requested_by, status, step, step_started_at, finished_at)
                     values ($1, $2, 4, now() - interval '6 minutes', now() - $3::interval)",
                )
                .bind(me)
                .bind(status)
                .bind(ended)
                .execute(&st.db)
                .await
                .unwrap();
                updater(&st).await.unwrap()
            }
        };
        let with_sha = Some("cd".repeat(20));
        assert_eq!(
            ran("done", Some("10 seconds")).await,
            (true, with_sha.clone())
        );
        assert_eq!(ran("running", None).await, (true, with_sha.clone()));
        // An updater that is really gone: an old heartbeat and no recent run.
        assert!(!ran("done", Some("10 minutes")).await.0);
        // A run left running by an updater that never came back: only for the longest step time.
        ran("running", None).await;
        sqlx::query("update update_runs set step_started_at = now() - interval '1 hour' where requested_by = $1")
            .bind(me)
            .execute(&st.db)
            .await
            .unwrap();
        assert!(!updater(&st).await.unwrap().0);
        sqlx::query("delete from update_runs where requested_by = $1")
            .bind(me)
            .execute(&st.db)
            .await
            .unwrap();
        sqlx::query("delete from updater_seen")
            .execute(&st.db)
            .await
            .unwrap();
    }

    #[test]
    fn a_failed_github_call_says_why() {
        use reqwest::StatusCode as S;
        let limit = why(Some(S::FORBIDDEN), Some(1_700_000_000), Some("0"), false);
        assert!(
            limit.contains("hourly limit")
                && limit.contains("22:13 UTC")
                && limit.contains("GITHUB_TOKEN")
        );
        assert!(why(Some(S::TOO_MANY_REQUESTS), None, None, false).contains("hourly limit"));
        assert_eq!(
            why(Some(S::FORBIDDEN), None, Some("12"), false),
            "GitHub answered 403"
        );
        assert!(why(None, None, None, has_token()).contains("could not connect"));
    }

    #[test]
    fn builds_and_side_files_come_from_github_answers() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let c = "c".repeat(40);
        let ok = "success";
        let runs = json!({"workflow_runs": [
            // A cancelled or running build is not published.
            {"display_title": format!("Release v1.2.0 at {c}"), "created_at": "3", "conclusion": "cancelled"},
            {"display_title": format!("Release v1.2.0 at {c}"), "created_at": "3", "conclusion": null},
            {"display_title": format!("Release v1.1.0 at {b}"), "created_at": "2", "conclusion": ok},
            // A re-run publishes the same release again; a build of main from before releases is none.
            {"display_title": format!("Release v1.1.0 at {b}"), "created_at": "1", "conclusion": ok},
            {"display_title": format!("Images for {c}"), "created_at": "1", "conclusion": ok},
            {"display_title": "Images", "created_at": "0", "conclusion": ok},
            {"display_title": format!("Release v1.0.0 at {a}"), "created_at": "0", "conclusion": ok},
        ]});
        let v = runs_to_builds(&runs);
        assert_eq!(
            v,
            vec![
                json!({"sha": b, "version": "v1.1.0", "at": "2"}),
                json!({"sha": a, "version": "v1.0.0", "at": "0"})
            ]
        );
        // A re-run of an older release is listed after the higher one.
        let rerun = json!({"workflow_runs": [
            {"display_title": format!("Release v1.9.0 at {a}"), "created_at": "5", "conclusion": ok},
            {"display_title": format!("Release v1.10.0 at {b}"), "created_at": "4", "conclusion": ok},
        ]});
        let order: Vec<Value> = runs_to_builds(&rerun)
            .iter()
            .map(|x| x["version"].clone())
            .collect();
        assert_eq!(order, [json!("v1.10.0"), json!("v1.9.0")]);
        // Only the releases GHCR still keeps.
        let many: Vec<Value> = (0..12)
            .map(|i| json!({"display_title": format!("Release v1.{i}.0 at {i:040x}"), "conclusion": ok}))
            .collect();
        assert_eq!(runs_to_builds(&json!({"workflow_runs": many})).len(), KEPT);

        let f = |status: &str, files: &[&str]| json!({"status": status, "files": files.iter().map(|f| json!({"filename": f})).collect::<Vec<_>>()});
        assert_eq!(
            side_changes(&f("ahead", &["README.md", "docker-compose.yml"])),
            Some(vec!["docker-compose.yml"])
        );
        assert_eq!(
            side_changes(&f("behind", &["scripts/updater.sh"])),
            Some(vec![])
        );
        let many: Vec<String> = (0..300).map(|i| format!("f{i}")).collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        assert_eq!(side_changes(&f("ahead", &many)), None);

        // The record must name this image's package, this digest and the Images workflow on main.
        use base64::Engine;
        let hex = "0a".repeat(32);
        let rec_in = |repo: &str, name: &str, path: &str| {
            let st = json!({"subject": [{"name": name, "digest": {"sha256": hex}}],
                "predicate": {"buildDefinition": {"externalParameters": {"workflow": {
                    "repository": repo, "path": path, "ref": "refs/heads/main"}}}}});
            let p = base64::engine::general_purpose::STANDARD.encode(st.to_string());
            json!({"attestations": [{"bundle": {"dsseEnvelope": {"payload": p}}}]})
        };
        let rec = |name: &str, path: &str| rec_in("https://github.com/thomkr01/Brim", name, path);
        let d = format!("sha256:{hex}");
        // Only Brim: builds of the old repository (under either image name) and of any other
        // repository do not count.
        let img = "ghcr.io/thomkr01/brim-bot";
        let wf = ".github/workflows/images.yml";
        for name in [img, "ghcr.io/thomkr01/tommybot-bot"] {
            let old = rec_in("https://github.com/thomkr01/TommyBot", name, wf);
            assert!(!attests(&old, name, &d));
        }
        assert!(!attests(
            &rec_in("https://github.com/thomkr01/other", img, wf),
            img,
            &d
        ));
        assert!(!attests(
            &rec_in("https://github.com/someone/Brim", img, wf),
            img,
            &d
        ));
        let ok = rec(img, wf);
        assert!(attests(&ok, img, &d));
        assert!(!attests(&ok, "ghcr.io/thomkr01/brim-dashboard", &d));
        assert!(!attests(&ok, "ghcr.io/thomkr01/tommybot-bot", &d));
        assert!(!attests(&ok, img, &format!("sha256:{}", "1b".repeat(32))));
        assert!(!attests(&rec(img, ".github/workflows/other.yml"), img, &d));
        assert!(!attests(&json!({"attestations": []}), img, &d));
        // Not set: the Brim names.
        assert_eq!(package("bot"), "thomkr01/brim-bot");
        assert!(api("pulls/1").starts_with("https://api.github.com/repos/thomkr01/Brim/"));

        assert!(is_digest(&format!("sha256:{}", "0a".repeat(32))));
        assert!(!is_digest(&format!("sha256:{}", "0A".repeat(32))));
        assert!(!is_digest("sha256:abc"));
    }

    #[test]
    fn estimate_averages_finished_runs_per_step() {
        assert_eq!(estimate(&[]), DEFAULT_STEPS.to_vec());
        let runs = [vec![1, 40, 8, 6, 17], vec![3, 80, 12, 6, 17]];
        assert_eq!(estimate(&runs), vec![2, 60, 10, 6, 17]);
        // A step that took under a second still counts as one, so progress never divides by zero.
        assert_eq!(estimate(&[vec![0, 0, 0, 0, 0]]), vec![1; 5]);
    }

    #[test]
    fn changes_lists_pull_requests_and_plain_commits_newest_first() {
        let long = "x".repeat(300);
        let m = |msg: String| json!({"parents": [{}, {}], "commit": {"message": msg}});
        let p = |msg: String| json!({"parents": [{}], "commit": {"message": msg}});
        let c = json!({"total_commits": 8, "commits": [
            m("Merge pull request #7 from a/b\n\nFirst thing".into()),
            p("  a plain commit  \n\nbody not listed".into()),
            // A branch commit with a merge's words is not a merge: a plain commit.
            p("Merge pull request #1 from x/y\n\nfake".into()),
            m(format!("Merge pull request #9 from a/c\n\n{long}")),
            m("Merge pull request #10 from a/d".into()),
            // A merge that is not a pull request, and a commit with no subject: not listed.
            m("Merge branch 'x'".into()),
            p("\n\nbody only".into()),
            p(long.clone()),
        ]});
        let ch = changes(&c);
        assert_eq!(ch.len(), 6);
        // A plain commit: its subject, capped, and no pull request number.
        assert_eq!(ch[0]["what"].as_str().unwrap().len(), 200);
        assert!(ch[0].get("pr").is_none());
        assert_eq!(
            (ch[1]["pr"].clone(), ch[1]["what"].clone()),
            (json!(10), json!(""))
        );
        assert_eq!(ch[2]["what"].as_str().unwrap().len(), 200);
        assert_eq!(
            (ch[3]["pr"].clone(), ch[3]["what"].clone()),
            (Value::Null, json!("Merge pull request #1 from x/y"))
        );
        assert_eq!(
            (ch[4]["pr"].clone(), ch[4]["what"].clone()),
            (Value::Null, json!("a plain commit"))
        );
        assert_eq!(
            (ch[5]["pr"].clone(), ch[5]["what"].clone()),
            (json!(7), json!("First thing"))
        );
        // A list GitHub cut short would miss the newest: none then.
        let mut cut = c.clone();
        cut["total_commits"] = json!(300);
        assert!(changes(&cut).is_empty());
    }

    #[test]
    fn squash_commits_are_listed_and_split_per_build() {
        let q =
            |sha: &str, msg: &str| json!({"sha": sha, "parents": [{}], "commit": {"message": msg}});
        let c = json!({"total_commits": 4, "commits": [
            q("a", "Fix one (#5)\n\nbody"), q("b", "plain commit"),
            q("c", "Fix two (#6)"), q("d", "Fix three (#7)")]});
        assert_eq!(
            changes(&c)
                .iter()
                .map(|x| x["pr"].as_u64())
                .collect::<Vec<_>>(),
            [Some(7), Some(6), None, Some(5)]
        );
        let per = changes_per_build(&c, &["d", "b"]);
        assert_eq!(per["b"].len(), 2);
        assert_eq!(per["b"][0]["what"], "plain commit");
        assert_eq!(per["b"][1]["what"], "Fix one");
        assert_eq!(
            per["d"]
                .iter()
                .map(|x| x["pr"].as_u64())
                .collect::<Vec<_>>(),
            [Some(7), Some(6)]
        );
    }
}
