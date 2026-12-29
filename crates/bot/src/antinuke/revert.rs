//! The revert of logged actions, the run that contains and reverts a nuker, and the undo of one action.
use super::{
    contain::{
        bot_contain_op, bot_role, contain_with, hide_channels_best_effort, unhide_channels,
        Applied, Contained,
    },
    enforce::Releasing,
    guards::{dangerous_given, remove_app},
    permit_roles::permit_roles_in,
    quarantine::{held, quarantine_parts, quarantined, Kind},
    report::{
        action_text, capped, cause, immune_log, mark_reported, mark_stopped, open_case, report,
        reported, reported_free, LevelUnread, UNREAD,
    },
};
use crate::{
    app::{now_secs, App},
    backup,
    events::send_log,
};
use anyhow::{Context, Result};
use brim_antinuke::{nuke_plan, plan_revert, Inverse, LogEntry, NukeStep};
use brim_core::{jobs, sections::BackupsCfg};
use brim_logging::{
    embed::{user as mention, NO, YES},
    overlay::security_log,
    LogKind,
};
use serde_json::json;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use twilight_http::request::AuditLogReason;
use twilight_model::{
    guild::Permissions,
    id::{
        marker::{GuildMarker, RoleMarker, UserMarker},
        Id,
    },
};

/// After a command rate limit breach: undoes what the actor did in the last hour, also through
/// the bot (their cases' bans and kicks), and tells staff.
pub(crate) async fn revert_breach(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    backups: &BackupsCfg,
) -> Result<()> {
    let sum = revert_actor(app, gid, actor, now_secs() - 3600, Some(backups)).await?;
    if sum.ops == 0 && sum.reinvite.is_empty() {
        return Ok(());
    }
    let reinvite = capped(sum.reinvite.iter().map(|u| format!("<@{u}>")));
    let alert = format!("{YES} **Reverted their last hour**");
    let reinvite = if reinvite.is_empty() {
        "None".into()
    } else {
        reinvite.join(" ")
    };
    let log = security_log(
        "Anti Nuke",
        "log.anti_nuke.rate_limit_reverted",
        &[
            ("by", &mention(actor.get())),
            ("alert", &alert),
            (
                "reverted",
                &format!("`{}/{}`", sum.ops - sum.failed.len(), sum.ops),
            ),
            ("reinvite", &reinvite),
        ],
    );
    send_log(app, gid.get(), LogKind::AntiNuke, log).await
}

/// Result of undoing an actor's logged actions.
#[derive(Default)]
pub(crate) struct RevertSummary {
    pub ops: usize,
    pub done: Vec<Inverse>,
    /// Steps that ran and failed; they stay unreverted for the next run or `/revert`.
    pub failed: Vec<Inverse>,
    pub reinvite: Vec<u64>,
    /// Changes made to recreate deleted channels and roles from the backups.
    pub recreated: usize,
    /// Roles and channels recreated from an older backup without their dangerous permissions.
    pub stripped: usize,
    /// Deleted channels and roles that did not come back (no backup holds them, or it failed).
    pub missing: usize,
}

