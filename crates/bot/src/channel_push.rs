//! Runs a queued Channel Setup push (job `channel_push`, heavy lane) with the bot's one Discord
//! client and rate limiter. Protection goes first: before each step the push pauses while the
//! server is under attack or a protection or priority job runs, and gives its place back. A pause,
//! a restart or a passing error goes on later from what is left: the server is read again, the
//! checks run again, and each change whose target was deleted is cancelled and named.
use anyhow::Result;
use brim_core::{
    change_log,
    jobs::{self, Job},
    permits::Level,
    push::{
        channels::{outline, what, world_of, Step},
        layout,
        live::{backup_image, live_from, live_image, Reads},
        run,
    },
};
use brim_logging::{embed::BLUE, Log};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    sync::Mutex,
    time::{Duration, Instant},
};
use twilight_http::request::{Method, RequestBuilder};
use twilight_http_ratelimiting::pace;
use twilight_model::{
    channel::message::AllowedMentions,
    id::{marker::GuildMarker, Id},
};

use crate::app::{now_secs, App};

pub(crate) use run::KIND;

/// The job gave itself back for later without a counted try: a pause, a long Discord wait or a
/// long run. The scheduler leaves the row as it is.
#[derive(Debug)]
pub(crate) struct Held;

impl std::fmt::Display for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("held for later")
    }
}

impl std::error::Error for Held {}

/// How long a pause waits before it looks again.
const PAUSE_SECS: i32 = 15;
/// A push gives its place back after this long, so it stays inside the heavy lane's limit and other
/// servers get their turn; it goes on from the next step.
/// Short, so four servers that push never hold the heavy lane's places from other servers' backup
/// loads and member walks for long (the run goes on at once if nothing else waits).
const SLICE: Duration = Duration::from_secs(3 * 60);
/// A Discord wait up to this long is waited in place; a longer one gives the place back.
const WAIT_HERE: f64 = 30.0;
/// A step's call comes back when Discord holds it for longer than this, so that a protection or a
/// Stop is seen during the wait.
const STEP_WAIT: Duration = Duration::from_secs(3);
/// A Discord wait longer than this stops the push (owner decision 2026-12-05).
const WAIT_MAX: f64 = 3600.0;

/// Jobs that go before a push of the same server: protection (the one list in `jobs`, as the
/// claim order uses it) and the dashboard actions that take priority.
fn before() -> Vec<&'static str> {
    [
        jobs::PROTECT.as_slice(),
        jobs::URGENT.as_slice(),
        &["backup_load", "staff_role_off"],
    ]
    .concat()
}

/// Channels and roles deleted in Discord while a push of their server runs, from the gateway
/// events: the push checks them before each step without asking Discord. Only servers with a
/// running push have an entry.
static GONE: Mutex<Option<HashMap<u64, HashSet<u64>>>> = Mutex::new(None);

fn gone() -> std::sync::MutexGuard<'static, Option<HashMap<u64, HashSet<u64>>>> {
    GONE.lock().unwrap_or_else(|e| e.into_inner())
}

/// A channel or role delete event: noted when a push of that server runs.
pub(crate) fn deleted(guild: u64, id: u64) {
    if let Some(s) = gone().as_mut().and_then(|m| m.get_mut(&guild)) {
        s.insert(id);
    }
}

/// Watches the deletes of one server while its push runs; forgets them when the run ends.
struct Watch(u64);

impl Watch {
    fn new(guild: u64) -> Watch {
        gone()
            .get_or_insert_with(HashMap::new)
            .insert(guild, HashSet::new());
        Watch(guild)
    }

    /// The ids deleted since the last read, which the next read takes in.
    fn any(&self, ids: &[u64]) -> bool {
        gone()
            .as_ref()
            .and_then(|m| m.get(&self.0))
            .is_some_and(|s| ids.iter().any(|i| s.contains(i)))
    }