/// Undoes the actor's unreverted logged actions since `since_secs` (unix seconds) and marks them reverted.
pub(crate) async fn revert_actor(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    since_secs: i64,
    filters: Option<&BackupsCfg>,
) -> Result<RevertSummary> {
    let since = since_secs;
    // Only rows read here can be marked reverted at the end: the actor's newer actions are not undone yet.
    let rows: Vec<(i64, serde_json::Value, i64, Option<i32>)> = sqlx::query_as(
        "SELECT id, inverse, EXTRACT(EPOCH FROM created_at)::BIGINT, case_no FROM action_log
         WHERE guild_id=$1 AND actor_id=$2 AND NOT reverted AND inverse IS NOT NULL AND created_at >= to_timestamp($3)
         ORDER BY id DESC",
    )
    .bind(gid.get() as i64)
    .bind(actor.get() as i64)
    .bind(since)
    .fetch_all(&app.pool)
    .await?;
    let unmarked = unmarked_rows(gid);
    let mut kept = vec![];
    for (id, inv, at, case_no) in rows {
        if unmarked.contains(&id) {
            continue;
        }
        // An old row must not lift a ban or timeout made after it (the dashboard's rule):
        // left out, so it is not marked reverted either.
        match serde_json::from_value::<Inverse>(inv.clone()) {
            Ok(Inverse::Unban { user } | Inverse::Untimeout { user, .. }) => {
                let g = gid.get() as i64;
                if !brim_core::cases::lift_current(&app.pool, g, id, user as i64, case_no).await? {
                    continue;
                }
            }
            // Banning again after the actor's unban: only while that unban is the last word.
            Ok(Inverse::Ban { user, .. })
                if !reban_ok(app, gid, id, user, actor.get() as i64).await? =>
            {
                continue;
            }
            _ => {}
        }
        kept.push((id, inv, at));
    }
    let rows = kept;
    // A row whose inverse does not parse can never be undone, so it counts as handled.
    let read: Vec<(i64, Option<Inverse>)> = rows
        .iter()
        .map(|(id, inv, _)| (*id, serde_json::from_value(inv.clone()).ok()))
        .collect();
    // Newest first by id: `at` is whole seconds, and two renames in one second must put the
    // older name back last.
    let log: Vec<LogEntry> = rows
        .into_iter()
        .filter_map(|(_, inv, at)| {
            Some(LogEntry {
                actor: actor.get(),
                at,
                inverse: serde_json::from_value(inv).ok()?,
                reverted: false,
            })
        })
        .collect();
    let mut plan = plan_revert(&log, actor.get(), since);
    // The bot's own quarantines and cleared bot roles stay: reverting them would free a nuker.
    if actor == app.me {
        plan.ops.retain(|op| !bot_contain_op(op));
    }
    // The actor's oldest name and icon rows in the window, reverted or not: a late rerun that read
    // only newer renames still ends on the name before the first one.
    let firsts: Vec<(serde_json::Value,)> = sqlx::query_as(
        "SELECT DISTINCT ON (inverse->>'op') inverse FROM action_log
         WHERE guild_id=$1 AND actor_id=$2 AND inverse->>'op' IN ('guild_name','guild_icon')
           AND created_at >= to_timestamp($3)
         ORDER BY inverse->>'op', id",
    )
    .bind(gid.get() as i64)
    .bind(actor.get() as i64)
    .bind(since)
    .fetch_all(&app.pool)
    .await?;
    let firsts: Vec<Inverse> = firsts
        .into_iter()
        .filter_map(|(v,)| serde_json::from_value(v).ok())
        .collect();
    brim_antinuke::settle_guild(&mut plan.ops, &firsts);
    if let Some(f) = filters {
        plan.ops.retain(|op| match op {
            Inverse::DeleteRole { .. } => f.restore && f.delete_roles,
            Inverse::DeleteChannel { .. } => f.restore && f.delete_channels,
            Inverse::DeleteWebhook { .. } => f.restore && f.delete_webhooks,
            _ => true,
        });
    }
    // Deleted channels and roles have no logged inverse; they come back from the latest backup.
    // Read before any inverse runs: a failed read after them would leave them all unmarked.
    let gone: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT id, target_id FROM action_log WHERE guild_id=$1 AND actor_id=$2 AND NOT reverted
         AND action IN ('ChannelDelete','RoleDelete') AND target_id IS NOT NULL AND created_at >= to_timestamp($3)",
    )
    .bind(gid.get() as i64)
    .bind(actor.get() as i64)
    .bind(since)
    .fetch_all(&app.pool)
    .await?;
    let gone: Vec<(i64, i64)> = gone
        .into_iter()
        .filter(|g| !unmarked.contains(&g.0))
        .collect();
    let mut failed = vec![];
    for op in &plan.ops {
        // Already undone (a revert cut off by a restart runs again) or the target is gone.
        match run_inverse(app, gid, op).await {
            Err(e) if !crate::http_err::gone_any(&e) => {
                tracing::warn!(?e, ?op, "revert step failed");
                failed.push(op.clone());
            }
            _ => {}
        }
    }
    // The verification channel Brim already made again is not made a second time.
    let targets: std::collections::HashSet<u64> = gone
        .iter()
        .map(|g| g.1 as u64)
        .filter(|id| !crate::verify::deleted::remade(*id))
        .collect();
    let back = if targets.is_empty() {
        Default::default()
    } else {
        backup::recreate(app, gid, &targets, filters)
            .await
            .unwrap_or_else(|e| {
                tracing::warn!(?e, "recreating deleted objects failed");
                Default::default()
            })
    };
    // Failed, filtered out or not recreated stays unreverted, for the next run or `/revert`.
    let ids: Vec<i64> = read
        .iter()
        .filter(|(_, inv)| inv.as_ref().is_none_or(|i| undone(i, &plan.ops, &failed)))
        .map(|r| r.0)
        .chain(
            gone.iter()
                .filter(|g| back.back.contains(&(g.1 as u64)))
                .map(|g| g.0),
        )
        .collect();
    // The work is done: a failed mark must not fail the run, or its retry would recreate the
    // deleted objects again. The rows are kept in memory and marked with the next run.
    let all: Vec<i64> = ids.iter().chain(&unmarked).copied().collect();
    let marked = sqlx::query("UPDATE action_log SET reverted = true WHERE id = ANY($1)")
        .bind(&all)
        .execute(&app.pool)
        .await;
    note_unmarked(gid, &all, marked.is_err());
    if let Err(e) = marked {
        tracing::warn!(?e, "marking reverted rows failed; kept in memory");
    }
    let ops = plan.ops.len();
    // Only the steps that ran: the nuke case and its report must not count a failed one as undone.
    plan.ops.retain(|op| !failed.contains(op));
    Ok(RevertSummary {
        ops,
        done: plan.ops,
        failed,
        reinvite: plan.reinvite,
        recreated: back.changes,
        stripped: back.stripped,
        missing: targets.iter().filter(|t| !back.back.contains(t)).count(),
    })
}

/// (guild, action_log id) reverted but not marked in the database (the UPDATE failed).
/// shortcut: in memory, so a restart before the next successful mark forgets them; persist if
/// that ever matters.
static UNMARKED: std::sync::LazyLock<std::sync::Mutex<HashMap<(u64, i64), Instant>>> =
    std::sync::LazyLock::new(Default::default);

fn unmarked_rows(gid: Id<GuildMarker>) -> Vec<i64> {
    let mut all = UNMARKED.lock().unwrap_or_else(|p| p.into_inner());
    all.retain(|_, at| at.elapsed() < Duration::from_secs(86_400));
    all.keys()
        .filter(|k| k.0 == gid.get())
        .map(|k| k.1)
        .collect()
}

/// Keeps `ids` as unmarked when `failed`, or forgets them once they are marked.
fn note_unmarked(gid: Id<GuildMarker>, ids: &[i64], failed: bool) {
    let mut all = UNMARKED.lock().unwrap_or_else(|p| p.into_inner());
    for &id in ids {
        if failed {
            all.insert((gid.get(), id), Instant::now());
        } else {
            all.remove(&(gid.get(), id));
        }
    }
}

/// A read row's inverse was carried out: it is in the plan and did not fail. Name and icon rows
/// went into one op of their kind (`settle_guild`), so they follow that op. Kicks only report a
/// re-invite, which the caller sends.
pub(super) fn undone(inv: &Inverse, ops: &[Inverse], failed: &[Inverse]) -> bool {
    let same = |op: &Inverse| {
        op == inv
            || matches!(
                (op, inv),
                (Inverse::GuildName { .. }, Inverse::GuildName { .. })
                    | (Inverse::GuildIcon { .. }, Inverse::GuildIcon { .. })
            )
    };
    matches!(inv, Inverse::Reinvite { .. }) || (ops.iter().any(same) && !failed.iter().any(same))
}

/// A restart mid-revert would leave the nuke half undone: the `nuke_revert` guard job runs it again
/// after a restart, and is dropped once this run is over.
pub(super) async fn quarantine_and_revert(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    why: &str,
) -> Result<()> {
    let key = (gid.get(), actor.get());
    let Some(token) = claim_nuke_run(app, key) else {
        // Every event past the limit lands here while the first run is busy; its action is
        // logged, and the running revert picks it up before it ends.
        return Ok(());
    };
    let _claim = RunClaim(app, key, token);
    crate::discord_edit::protection(app, gid).await;
    async {
        let since = now_secs() - 3600;
        let payload = json!({"actor": actor.get(), "why": why, "since": since});
        // One guard job per actor: a run that fails (an unread level) keeps it, and the next run
        // takes it over instead of queueing another, with a fresh due time and its lease dropped
        // (a failed job waits for its retry time). No run of it is mid-way: a job runs
        // only under this claim (`resume_nuke`). A failed write runs without a guard: the
        // containment must not wait for the database.
        let pending: Option<i64> = sqlx::query_scalar(
            "UPDATE scheduled_jobs SET run_at = now() + interval '120 seconds', locked_until = NULL
             WHERE id = (SELECT id FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'nuke_revert'
                         AND payload->>'actor' = $2 ORDER BY id LIMIT 1)
             RETURNING id",
        )
        .bind(gid.get() as i64)
        .bind(actor.get().to_string())
        .fetch_optional(&app.pool)
        .await
        .inspect_err(|e| tracing::warn!(?e, "reading the nuke_revert guard failed"))
        .ok()
        .flatten();
        let guard = match pending {
            Some(id) => Some(id),
            None => jobs::enqueue(
                &app.pool,
                gid.get() as i64,
                "nuke_revert",
                payload,
                now_secs() + 120,
            )
            .await
            .inspect_err(|e| tracing::warn!(?e, "queueing the nuke_revert guard failed"))
            .ok(),
        };
        // An actor an earlier run already quarantined only has late audit entries left: revert
        // them without a second case and owner alert. One the last run could not stop is
        // contained again on each run, but reported once (no case and report per action).
        let full = !still_contained(app, gid, actor).await;
        let report = full && !reported_free(gid, actor);
        let r = nuke_run(app, gid, actor, why, since, (full, report)).await;
        // A failed run keeps its guard, so the job runs it again (M3).
        if let (Ok(()), Some(guard)) = (&r, guard) {
            jobs::finish(&app.pool, guard).await?;
        }
        r
    }
    .await
}

/// Frees a nuke-run claim when the run ends, also when it panics (or the actor stays claimed and
/// its guard job is skipped for good). Only its own claim: `rerun` may have freed it already and
/// a newer run claimed the actor meanwhile.
struct RunClaim<'a>(&'a App, (u64, u64), u64);

impl Drop for RunClaim<'_> {
    fn drop(&mut self) {
        let mut runs = self.0.nuke_runs.lock().unwrap_or_else(|p| p.into_inner());
        release(&mut runs, self.1, self.2);
    }
}