    fn clear(&self) {
        if let Some(s) = gone().as_mut().and_then(|m| m.get_mut(&self.0)) {
            s.clear();
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if let Some(m) = gone().as_mut() {
            m.remove(&self.0);
        }
    }
}

/// Why the push must wait now, or None when the server is safe. Protection first (owner decision
/// 2026-12-05): the one rule `crate::protecting::now`, then Staff role off, and the dashboard
/// actions that hold the draft lock (Roll back, Auto Setup, "+ New channel").
async fn paused(app: &App, gid: Id<GuildMarker>) -> Result<Option<&'static str>> {
    if let Some(why) = crate::protecting::now(app, gid).await? {
        return Ok(Some(why.text()));
    }
    let guild = gid.get() as i64;
    let before: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM scheduled_jobs WHERE guild_id = $1 AND kind = ANY($2)
         AND NOT (kind = 'lock' AND payload->>'kind' IN ('channel', 'c')))",
    )
    .bind(guild)
    .bind(before())
    .fetch_one(&app.pool)
    .await?;
    if before {
        return Ok(Some("a job that goes first"));
    }
    // The dashboard's draft lock: a try in a transaction that ends at once, so it is never held.
    let mut tx = app.pool.begin().await?;
    let free: bool = sqlx::query_scalar(
        "SELECT pg_try_advisory_xact_lock(hashtextextended('channel_drafts:' || $1, 0))",
    )
    .bind(guild)
    .fetch_one(&mut *tx)
    .await?;
    tx.rollback().await?;
    Ok((!free).then_some("a dashboard change that goes first"))
}

/// Gives the job back for `secs` without a counted try.
async fn hold(app: &App, job: &Job, secs: i32) -> Result<()> {
    jobs::retry(&app.pool, job.id, secs, false).await?;
    Err(Held.into())
}

/// One raw call through the bot's client, so the one rate limiter sees it.
pub(crate) async fn call(
    app: &App,
    method: Method,
    path: String,
    body: Option<&Value>,
) -> Result<Value> {
    let mut b = RequestBuilder::raw(method, path);
    if let Some(body) = body {
        b = b.json(body);
    }
    let bytes = app.http.request::<()>(b.build()?).await?.bytes().await?;
    Ok(serde_json::from_slice(&bytes).unwrap_or_default())
}

fn method(m: &str) -> Method {
    match m {
        "POST" => Method::Post,
        "PATCH" => Method::Patch,
        "PUT" => Method::Put,
        "DELETE" => Method::Delete,
        _ => Method::Get,
    }
}

/// The wait in seconds Discord asked for.
fn rate_wait(e: &anyhow::Error) -> Option<f64> {
    crate::http_err::held(e).map(|l| l.0.as_secs_f64())
}

/// The server as Channel Setup reads it, with the bot's own client.
pub(crate) async fn read(app: &App, guild: i64) -> Result<Reads> {
    let get = |p: String| call(app, Method::Get, p, None);
    let me = app.me.get().to_string();
    let (g, roles, channels, member) = tokio::try_join!(
        get(format!("guilds/{guild}")),
        get(format!("guilds/{guild}/roles")),
        get(format!("guilds/{guild}/channels")),
        get(format!("guilds/{guild}/members/{me}")),
    )?;
    let mine = member["roles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str().map(String::from))
        .collect();
    Ok(Reads {
        g,
        roles,
        channels,
        me,
        mine,
    })
}

/// A read that failed. A rate limit is no failure: the job waits as Discord asks, as for the steps.
async fn read_failed(
    app: &App,
    gid: Id<GuildMarker>,
    job: &Job,
    by: &[u64],
    e: anyhow::Error,
) -> Result<()> {
    match rate_wait(&e) {
        Some(t) if t > WAIT_MAX => {
            stop_too_long(app, gid, by, t).await;
            Ok(())
        }
        Some(t) => hold(app, job, (t.ceil() as i32).max(1)).await,
        None => Err(e),
    }
}

/// Stops a push that Discord holds back for longer than [`WAIT_MAX`].
async fn stop_too_long(app: &App, gid: Id<GuildMarker>, by: &[u64], secs: f64) {
    let hours = (secs / 3600.0).ceil();
    let why = format!("Discord asked Brim to wait {hours} hours; push again later");
    stop(app, gid, by, "stopped", &why).await;
}

/// Shows the push as paused and gives the job back (an `Err` of [`Held`]) while [`paused`] says
/// it must wait.
async fn pause_if_protected(app: &App, gid: Id<GuildMarker>, job: &Job) -> Result<()> {
    let Some(why) = paused(app, gid).await? else {
        return Ok(());
    };
    let state = json!({"phase": "paused", "why": why});
    run::set_state(&app.pool, gid.get() as i64, state).await?;
    hold(app, job, PAUSE_SECS).await
}

/// The bot has no page titles: a text that names a setting says "a Brim setting", never its key.
fn titles(_: &str) -> Option<String> {
    Some("a Brim setting".into())
}

/// Everyone whose changes the push holds: who pressed last (`by`) and the others (`also`).
pub(crate) fn pressers(p: &Value) -> Vec<u64> {
    crate::scheduler::id_of(p, "by")
        .into_iter()
        .chain(
            p["also"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok())),
        )
        .collect()
}