/// The `nuke_revert` guard job after a restart: the cut-off run again, under the same claim, so a
/// live run started meanwhile is not doubled.
pub(crate) async fn resume_nuke(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    why: &str,
    since: i64,
    was_reported: bool,
) -> Result<()> {
    let key = (gid.get(), actor.get());
    let Some(token) = claim_nuke_run(app, key) else {
        return Ok(());
    };
    let _claim = RunClaim(app, key, token);
    // A retry does only what is left: it tries to contain whenever the actor is free (the
    // Contain step asks their level), and reports (and counts towards panic) only when no run
    // reported this nuke yet.
    let contain = !still_contained(app, gid, actor).await;
    let report = !was_reported && !reported(gid, actor);
    nuke_run(app, gid, actor, why, since, (contain, report)).await
}

/// True while a quarantine and revert for this actor runs in this process.
pub(crate) fn nuke_running(app: &App, gid: u64, actor: u64) -> bool {
    app.nuke_runs.lock().unwrap().contains_key(&(gid, actor))
}

/// Quarantined by row and still held in Discord. A row alone is not enough: roles given back by
/// hand (a Quarantine Whitelist user, Quarantine Hold off) leave it behind, and a re-armed nuker
/// must be contained again. A failed read counts as not contained: a second case and alert are
/// better than a nuker left free.
async fn still_contained(app: &App, gid: Id<GuildMarker>, actor: Id<UserMarker>) -> bool {
    let live = async {
        if !quarantined(app, gid, actor).await? {
            return Ok(false);
        }
        // Gone: the row decides, as before.
        let Some(member) = crate::http_err::member(&app.http, gid, actor).await? else {
            return Ok(true);
        };
        let cfg = app.cfg(gid.get()).await?;
        let (q, managed) = quarantine_parts(app, gid, &cfg).await?;
        // A bot's own role cannot be taken off, only cleared.
        let cleared =
            !member.user.bot || bot_role(app, gid, actor).await?.is_none_or(|(_, p)| p == 0);
        anyhow::Ok(held(&member.roles, q, &managed) && cleared)
    };
    live.await.unwrap_or_else(|e| {
        tracing::warn!(?e, "checking a quarantined nuker failed, containing again");
        false
    })
}

/// One claimed run: the full contain, revert, report and panic, or only the revert, then again
/// for every action that came in meanwhile.
async fn nuke_run(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    why: &str,
    since: i64,
    (contain, report): (bool, bool),
) -> Result<()> {
    // Asked on every run, live and retry. Immune: the action counted only because a
    // whitelist lookup failed, so nothing is undone, reported or counted towards panic.
    let level = app.is_immune(gid, actor).await;
    if let Ok(true) = level {
        return immune_log(app, gid, actor).await;
    }
    let mut level = Some(level);
    // An unread level fails the run at the end (the guard job asks again), but the reverts of
    // actions that came in meanwhile still run now.
    let mut unread = None;
    let mut first = contain || report;
    loop {
        let r = if first {
            let level = level.take().unwrap_or(Ok(false));
            match revert_and_report(app, gid, actor, why, since, (contain, report), level).await {
                Err(e) if e.downcast_ref::<LevelUnread>().is_some() => {
                    unread = Some(e);
                    Ok(())
                }
                r => r,
            }
        } else {
            let backups = app.cfg_or_last(gid.get()).await;
            let backups = backups.unwrap_or_else(|(c, _)| c).backups.clone();
            revert_actor(app, gid, actor, since, Some(&backups))
                .await
                .map(|s| {
                    count_reverts(app, gid, why, &s);
                    tracing::info!(
                        ops = s.ops,
                        recreated = s.recreated,
                        "reverted the nuker's later actions"
                    )
                })
        };
        if r.is_err() || !nuke_rerun(app, (gid.get(), actor.get())) {
            return r.and(unread.map_or(Ok(()), Err));
        }
        first = false;
    }
}

/// Counts in the stats the changes that a run with no report undid (a report counts its own).
fn count_reverts(app: &App, gid: Id<GuildMarker>, why: &str, sum: &RevertSummary) {
    let n = sum.done.len() as i64;
    brim_core::stats::spawn(&app.pool, gid.get() as i64, "revert", cause(why), n, None);
}

/// Deletes every webhook `actor` made, of any age, and counts each in `sum` (done or failed).
/// Brim's own webhooks (the Message Builder's, the feeds') are made by Brim, so they stay.
pub(super) async fn drop_webhooks_of(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    kept: &[Id<twilight_model::id::marker::WebhookMarker>],
    sum: &mut RevertSummary,
) {
    let all = async { anyhow::Ok(app.http.guild_webhooks(gid).await?.models().await?) };
    let all = match all.await {
        Ok(all) => all,
        Err(e) => {
            tracing::warn!(?e, "reading the nuker's webhooks failed");
            return;
        }
    };
    for w in all
        .iter()
        .filter(|w| w.user.as_ref().is_some_and(|u| u.id == actor) && !kept.contains(&w.id))
    {
        let op = Inverse::DeleteWebhook { id: w.id.get() };
        sum.ops += 1;
        let r = app.http.delete_webhook(w.id).reason(REVERT_REASON).await;
        match r.map_err(anyhow::Error::from) {
            Err(e) if !crate::http_err::gone_any(&e) => sum.failed.push(op),
            _ => sum.done.push(op),
        }
    }
}

/// True when no quarantine and revert runs for this (guild, actor) yet; otherwise asks the running
/// one to revert once more.
fn claim_nuke_run(app: &App, key: (u64, u64)) -> Option<u64> {
    claim_run(&mut app.nuke_runs.lock().unwrap(), key)
}

/// True when actions came in during the run (and clears that); false ends the run and frees the
/// claim in the same step, so a later action starts a new run instead of being missed.
fn nuke_rerun(app: &App, key: (u64, u64)) -> bool {
    rerun(&mut app.nuke_runs.lock().unwrap(), key)
}

/// The claim's token (one per run), or None while another run holds the actor.
pub(super) fn claim_run(runs: &mut NukeRuns, key: (u64, u64)) -> Option<u64> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    match runs.get_mut(&key) {
        Some((_, again)) => {
            *again = true;
            None
        }
        None => {
            let token = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            runs.insert(key, (token, false));
            Some(token)
        }
    }
}

pub(super) fn rerun(runs: &mut NukeRuns, key: (u64, u64)) -> bool {
    match runs.get_mut(&key) {
        Some((_, again)) if *again => {
            *again = false;
            true
        }
        _ => {
            runs.remove(&key);
            false
        }
    }
}

/// Frees the claim only while it is still the one `token` took.
pub(super) fn release(runs: &mut NukeRuns, key: (u64, u64), token: u64) {
    if runs.get(&key).is_some_and(|r| r.0 == token) {
        runs.remove(&key);
    }
}

/// (guild, actor) -> (the running run's token, actions came in meanwhile).
pub(crate) type NukeRuns = HashMap<(u64, u64), (u64, bool)>;