/// "<@a>, <@b>" for History.
fn named(ids: &[u64]) -> String {
    ids.iter()
        .map(|u| format!("<@{u}>"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A History line, posted also to the log channel its text goes to (`brim_core::change_log`), as the
/// dashboard posts its change lines (`log_change`).
pub(crate) async fn history(app: &App, guild: i64, by: i64, text: &str) {
    run::history(&app.pool, guild, by, text).await;
    if !change_log::warns(text, change_log::Saved::No) {
        return;
    }
    let logging = change_log::logging(&app.pool, guild).await;
    let Some(ch) = change_log::channel(&logging) else {
        return;
    };
    // Nothing sends the line again, so it waits as long as Discord says.
    if let Err(e) = pace::hand_back(Duration::MAX, post(app, guild, ch, text)).await {
        tracing::warn!(?e, guild, "channel push log not sent");
    }
}

/// What a server with a picked Config changes channel is told once.
const NOTICE: &str = "From now on, only changes that can weaken the protection of your server are posted here. You find every change on the History page of the dashboard.";

/// Job [`change_log::NOTICE_JOB`]: posts [`NOTICE`] in the picked channel, if it is still picked.
pub(crate) async fn change_log_notice(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    let guild = gid.get() as i64;
    let logging = change_log::logging(&app.pool, guild).await;
    let Some(ch) = logging["config_changes"].as_str() else {
        return Ok(());
    };
    match post(app, guild, ch, NOTICE).await {
        // The channel is gone, or Brim may not post in it: nothing was posted there before either.
        Err(e) if crate::http_err::gone_any(&e) || crate::http_err::forbidden_any(&e) => Ok(()),
        r => r,
    }
}

/// Posts `text` as a change line in the channel `ch`, unless that is public.
async fn post(app: &App, guild: i64, ch: &str, text: &str) -> Result<()> {
    let Some(ch) = ch.parse().ok().and_then(Id::new_checked) else {
        return Ok(());
    };
    let gid = Id::new(guild as u64);
    // Never where every member can read it, as every log.
    if crate::events::public(app, gid, ch).await? {
        tracing::warn!(guild, "change line skipped: the channel is public");
        return Ok(());
    }
    let log = Log::new("Configuration Changed", BLUE).text(text).time();
    let embed = crate::events::framed_log(app, gid, "log.config_changes", log).await;
    app.http
        .create_message(ch)
        .embeds(&[embed])
        .allowed_mentions(Some(&AllowedMentions::default()))
        .await?;
    Ok(())
}

/// Ends the push with every change kept, the reason on the page and in History.
pub(crate) async fn stop(app: &App, gid: Id<GuildMarker>, by: &[u64], phase: &str, why: &str) {
    let guild = gid.get() as i64;
    let state = json!({"phase": phase, "why": why, "until": null});
    if let Err(e) = run::end(&app.pool, guild, false, state).await {
        tracing::warn!(?e, guild, "ending a channel push failed");
    }
    let who = by.first().copied().unwrap_or_default() as i64;
    let text = format!("{} channel setup push stopped: {why}", named(by));
    history(app, guild, who, &text).await;
}

/// Takes `cancelled` out of the push: `sent` is its copy without them. A cancelled change leaves
/// the live draft too, unless it was edited after the press. Names them on the page and in
/// History. False when the push ended meanwhile.
async fn cancel(
    app: &App,
    guild: i64,
    s: &run::Sending,
    sent: &brim_core::push::channels::Draft,
    cancelled: &[String],
    by: &[u64],
) -> Result<bool> {
    let kept = run::update(&app.pool, guild, |sent_now, live| {
        live.items
            .retain(|k, it| sent.items.contains_key(k) || sent_now.items.get(k) != Some(it));
        live.roles
            .retain(|k, r| sent.roles.contains_key(k) || sent_now.roles.get(k) != Some(r));
        *sent_now = sent.clone();
        true
    })
    .await?;
    if !kept {
        return Ok(false);
    }
    let mut list: Vec<Value> = s.state["cancelled"].as_array().cloned().unwrap_or_default();
    list.extend(cancelled.iter().map(|c| json!(c)));
    run::set_state(&app.pool, guild, json!({"cancelled": list})).await?;
    let text = format!(
        "{} channel setup push: cancelled what no longer applies: {}",
        named(by),
        cancelled.join("; ")
    );
    history(app, guild, s.by, &text).await;
    Ok(true)
}

/// A backup load or a panic restore rewrote the server (`backup::restore`): a push that waits or
/// runs keeps only its new channels and roles; every other change is cancelled and named (owner
/// decision 2026-12-05: what no longer applies is cancelled). `names` are the server's names
/// before the load.
pub(crate) async fn after_load(
    app: &App,
    gid: Id<GuildMarker>,
    names: &HashMap<u64, String>,
) -> Result<()> {
    let guild = gid.get() as i64;
    let Some(s) = run::sending(&app.pool, guild).await? else {
        return Ok(());
    };
    let mut sent = s.sent.clone();
    let cancelled = run::cancel_loaded(&mut sent, names);
    if !cancelled.is_empty() {
        let by: Vec<u64> = vec![s.by as u64];
        cancel(app, guild, &s, &sent, &cancelled, &by).await?;
    }
    Ok(())
}

/// The job: sends the changes left, from the last step done. A read that Discord holds for longer
/// than [`WAIT_HERE`] gives the place back ([`read_failed`]).
pub(crate) async fn job(app: &App, gid: Id<GuildMarker>, job: &Job) -> Result<()> {
    let run = push(app, gid, job);
    let r = pace::hand_back(Duration::from_secs_f64(WAIT_HERE), run).await;
    // Also after a held or stopped run: its channels are there.
    move_settings(app, gid).await;
    r
}

/// The settings that named a deleted channel name the one a Discard of Edit in Discord made in its
/// place, as after a restore.
async fn move_settings(app: &App, gid: Id<GuildMarker>) {
    let guild = gid.get() as i64;
    let r = async {
        let made = run::made_again(&app.pool, guild).await?;
        if !made.is_empty() {
            crate::relink::made_again(app, gid, &made).await;
            run::settings_moved(&app.pool, guild, &made).await?;
        }
        anyhow::Ok(())
    };
    if let Err(e) = r.await {
        tracing::warn!(?e, %gid, "moving settings to the channels of a push failed");
    }
}

async fn push(app: &App, gid: Id<GuildMarker>, job: &Job) -> Result<()> {
    let guild = gid.get() as i64;
    // A queued push takes the draft as it is when its turn comes: edits made while it waited join
    // it (owner decision 2026-12-05), with their editors in the payload read here. Once per job, so
    // a Stop is not undone by the next look. A job cancelled on the dashboard takes nothing.
    let Some(taken) = run::take(&app.pool, guild, job.id).await? else {
        return Ok(());
    };
    if !taken.mine {
        // Another push of this server was held for later and runs again soon: this one waits. Not
        // dropped when that push ended just now: the next look takes the draft. A job that took
        // the draft before and was stopped has nothing left to do.
        if !run::pushing(&app.pool, guild).await? && run::owns(&app.pool, guild, job.id).await? {
            return Ok(());
        }
        return hold(app, job, PAUSE_SECS).await;
    }
    let payload = taken.payload;
    // An editor who joined after the claim is checked too, as everyone it holds.
    if payload != job.payload && !allowed(app, gid, &payload).await? {
        let why = "a person whose change it holds is no longer Owner or Extra Owner";
        stop(app, gid, &pressers(&payload), "stopped", why).await;
        return Ok(());
    }
    let by = pressers(&payload);
    let watch = Watch::new(gid.get());
    let begun = Instant::now();
    // Names of the last read, for changes whose target is gone before the next one.
    let mut names: HashMap<u64, String> = HashMap::new();
    // Reads again because Discord said a target is gone. A fresh read cancels what is gone, so a
    // third "gone" in a row is no deleted target: the push stops and does not loop.
    let mut rereads = 0;
    'read: loop {
        let Some(s) = run::sending(&app.pool, guild).await? else {
            // Cancelled or stopped on the dashboard: nothing to send.
            return Ok(());
        };
        pause_if_protected(app, gid, job).await?;
        let started = s.state["started"] == true;
        // The 2FA of the people who pressed is good for starting within the hour; a started push
        // may finish.
        if !started && now_secs() > s.twofa_at.min(now_secs()) + run::START_SECS {
            stop(app, gid, &by, "2fa", "Confirm with 2FA to send").await;
            return Ok(());
        }
        let config: Value = sqlx::query_scalar(
            "SELECT config FROM guild_config WHERE guild_id = $1 ORDER BY version DESC LIMIT 1",
        )
        .bind(guild)
        .fetch_optional(&app.pool)
        .await?
        .unwrap_or_else(|| json!({}));
        watch.clear();
        let reads = match read(app, guild).await {
            Ok(r) => r,
            // A rate limit is no failure: wait as Discord asks, as for the steps.
            Err(e) => return read_failed(app, gid, job, &by, e).await,
        };
        let l = live_from(&app.pool, guild, &config, reads).await?;
        let w = world_of(&app.pool, guild, app.me.get(), config, &l).await?;
        // Read before anything runs: the layout version is built on this one (after a Roll back
        // too), or not saved.
        // A create whose answer was lost (a crash, a stop or a timeout after Discord made it):
        // take the one Discord made, never make a second.
        if let Some(key) = s.state["creating"]["key"].as_str() {
            let at = s.state["creating"]["at"].as_i64().unwrap_or(i64::MAX);
            if let Some(id) = run::adopt(&s.sent, key, at, &w.channels, &w.ctx.roles) {
                run::swap(&app.pool, guild, key, &id.to_string()).await?;
            }
            run::set_state(&app.pool, guild, json!({"creating": null})).await?;
            continue 'read;
        }
        let base = layout::base(&app.pool, guild).await?;
        let mut sent = s.sent.clone();
        let cancelled = run::cancel_gone(&mut sent, &w.channels, &w.ctx.roles, &names);
        names = w
            .channels
            .iter()
            .map(|c| (c.id, c.name.clone()))
            .chain(w.ctx.roles.iter().map(|r| (r.id, r.name.clone())))
            .collect();
        if !cancelled.is_empty() && !cancel(app, guild, &s, &sent, &cancelled, &by).await? {
            return Ok(());
        }
        // The people who pressed were Owner or Extra Owner, checked again before the job ran.
        let ready = match run::check(&app.pool, &w, &l, sent, titles).await? {
            Ok(r) => r,
            Err(r) => {
                stop(app, gid, &by, "stopped", &r.text()).await;
                return Ok(());
            }
        };
        let done_before = s.state["done"].as_u64().unwrap_or(0);
        let total = done_before + ready.steps.len() as u64;
        let summary = outline(&ready.steps, &ready.tree);
        if !started && !ready.steps.is_empty() {
            // Not while locked or in panic mode: that state must not become the newest backup.
            // Taken once: a resume takes no second one.
            // The backup and "started" are one write, so a crash between them takes no second one.
            let mut image = live_image(guild, &w.raw.0, &w.raw.1);
            let keep = backup_image(&app.pool, guild, &mut image).await?;
            let mut tx = app.pool.begin().await?;
            let backup: Option<i64> = match keep {
                false => None,
                true => Some(
                    sqlx::query_scalar(
                        "INSERT INTO backups (guild_id, image) VALUES ($1, $2) RETURNING id",
                    )
                    .bind(guild)
                    .bind(sqlx::types::Json(&image))
                    .fetch_one(&mut *tx)
                    .await?,
                ),
            };
            let state = json!({"phase": "pushing", "started": true, "backup": backup, "done": 0, "total": total, "why": null});
            sqlx::query(
                "UPDATE channel_drafts SET push_state = coalesce(push_state, '{}'::jsonb) || $2
                 WHERE guild_id = $1",
            )
            .bind(guild)
            .bind(state)
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            let named_backup = backup.map_or(
                "no backup (the server is locked, in panic mode or under attack)".into(),
                |b| format!("backup #{b}"),
            );
            let text = format!(
                "{} started a channel setup push: {summary}, {named_backup}",
                named(&by)
            );
            history(app, guild, s.by, &text).await;
        }
        if !run::pin(&app.pool, guild, &ready.draft).await? {
            return Ok(());
        }
        let mut made: HashMap<String, String> = HashMap::new();
        let mut done = done_before;
        // The page shows "pushing" again after a pause or a wait; `done` is written after each step,
        // so a hold at any place goes on from the right count.
        let state =
            json!({"phase": "pushing", "done": done, "total": total, "until": null, "why": null});
        run::set_state(&app.pool, guild, state).await?;
        for step in &ready.steps {
            if begun.elapsed() > SLICE {
                return hold(app, job, 1).await;
            }
            pause_if_protected(app, gid, job).await?;
            // Stop on the dashboard (it logs who stopped it): nothing more goes out, every change
            // not sent stays.
            if !run::pushing(&app.pool, guild).await? {
                return Ok(());
            }
            // Staff locked the channel while the push ran.
            if let Some(why) = run::locked(&app.pool, guild, std::slice::from_ref(step)).await? {
                stop(app, gid, &by, "stopped", &why).await;
                return Ok(());
            }
            // A channel or role this step needs was deleted: read again, cancel what needs it.
            if watch.any(&run::needs(step)) {
                continue 'read;
            }
            // What Brim may do on the server, read for a role order.
            let mut may = 0;
            let r = match step {
                Step::RoleOrder(want) => {
                    let now = match crate::make::places(&app.http, gid, app.me).await {
                        Ok(v) => v,
                        Err(e) => return read_failed(app, gid, job, &by, e).await,
                    };
                    may = now.may;
                    run::role_order(guild, want, &made, &now.raw, &now.mine)
                }
                _ => Some(run::request(guild, step, &made)?),
            };
            if let Step::Create { key, .. } | Step::RoleCreate { key, .. } = step {
                // A margin for the clocks of Brim and Discord.
                let at = crate::automod::now_ms() - 30_000;
                let state = json!({"creating": {"key": key, "at": at}});
                run::set_state(&app.pool, guild, state).await?;
            }
            let answer = loop {
                // The roles stand in the wanted order already.
                let Some(r) = &r else { break Value::Null };
                let send = call(app, method(r.method), r.path.clone(), r.body.as_ref());
                match pace::hand_back(STEP_WAIT, send).await {
                    Ok(a) => break a,
                    Err(e) => match rate_wait(&e) {
                        // The limiter now knows the bucket: the next try waits as Discord asked.
                        Some(t) if t <= WAIT_HERE => {
                            tokio::time::sleep(Duration::from_secs_f64(t)).await;
                            // Protection that started during the wait goes first: the step was
                            // planned on the read before it.
                            pause_if_protected(app, gid, job).await?;
                            if begun.elapsed() > SLICE || !run::pushing(&app.pool, guild).await? {
                                return hold(app, job, 1).await;
                            }
                        }
                        Some(t) if t > WAIT_MAX => {
                            stop_too_long(app, gid, &by, t).await;
                            return Ok(());
                        }
                        Some(t) => {
                            let until = now_secs() + t.ceil() as i64;
                            let state = json!({"phase": "wait", "until": until});
                            run::set_state(&app.pool, guild, state).await?;
                            return hold(app, job, t.ceil() as i32).await;
                        }
                        // Deleted by hand between the check and the call.
                        None if crate::http_err::gone_any(&e) && rereads < 2 => {
                            rereads += 1;
                            continue 'read;
                        }
                        // Missing permission, a role above Brim, a refused name, a limit: the
                        // same call fails again. The rest stays for the next Push.
                        None if crate::http_err::refused(&e) => {
                            let why = match step {
                                Step::RoleOrder(_) if crate::http_err::forbidden_any(&e) => {
                                    brim_core::roles::refused(may).into()
                                }
                                _ => format!("{}: {}", what(step), crate::http_err::why(&e)),
                            };
                            stop(app, gid, &by, "stopped", &why).await;
                            return Ok(());
                        }
                        // Discord down or no answer: the job line tries again.
                        None => return Err(e.context(what(step))),
                    },
                }
            };
            match run::made(step, &answer) {
                Ok(Some((key, id))) => {
                    // Without the new id stored, a resume would make it again.
                    if !run::swap(&app.pool, guild, &key, &id).await? {
                        return Ok(());
                    }
                    run::set_state(&app.pool, guild, json!({"creating": null})).await?;
                    made.insert(key, id);
                }
                Ok(None) => {}
                Err(e) => {
                    let why = format!("{}: {e}", what(step));
                    stop(app, gid, &by, "stopped", &why).await;
                    return Ok(());
                }
            }
            done += 1;
            rereads = 0;
            run::set_state(&app.pool, guild, json!({"done": done})).await?;
            if done == done_before + 1 {
                // Once per run is enough: the next failure counts from this run on.
                run::progressed(&app.pool, job.id).await?;
            }
        }
        // A Roll back during the push made a newer layout version: read again and check against
        // it, so the push is saved on top of it.
        if layout::base(&app.pool, guild).await?.map(|b| b.0) != base.as_ref().map(|b| b.0) {
            run::set_state(&app.pool, guild, json!({"done": done})).await?;
            continue 'read;
        }
        let at = layout::Push {
            w: &w,
            l: &l,
            base,
            made: &made,
        };
        let recorded = layout::after_push(&app.pool, at, &ready.reviewed, s.by, &summary).await;
        let state =
            json!({"phase": "done", "done": done, "total": total, "until": null, "why": null});
        // Before the end takes the changes out of the draft.
        move_settings(app, gid).await;
        run::end(&app.pool, guild, true, state).await?;
        let text = format!(
            "{} pushed the channel setup: {done} of {total} step(s) done{}",
            named(&by),
            recorded.log_text()
        );
        history(app, guild, s.by, &text).await;
        return Ok(());
    }
}

/// The job line gave up after its tries (Discord kept failing): the push ends, every change stays.
pub(crate) async fn gave_up(app: &App, job: &Job, e: &anyhow::Error) {
    let why = format!("Brim stopped after errors: {}", crate::http_err::why(e));
    let gid = Id::new(job.guild_id as u64);
    end_job(app, gid, job, &why).await;
}

/// Ends job `job`'s push with every change kept. A job that never took the draft ends alone: the
/// push that runs belongs to another job.
async fn end_job(app: &App, gid: Id<GuildMarker>, job: &Job, why: &str) {
    let by = pressers(&job.payload);
    match run::owns(&app.pool, gid.get() as i64, job.id).await {
        Ok(true) => stop(app, gid, &by, "stopped", why).await,
        Ok(false) => {
            let text = format!("{} queued channel setup push dropped: {why}", named(&by));
            let who = by.first().copied().unwrap_or_default() as i64;
            history(app, gid.get() as i64, who, &text).await;
        }
        Err(e) => tracing::warn!(?e, "channel push owner read failed"),
    }
}

/// A dropped job (a person who pressed is no longer Owner or Extra Owner): the push ends, every
/// change stays.
pub(crate) async fn dropped(app: &App, gid: Id<GuildMarker>, job: &Job, why: &str) {
    end_job(app, gid, job, why).await;
}

/// Whether every person who pressed is still Owner or Extra Owner (owner decision 2026-12-05),
/// or the saver of Edit in Discord who may still use it.
pub(crate) async fn allowed(app: &App, gid: Id<GuildMarker>, p: &Value) -> Result<bool> {
    let owner = app.guild_info(gid).await?.owner;
    let ids = pressers(p);
    // An entry that names nobody fails the check; it is never skipped.
    let listed = match &p["also"] {
        Value::Null => 0,
        Value::Array(a) => a.len(),
        _ => return Ok(false),
    };
    if ids.is_empty() || ids.len() != listed + 1 {
        return Ok(false);
    }
    // The Save of Edit in Discord (`discord_edit` names the saver): the saver may still use the
    // mode (Trusted Admin and above, or the permit). The dashboard built that part of the draft
    // only from the mode's channels. Everyone else who pressed must be Owner or Extra Owner.
    let saver = p["discord_edit"]
        .as_str()
        .and_then(|s| s.parse::<u64>().ok());
    for u in ids {
        let Some(u) = Id::new_checked(u) else {
            return Ok(false);
        };
        let l = app.level(gid, owner, u).await?;
        let ok = matches!(l, Level::Owner | Level::ExtraOwner)
            || (saver == Some(u.get()) && (l.immune() || l.has(brim_core::discord_edit::PERM)));
        if !ok {
            return Ok(false);
        }
    }
    Ok(true)
}

/// At start: a push whose job an older bot dropped ends, with every change kept.
pub(crate) async fn end_lost(app: &App) {
    match run::end_lost(&app.pool).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(n, "channel pushes without a job ended"),
        Err(e) => tracing::warn!(?e, "ending lost channel pushes failed"),
    }
}

#[cfg(test)]
#[path = "channel_push_tests.rs"]
mod tests;