pub(crate) async fn revert_and_report(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    why: &str,
    since: i64,
    (contain, report_it): (bool, bool),
    level: Result<bool>,
) -> Result<()> {
    // Containment comes first: an unreadable config runs the last one loaded, else the defaults
    // (auto quarantine on).
    let (cfg, cfg_err) = match app.cfg_or_last(gid.get()).await {
        Ok(c) => (c, None),
        Err((c, e)) => (c, Some(e)),
    };
    // Not contained here only because an earlier run already did it.
    let mut done = Contained {
        applied: if contain || !cfg.antinuke.auto_quarantine {
            Applied::Off
        } else {
            Applied::Quarantined
        },
        bot_role: None,
    };
    let mut sum = None;
    let mut failed = None;
    let mut unread = None;
    let mut level = Some(level);
    for step in nuke_plan(cfg.antinuke.auto_quarantine) {
        match step {
            NukeStep::Contain if !contain => {}
            NukeStep::Report | NukeStep::Panic if !report_it => {}
            // `level` is the run's own read (`nuke_run`, live and every retry): an unread level
            // reverts but never contains, and the error keeps the guard job, so the
            // retry asks again. A failed quarantine (bot role too low) must not stop the revert.
            NukeStep::Contain => {
                done = match level.take().unwrap_or(Ok(false)) {
                    Ok(true) => Ok(Contained {
                        applied: Applied::Failed("they are immune, so nobody was punished"),
                        bot_role: None,
                    }),
                    Ok(false) => {
                        contain_with(app, gid, actor, None, Kind::Real, (false, true)).await
                    }
                    Err(e) => {
                        tracing::warn!(?e, "reading a nuker's level failed, not containing");
                        unread = Some(e);
                        Ok(Contained {
                            applied: Applied::Failed(UNREAD),
                            bot_role: None,
                        })
                    }
                }
                .unwrap_or_else(|e| {
                    tracing::warn!(?e, "quarantine failed");
                    let why = if crate::http_err::gone_any(&e) {
                        "they are no longer on the server"
                    } else if crate::http_err::forbidden_any(&e) {
                        "missing permissions: check that the bot's role is on top"
                    } else {
                        brim_core::job_words::INSIDE
                    };
                    Contained {
                        applied: Applied::Failed(why),
                        bot_role: None,
                    }
                });
                if done.applied == Applied::Quarantined {
                    crate::reply::queue_quarantine_dm(app, gid, actor).await;
                }
                // A run that does not report (an earlier one did) and stops the actor: staff read
                // "not quarantined" before, so they are told, and the next nuke is reported.
                if !report_it && done.stopped() {
                    // The report counted the nuke before, when this actor was not stopped yet.
                    let c = cause(why);
                    brim_core::stats::spawn(&app.pool, gid.get() as i64, "containment", c, 1, None);
                    mark_stopped(gid, actor);
                    let case = match open_case(app, gid, actor, why).await {
                        Ok(c) => format!("`{c}`"),
                        Err(e) => {
                            tracing::warn!(?e, "opening a quarantine case failed");
                            "not saved".into()
                        }
                    };
                    let log = security_log(
                        "Anti Nuke",
                        "log.anti_nuke.contained_by_retry",
                        &[
                            ("case", &case),
                            ("by", &mention(actor.get())),
                            ("alert", &action_text(done)),
                        ],
                    );
                    if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
                        tracing::warn!(?e, "late containment log failed");
                    }
                }
            }
            NukeStep::Revert => {
                let mut r = revert_actor(app, gid, actor, since, Some(&cfg.backups)).await;
                // A webhook keeps posting after its maker is stopped: at containment every one of
                // the nuker's goes, of any age (the revert above takes only the run's window).
                // Only once the actor is stopped: an unread level stops nobody.
                let hooks = cfg.backups.restore && cfg.backups.delete_webhooks;
                if let (true, true, Ok(s)) = (done.stopped(), hooks, &mut r) {
                    let kept = &cfg.whitelist.spam.webhooks;
                    drop_webhooks_of(app, gid, actor, kept, s).await;
                }
                // The overwrite part of the containment, after the channels are back.
                if done.applied == Applied::Quarantined {
                    let m = async {
                        anyhow::Ok(app.http.guild_member(gid, actor).await?.model().await?)
                    };
                    match m.await {
                        Ok(m) => {
                            hide_channels_best_effort(app, gid, actor, &m.roles, Kind::Real).await
                        }
                        Err(e) => tracing::warn!(?e, "reading a nuker to hide channels failed"),
                    }
                }
                // A failed revert still reports and counts towards panic; the error is returned
                // at the end, so the guard job runs the revert again (M3).
                let s = r.unwrap_or_else(|e| {
                    tracing::warn!(?e, "nuke revert failed");
                    failed = Some(e);
                    RevertSummary::default()
                });
                // With no report in this run, nothing else counts what it undid.
                if !report_it {
                    count_reverts(app, gid, why, &s);
                }
                sum = Some(s);
            }
            NukeStep::Report => {
                let sum = sum.as_ref().context("the revert runs before the report")?;
                // A failed report must not keep panic mode from starting.
                if let Err(e) = report(app, gid, actor, why, done, sum).await {
                    tracing::warn!(?e, "anti-nuke report failed");
                }
                // Right after every report, so no retry reports twice.
                mark_reported(app, gid, actor, done.stopped()).await;
                if let Some(e) = &failed {
                    let alert = format!("{NO} **The revert of this nuke failed**");
                    let log = security_log(
                        "Anti Nuke",
                        "log.anti_nuke.revert_failed",
                        &[
                            ("by", &mention(actor.get())),
                            ("alert", &alert),
                            ("reason", &crate::http_err::why(e)),
                        ],
                    );
                    if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
                        tracing::warn!(?e, "revert failure log failed");
                    }
                }
                if let Some(e) = &cfg_err {
                    let alert =
                        format!("{NO} **This server's settings could not be read during a nuke**");
                    let log = security_log(
                        "Anti Nuke",
                        "log.anti_nuke.settings_unread_in_nuke",
                        &[
                            ("by", &mention(actor.get())),
                            ("alert", &alert),
                            ("error", &format!("{e:#}")),
                        ],
                    );
                    if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
                        tracing::warn!(?e, "config failure log failed");
                    }
                }
            }
            NukeStep::Panic => crate::panic::note(app, gid, actor, false).await?,
        }
    }
    // The config error is logged above; the run itself is done, so the guard job may go.
    if let Some(e) = failed {
        return Err(e.context("the nuke revert failed"));
    }
    unread.map_or(Ok(()), |e| Err(e.context(LevelUnread)))
}

pub(super) const REVERT_REASON: &str = "Anti-nuke revert";

/// The removed roles a revert gives back: none to a member who is quarantined now, and never a
/// role with dangerous permissions or a permit; those are left to staff, as the step says.
async fn safe_to_give_back(
    app: &App,
    guild: i64,
    user: u64,
    roles: &[u64],
    risky: &[Id<RoleMarker>],
    permit: &[(i64, bool)],
) -> Result<Vec<u64>> {
    let held: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quarantines WHERE guild_id = $1 AND user_id = $2)",
    )
    .bind(guild)
    .bind(user as i64)
    .fetch_one(&app.pool)
    .await?;
    if held {
        return Ok(vec![]);
    }
    Ok(roles
        .iter()
        .copied()
        .filter(|r| !risky.contains(&Id::new(*r)) && !permit.iter().any(|p| p.0 == *r as i64))
        .collect())
}

pub(crate) async fn run_inverse(app: &App, gid: Id<GuildMarker>, op: &Inverse) -> Result<()> {
    apply_inverse(app, gid, op).await.map(drop)
}

/// Whether reverting row `row` (an unban of `user` by `actor`) may ban `user` again: the unban is
/// still the last ban change ([`brim_core::cases::reban_current`]) and `user` is not immune, as
/// Brim's own ban command refuses them.
pub(crate) async fn reban_ok(
    app: &App,
    gid: Id<GuildMarker>,
    row: i64,
    user: u64,
    actor: i64,
) -> Result<bool> {
    let g = gid.get() as i64;
    Ok(
        brim_core::cases::reban_current(&app.pool, g, row, user as i64, actor).await?
            && !app.is_immune(gid, Id::new(user)).await?,
    )
}

/// [`run_inverse`]; false when the op was skipped because the value changed since (a later rename,
/// timeout or server name, or a temp ban that has ended): staff must judge that row.
pub(crate) async fn apply_inverse(app: &App, gid: Id<GuildMarker>, op: &Inverse) -> Result<bool> {
    match op {
        Inverse::Unban { user } => {
            app.http.delete_ban(gid, Id::new(*user)).await?;
            crate::scheduler::forget_jobs(app, gid, *user, &["unban"], None).await;
        }
        Inverse::DeleteChannel { id } => {
            app.http.delete_channel(Id::new(*id)).await?;
        }
        Inverse::DeleteRole { id } => {
            app.http.delete_role(gid, Id::new(*id)).await?;
        }
        Inverse::DeleteWebhook { id } => {
            app.http.delete_webhook(Id::new(*id)).await?;
        }
        Inverse::AddRoles { user, roles } => {
            let g = gid.get() as i64;
            let ids: Vec<Id<RoleMarker>> = roles.iter().map(|r| Id::new(*r)).collect();
            let wide: Vec<i64> = roles.iter().map(|r| *r as i64).collect();
            let risky = dangerous_given(app, gid, &ids).await?;
            let permit = permit_roles_in(&app.pool, g, &wide).await?;
            let mut last = None;
            for r in safe_to_give_back(app, g, *user, roles, &risky, &permit).await? {
                // One deleted role must not keep the others from coming back.
                if let Err(e) = app
                    .http
                    .add_guild_member_role(gid, Id::new(*user), Id::new(r))
                    .reason(REVERT_REASON)
                    .await
                {
                    tracing::warn!(?e, r, "giving a removed role back failed");
                    last = Some(e);
                }
            }
            if let Some(e) = last {
                return Err(e.into());
            }
        }
        Inverse::Unquarantine { user } => {
            crate::verify::hold_ended(app, gid, Id::new(*user)).await?;
            let saved: Option<(Vec<i64>,)> = sqlx::query_as(
                "SELECT saved_roles FROM quarantines WHERE guild_id=$1 AND user_id=$2",
            )
            .bind(gid.get() as i64)
            .bind(*user as i64)
            .fetch_optional(&app.pool)
            .await?;
            if let Some((saved,)) = saved {
                let _releasing = Releasing::begin(gid, *user);
                // A member who left holds no role: they are released.
                if let Some(m) = crate::http_err::member(&app.http, gid, Id::new(*user)).await? {
                    // A saved role deleted since would make Discord refuse the whole list.
                    let info = app.guild_info(gid).await?;
                    let saved = saved
                        .iter()
                        .filter_map(|r| Id::new_checked(*r as u64))
                        .filter(|r| info.roles.contains_key(r));
                    let roles = super::role_list(saved, &m.roles, |r| info.managed.contains(r));
                    let given = app
                        .http
                        .update_guild_member(gid, Id::new(*user))
                        .roles(&roles)
                        .await;
                    if let Err(e) = given {
                        // Left since the read.
                        if crate::http_err::api_code(&e) != Some(10007) {
                            return Err(e.into());
                        }
                    }
                }
                // Nobody can verify out of it: the time limit starts now.
                let g = gid.get() as i64;
                let mut tx = app.pool.begin().await?;
                sqlx::query("DELETE FROM quarantines WHERE guild_id=$1 AND user_id=$2")
                    .bind(g)
                    .bind(*user as i64)
                    .execute(&mut *tx)
                    .await?;
                let who = crate::verify::limit::Who::Member(g, *user);
                crate::verify::limit::again(&mut *tx, who, None).await?;
                tx.commit().await?;
                // The saved roles can predate a permit change: the sync puts the permit roles right.
                let sync =
                    jobs::enqueue_once(&app.pool, gid.get() as i64, "permit_sync", now_secs());
                if let Err(e) = sync.await {
                    tracing::warn!(?e, "queueing the permit sync failed");
                }
            }
            // Released: their own channel access comes back too.
            if let Err(e) = unhide_channels(app, gid, *user).await {
                tracing::warn!(?e, "restoring a released member's overwrites failed");
            }
        }
        // A temp ban comes back with its old end; one that would have ended by now is not redone.
        Inverse::Ban { user, until } => {
            if until.is_some_and(|t| t <= now_secs()) {
                return Ok(false);
            }
            let mut job = None;
            if let Some(t) = until {
                let p = serde_json::json!({ "user": user });
                job = Some(jobs::enqueue(&app.pool, gid.get() as i64, "unban", p, *t).await?);
            }
            // Queued first so a crash never leaves a temp ban without its end; a failed ban drops
            // the job again, or it would lift a later permanent ban (R-h3 3, as ops::run_inverse).
            if let Err(e) = app.http.create_ban(gid, Id::new(*user)).await {
                if let Some(id) = job {
                    sqlx::query("DELETE FROM scheduled_jobs WHERE id = $1")
                        .bind(id)
                        .execute(&app.pool)
                        .await?;
                }
                return Err(e.into());
            }
            crate::scheduler::forget_jobs(app, gid, *user, crate::scheduler::BANNED, job).await;
        }
        Inverse::Timeout { user, until } => {
            crate::commands::timeout_until(app, gid, Id::new(*user), *until, "Restored timeout")
                .await?;
        }
        Inverse::Untimeout { user, until } => {
            // Over 28 days Discord shows the end of one part; the renewal job holds the whole end.
            let renewed: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM scheduled_jobs WHERE guild_id = $1
                 AND kind = 'timeout_renew' AND payload->>'user' = $2
                 AND ($3::bigint IS NULL OR (payload->>'until_secs')::bigint = $3))",
            )
            .bind(gid.get() as i64)
            .bind(user.to_string())
            .bind(until)
            .fetch_one(&app.pool)
            .await?;
            let m = app.http.guild_member(gid, Id::new(*user)).await;
            let here = match m.map_err(anyhow::Error::from) {
                Ok(m) => Some(m.model().await?),
                Err(e) if crate::http_err::gone_any(&e) => None,
                Err(e) => return Err(e),
            };
            if let Some(m) = &here {
                let now = m.communication_disabled_until.map(|t| t.as_secs());
                if !renewed && until.is_some() && now != *until {
                    return Ok(false);
                }
                app.http
                    .update_guild_member(gid, Id::new(*user))
                    .communication_disabled_until(None)
                    .reason(REVERT_REASON)
                    .await?;
            }
            // Also for a member who left: the renewal would time them out again when they are back.
            if renewed {
                crate::scheduler::forget_jobs(app, gid, *user, &["timeout_renew"], None).await;
            }
        }
        Inverse::EndTimeout { user, until } => {
            let m = app.http.guild_member(gid, Id::new(*user)).await;
            let m = match m.map_err(anyhow::Error::from) {
                Ok(m) => m.model().await?,
                Err(e) if crate::http_err::gone_any(&e) => return Ok(true),
                Err(e) => return Err(e),
            };
            if m.communication_disabled_until.map(|t| t.as_secs()) != Some(*until) {
                return Ok(false);
            }
            app.http
                .update_guild_member(gid, Id::new(*user))
                .communication_disabled_until(None)
                .reason(REVERT_REASON)
                .await?;
        }
        Inverse::Rename {
            id,
            role,
            name,
            from,
        } => {
            if *role {
                let live = app.http.roles(gid).await?.models().await?;
                let now = live.iter().find(|r| r.id.get() == *id).map(|r| &r.name);
                if now != Some(from) {
                    return Ok(now == Some(name));
                }
                app.http
                    .update_role(gid, Id::new(*id))
                    .name(Some(name))
                    .reason(REVERT_REASON)
                    .await?;
            } else {
                let live = app.http.channel(Id::new(*id)).await?.model().await?;
                if live.name.as_ref() != Some(from) {
                    return Ok(live.name.as_ref() == Some(name));
                }
                app.http
                    .update_channel(Id::new(*id))
                    .name(name)
                    .reason(REVERT_REASON)
                    .await?;
            }
        }
        Inverse::RolePerms { id, perms } => {
            app.http
                .update_role(gid, Id::new(*id))
                .permissions(Permissions::from_bits_retain(*perms))
                .await?;
        }
        Inverse::DeleteIntegration { id } => remove_app(app, gid, *id).await?,
        Inverse::DeleteEmoji { id } => {
            app.http
                .delete_emoji(gid, Id::new(*id))
                .reason(REVERT_REASON)
                .await?;
        }
        Inverse::DeleteSticker { id } => {
            app.http
                .delete_guild_sticker(gid, Id::new(*id))
                .reason(REVERT_REASON)
                .await?;
        }
        Inverse::DeleteScheduledEvent { id } => {
            app.http
                .delete_guild_scheduled_event(gid, Id::new(*id))
                .await?; // twilight takes no audit reason here
        }
        // Only when the live name differs. `from` (a row as stored, not settled by
        // `revert_actor`): only while the server still has the name the entry set.
        Inverse::GuildName { name, from } => {
            let live = app.http.guild(gid).await?.model().await?.name;
            if live == *name || !brim_antinuke::still_set(from, &live) {
                return Ok(live == *name);
            }
            app.http
                .update_guild(gid)
                .name(name)
                .reason(REVERT_REASON)
                .await?;
        }
        Inverse::GuildIcon { hash, from } => {
            let live = app
                .http
                .guild(gid)
                .await?
                .model()
                .await?
                .icon
                .map(|h| h.to_string());
            if live == *hash || !brim_antinuke::still_set(from, &live) {
                return Ok(live == *hash);
            }
            let icon = match hash {
                Some(h) => Some(
                    brim_automod::discord_api::stored_icon(
                        &app.pool,
                        app.api.client(),
                        gid.get(),
                        h,
                    )
                    .await?,
                ),
                None => None,
            };
            app.http
                .update_guild(gid)
                .icon(icon.as_deref())
                .reason(REVERT_REASON)
                .await?;
        }
        // Discord cannot undo a kick, so this is reported for re-invite, not executed.
        Inverse::Reinvite { .. } => {}
    }
    Ok(true)
}
