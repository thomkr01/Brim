//! Polls `scheduled_jobs` and runs what is due; failures are logged, never fatal.
use anyhow::{Context, Result};
use brim_automod::lockdown::{kind_from, missing, LockKind};
use brim_core::{
    job_words as words,
    jobs::{self, Job},
    permits::Level,
};
use brim_logging::{
    embed::{DONE, NO, RED, YES},
    Log, LogKind,
};
use serde_json::{json, Value};
use std::{
    sync::{atomic::Ordering::Relaxed, Arc},
    time::Duration,
};
use twilight_http_ratelimiting::pace;
use twilight_model::id::{
    marker::{GuildMarker, UserMarker},
    Id,
};

use crate::{
    app::{now_secs, App},
    backup, commands,
    events::{self, send_job_log, send_log, send_log_link},
    http_err,
    joingate::RAID_REPORT,
    lockdown, metrics, panic, verify,
};

fn user(payload: &Value) -> Result<Id<UserMarker>> {
    Ok(Id::new(
        payload["user"]
            .as_u64()
            .context("job payload has no user")?,
    ))
}

/// What a ban ends: an older temp ban's unban, and a timeout's renewal (which would retry hourly).
pub(crate) const BANNED: &[&str] = &["unban", "timeout_renew"];

/// Drops the pending `kinds` jobs an earlier temp ban, long timeout or raid punishment of `user`
/// queued, other than `keep`, so they cannot lift, stretch or redo what was done since. Only
/// logged on failure: the action itself is already done.
pub(crate) async fn forget_jobs(
    app: &App,
    gid: Id<GuildMarker>,
    user: u64,
    kinds: &[&str],
    keep: Option<i64>,
) {
    if let Err(e) = jobs::cancel_user(&app.pool, gid.get() as i64, kinds, user, keep).await {
        tracing::warn!(?e, ?kinds, user, "dropping an earlier pending job failed");
    }
}

/// Jobs that change the server but are no protection: they wait while Brim protects it.
/// Staff role off and the permit sync take access away, so they never wait. The giveaway DM job
/// gives the winner role; the reaction role strip takes a role.
const WAIT_FOR_PROTECTION: [&str; 6] = [
    crate::catch::NOTICE_JOB,
    "form_channel",
    "restore_main_roles",
    "giveaway_repost",
    brim_core::giveaways::DM_JOB,
    crate::reaction_roles::STRIP_JOB,
];

async fn dispatch(app: &Arc<App>, job: &Job) -> Result<()> {
    // The dashboard's Raider List decisions name no server: the job fans out to each one.
    if job.guild_id == 0 && job.kind == crate::datareq::KIND {
        return crate::datareq::run_job(app, &job.payload).await;
    }
    if job.guild_id == 0 {
        return crate::raiders::fan_out(app, job).await;
    }
    let gid = Id::new(job.guild_id as u64);
    if let Some(why) = refused(app, gid, job).await? {
        if job.kind == "panic_end" {
            panic::keep_timed_end(app, job.id).await?;
        }
        if job.kind == crate::channel_push::KIND {
            crate::channel_push::dropped(app, gid, job, why).await;
        }
        dropped_log(app, gid, job, why).await;
        return Ok(());
    }
    // Protection first (owner decision 2026-12-05): these edits wait while Brim protects the server,
    // given back without a counted try, and run when it ends.
    // The lock of a deleted channel too: a nuke revert may make the channel again.
    if (WAIT_FOR_PROTECTION.contains(&job.kind.as_str()) || job.payload["gone"] == true)
        && crate::protecting::now(app, gid).await?.is_some()
    {
        jobs::retry(&app.pool, job.id, 60, false).await?;
        return Err(crate::channel_push::Held.into());
    }
    // The voice states come with the server's GuildCreate. Until then a temporary channel only
    // looks empty. After a day without one the job ends: `temp_voice::restart` queues it again.
    let needs_voice = [
        brim_core::temp_voice::END_JOB,
        brim_core::temp_voice::CLAIM_JOB,
    ];
    if needs_voice.contains(&job.kind.as_str())
        && !app
            .logger
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .knows_voice(gid)
    {
        if jobs::retry_free(&app.pool, job.id, 15, jobs::WALK_SECS, None).await? {
            return Err(crate::channel_push::Held.into());
        }
        return Ok(());
    }
    // Protection first: Edit in Discord ends when Brim starts to protect the server.
    // One UPDATE, its error only logged: it never holds the protection job back.
    // A lock of one channel is none (`protect::why`): asked for, or finished after a cut off try.
    let server_lock = job.kind == "lock"
        && !matches!(job.payload["kind"].as_str(), Some("channel" | "c"))
        && job.payload["finish"]["Channel"].is_null();
    let protects = matches!(
        job.kind.as_str(),
        "raid_lock"
            | crate::automod::LOCK_JOB
            | "raid_punish"
            | "panic_start"
            | "panic_resume"
            | "nuke_revert"
            | "backup_load"
    );
    if server_lock || protects {
        crate::discord_edit::protection(app, gid).await;
    }
    // Runs every join step, which needs the shared app.
    if job.kind == crate::joingate::MISSED_JOINS {
        return Box::pin(crate::joingate::missed_joins(app, gid, job)).await;
    }
    // The kinds are split over boxed functions: in a debug build one frame holds the locals of
    // every arm of its match, and a worker thread (2 MB in a test) polls it.
    if Box::pin(dispatch_a(app, gid, job)).await? {
        return Ok(());
    }
    if Box::pin(dispatch_b(app, gid, job)).await? {
        return Ok(());
    }
    if Box::pin(dispatch_c(app, gid, job)).await? {
        return Ok(());
    }
    Box::pin(dispatch_d(app, gid, job)).await?;
    Ok(())
}

async fn dispatch_a(app: &App, gid: Id<GuildMarker>, job: &Job) -> Result<bool> {
    match job.kind.as_str() {
        "unban" => {
            let u = user(&job.payload)?;
            let retry = job.payload["verify_retry"] == true;
            if !retry || crate::verify::still_timeout_ban(app, gid, u).await? {
                app.http.delete_ban(gid, u).await?;
                if retry {
                    crate::verify::retry_after_ban(app, gid, u).await;
                }
            }
        }
        // A lock that Discord cut off, queued by the lock itself.
        "lock" if !job.payload["finish"].is_null() => {
            lockdown::finish(app, gid).await?;
        }
        "lock" => {
            let p = &job.payload;
            let channel = p["channel"]
                .as_u64()
                .or_else(|| p["channel"].as_str()?.parse().ok());
            let kind = kind_from(p["kind"].as_str().unwrap_or_default(), channel)
                .context("job payload has no valid lock kind")?;
            let locked = lockdown::lock_job(
                app,
                gid,
                kind,
                p["duration_s"].as_i64(),
                lockdown::For::Asked,
            )
            .await?;
            lockdown::count(app, gid, "lockdown", "staff", locked.into());
        }
        // Timed unlocks name their lock; older jobs and the dashboard's lift everything.
        "unlock" => {
            let which = serde_json::from_value(job.payload["lock"].clone()).ok();
            if let Some(k) = which.as_ref().filter(|_| job.payload["gone"] == true) {
                lockdown::channel_gone(app, gid, k).await?;
                return Ok(true);
            }
            let staff = which.is_none() || !job.payload["by"].is_null();
            let n = match job.payload["left"] == true {
                true => lockdown::unlock_left(app, gid, which.as_ref()).await?,
                false if staff => lockdown::unlock_by_staff(app, gid, which.as_ref()).await?,
                false => lockdown::unlock(app, gid, which.as_ref()).await?,
            };
            let by = if staff { "staff" } else { "timer" };
            lockdown::count(app, gid, "unlock", by, n);
        }
        "timeout_renew" => {
            let until = job.payload["until_secs"]
                .as_i64()
                .context("job payload has no until_secs")?;
            let r =
                commands::timeout_until(app, gid, user(&job.payload)?, until, "Timeout renewal");
            let kind = brim_automod::join::Action::Timeout(0);
            match crate::discord_health::counted(app, gid.get(), kind, r).await {
                // Not in the server: Discord keeps a timeout for a rejoin, so try hourly until it ends.
                Err(e) if http_err::code(&e) == Some(10007) && until > now_secs() => {
                    let p = job.payload.clone();
                    jobs::enqueue(
                        &app.pool,
                        job.guild_id,
                        "timeout_renew",
                        p,
                        now_secs() + 3600,
                    )
                    .await?;
                }
                r => r?,
            }
        }
        "panic_end" => panic::end(app, gid, &job.payload).await?,
        crate::automod::LOCK_JOB => crate::automod::auto_lock_job(app, gid, job).await?,
        panic::LOCK_JOB => Box::pin(panic::lock_again(app, gid)).await?,
        panic::OPEN_JOB => Box::pin(panic::open_again(app, gid)).await?,
        panic::RESUME_JOB => Box::pin(panic::resume(app, gid)).await?,
        "panic_start" => {
            if !app.panic_runs.lock().unwrap().contains_key(&gid.get()) {
                let cfg = app.cfg(gid.get()).await?.panic.clone();
                // Started by hand: the backup step checks who did (0: a job from before `by`).
                let by = id_of(&job.payload, "by").unwrap_or(0);
                panic::start(app, gid, &cfg, Some(by)).await?;
            }
        }
        "note_log" => {
            let n = serde_json::from_value(job.payload.clone()).context("bad note_log payload")?;
            crate::modview::send_note_log(app, gid.get(), &n).await?;
        }
        "case_log" => {
            let c = serde_json::from_value(job.payload.clone()).context("bad case_log payload")?;
            crate::proof::send_case_log(app, gid.get(), &c).await?;
        }
        "case_delete_log" => {
            let c = serde_json::from_value(job.payload.clone())
                .context("bad case_delete_log payload")?;
            crate::proof::send_case_delete_log(app, gid.get(), &c).await?;
        }
        "old_cases_log" => {
            let count = job.payload["count"]
                .as_u64()
                .context("job payload has no count")?;
            let days = job.payload["days"]
                .as_i64()
                .context("job payload has no days")?;
            crate::proof::send_old_cases_log(app, gid.get(), count, days).await?;
        }
        "feed_broken_log" => crate::feeds::broken_log(app, job.guild_id, &job.payload).await?,
        "timeout_end" => crate::timeout_end::run(app, gid, &job.payload).await?,
        "lock_update" => {
            let text = job.payload["text"]
                .as_str()
                .context("job payload has no text")?;
            let by = need(&job.payload, "by")?;
            crate::lockdown::dashboard_update(app, gid, by, text).await?;
        }
        "backup_create" => {
            backup::save(app, gid, job.payload["by"].as_u64()).await?;
        }
        // A layout file is loaded as a backup load (the dashboard stores the file first).
        "backup_load" if job.payload["layout"].as_bool() == Some(true) => {
            let by = need(&job.payload, "by")?;
            let text = crate::layout_import::run(app, gid, by).await?;
            queue_load_log(app, gid, json!({"text": text})).await;
        }
        "backup_load" => {
            let id = job.payload["id"]
                .as_i64()
                .context("job payload has no id")?;
            // The gate above refuses a load that names no Owner or Extra Owner.
            let by = need(&job.payload, "by")?;
            let text = backup::load(app, gid, &id.to_string(), true, by).await?;
            // `load` answers a refusal (locked, panic, no such backup) as text.
            queue_load_log(app, gid, json!({"id": id, "text": text})).await;
        }
        LOAD_LOG => {
            let text = job.payload["text"]
                .as_str()
                .context("job payload has no text")?;
            let log = match job.payload["id"].as_i64() {
                Some(id) => loaded_log(id, text),
                None => layout_log(text),
            };
            send_job_log(app, gid.get(), LogKind::Server, log).await?;
        }
        "appeal_accept" => crate::appeals::accept_job(app, gid, &job.payload).await?,
        crate::modcmds::LIFT_JOB => crate::modcmds::lift_job(app, gid, &job.payload).await?,
        brim_core::appeal_log::JOB => crate::appeals::log_job(app, gid, &job.payload).await?,
        crate::app::FOLLOW_JOB => Box::pin(crate::app::follow(app, gid)).await?,
        crate::catch::NOTICE_JOB => crate::catch::post_notice(app, gid).await?,
        crate::reports::POST_JOB => crate::reports::post_job(app, gid, &job.payload).await?,
        crate::channel_push::KIND => Box::pin(crate::channel_push::job(app, gid, job)).await?,
        "owner_check" => crate::owner::owner_check_job(app, gid).await?,
        "rescue_expired" => crate::owner::rescue_expired_job(app, gid).await?,
        crate::revert_rows::KIND => {
            Box::pin(crate::revert_rows::run(app, gid, job.id, &job.payload)).await?
        }
        _ => return Ok(false),
    }
    Ok(true)
}

async fn dispatch_b(app: &App, gid: Id<GuildMarker>, job: &Job) -> Result<bool> {
    match job.kind.as_str() {
        "permit_sync" => crate::permit_sync::sync(app, gid).await?,
        crate::settings::RANGES_JOB => crate::settings::fix_ranges(app, gid).await?,
        crate::exempt_roles::KIND => crate::exempt_roles::run(app, gid, &job.payload).await?,
        crate::tickets::public::RENAME_JOB => {
            crate::tickets::public::rename_job(app, gid, &job.payload).await?
        }
        crate::antinuke::ENFORCE_SWEEP => {
            crate::antinuke::enforce_sweep(app, gid, &Walk::of(job)).await?
        }
        crate::antinuke::ROLE_MOVE => {
            let old = id_of(&job.payload, "old").and_then(Id::new_checked);
            crate::antinuke::role_move(app, gid, &Walk::of(job), old).await?
        }
        "staff_role_off" => {
            let role = need(&job.payload, "role")?;
            crate::permit_sync::staff_role_off(app, gid, role, &Walk::of(job)).await?
        }
        "keyword_rule_sync" => crate::automod::rule_sync_job(app, gid.get(), &job.payload).await,
        "delete_message" => crate::reply::run_delete(app, &job.payload).await?,
        "confirm_expire" => crate::confirm::run_expire(app, gid, &job.payload).await?,
        "raid_punish" => crate::joingate::punish_job(app, gid, &job.payload).await?,
        crate::reply::QUARANTINE_DM => {
            crate::reply::quarantine_dm_job(app, gid, &job.payload).await?
        }
        crate::reply::QUARANTINE_DM_COOLDOWN => {}
        crate::verify::given::CATCH_UP => {
            crate::verify::given::catch_up(app, gid, Some(&job.payload)).await?
        }
        crate::joingate::MISSED_REJOINS => {
            crate::joingate::requarantine_missed(app, gid, &[], false, Some(&job.payload)).await?
        }
        "verify_deadline" => verify::deadline(app, gid, job).await?,
        "verify_sweep" => verify::sweep(app, gid, &Walk::of(job)).await?,
        verify::GRANT => verify::grant_all(app, gid, job).await?,
        brim_core::give_all::KIND => crate::give_all::job(app, gid, job).await?,
        verify::HOLD => {
            Box::pin(verify::hold(
                app,
                gid,
                user(&job.payload)?,
                job.payload["from"].as_i64().unwrap_or(i64::MAX - 5),
            ))
            .await?
        }
        verify::REMIND => verify::remind(app, gid, job).await?,
        verify::GIVE => verify::give_one(app, gid, user(&job.payload)?).await?,
        verify::LOOK => verify::no_way_in(app, gid).await.map(drop)?,
        "verify_blocked" => {
            let list = job.payload["list"].as_str().unwrap_or("VPN");
            verify::web_blocked(app, gid, user(&job.payload)?, list).await?
        }
        "verify_grant" => {
            let ids = |key: &str| -> Vec<u64> {
                job.payload[key]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|v| v.as_str()?.parse().ok())
                    .collect()
            };
            let (net, browser) = (ids("same_ip"), ids("same_browser"));
            let device = ids("same_device");
            verify::web_grant(app, gid, user(&job.payload)?, &net, &browser, &device).await?
        }
        "raid_end" => {
            let caught: i64 = sqlx::query_scalar(
                "select count(*) from raid_log where guild_id = $1 and raid_ms = $2",
            )
            .bind(gid.get() as i64)
            .bind(job.payload["started_ms"].as_i64().unwrap_or(0))
            .fetch_one(&app.pool)
            .await?;
            let code = job.payload["code"].as_str().unwrap_or_default();
            let url = crate::invites::raid_url(code).filter(|_| caught > 0);
            let lock = job.payload["lock"].as_str();
            let log = crate::joingate::raid_report_log(caught, url.is_some().then_some(code), lock);
            raid_report(app, gid, log, url).await?;
            crate::joingate::raid_count(app, gid, "raid_stopped", "join_raid", 1);
        }
        "voice_raid_end" => crate::voice_raid::end(app, gid, &job.payload).await?,
        crate::joingate::RAID_LOCK => crate::joingate::raid_lock(app, gid, job).await?,
        _ => return Ok(false),
    }
    Ok(true)
}

async fn dispatch_c(app: &App, gid: Id<GuildMarker>, job: &Job) -> Result<bool> {
    match job.kind.as_str() {
        "nuke_revert" => {
            let p = &job.payload;
            let actor = Id::new(p["actor"].as_u64().context("job payload has no actor")?);
            let why = p["why"].as_str().unwrap_or_default();
            let since = p["since"].as_i64().context("job payload has no since")?;
            let reported = p["reported"].as_bool().unwrap_or(false);
            crate::antinuke::resume_nuke(app, gid, actor, why, since, reported).await?
        }
        "restore_main_roles" => crate::timeout_roles::restore(app, gid, &job.payload).await?,
        crate::sticky::KIND => crate::sticky::run_job(app, gid, job).await?,
        "slowmode_off" => crate::slowmode::off(app, gid, &job.payload).await?,
        "raider_check" => crate::raiders::check_job(app, gid, &job.payload).await?,
        "raider_scan" => crate::raiders::scan_job(app, gid, &Walk::of(job)).await?,
        "raider_lift" => crate::raiders::lift_job(app, gid, &job.payload).await?,
        brim_core::giveaways::END_JOB => {
            crate::giveaways::end_job(app, gid, job.id, &job.payload).await?
        }
        brim_core::giveaways::REFRESH_JOB => crate::giveaways::refresh_job(app, gid).await?,
        brim_core::giveaways::REPOST_JOB => {
            crate::giveaways::repost_job(app, gid, &job.payload).await?
        }
        brim_core::giveaways::ANNOUNCE_JOB => {
            crate::giveaways::announce_job(app, gid, &job.payload).await?
        }
        brim_core::giveaways::ACTION_JOB => {
            crate::giveaways::action_job(app, gid, &job.payload).await?
        }
        brim_core::giveaways::DM_JOB => crate::giveaways::dm_job(app, gid, &job.payload).await?,
        brim_core::giveaways::ROLE_OFF_JOB => {
            crate::giveaways::role_off_job(app, gid, &job.payload).await?
        }
        brim_core::giveaways::THREAD_JOB => {
            crate::giveaways::thread_job(app, gid, &job.payload).await?
        }
        brim_core::giveaways::THREAD_CLOSE_JOB => {
            crate::giveaways::thread_close_job(app, gid, &job.payload).await?
        }
        brim_core::giveaways::CLAIM_JOB => {
            crate::giveaways::claim_job(app, gid, &job.payload).await?
        }
        _ => return Ok(false),
    }
    Ok(true)
}

async fn dispatch_d(app: &App, gid: Id<GuildMarker>, job: &Job) -> Result<bool> {
    match job.kind.as_str() {
        "ticket_close_check" => crate::tickets::close_check(app, gid, &job.payload).await?,
        "auto_backup" => crate::backup::auto_job(app, gid).await?,
        crate::welcome::GREET_JOB => {
            Box::pin(crate::welcome::greet_job(app, gid, &job.payload)).await?
        }
        brim_core::discord_edit::END_JOB => {
            crate::discord_edit::end_job(app, gid, &job.payload).await?
        }
        // Boxed: each arm of this large match adds its future to the frame of every job (a test
        // thread has 2 MB).
        brim_core::forms::RESPONSE_JOB => {
            Box::pin(crate::forms::response_job(app, gid, &job.payload)).await?
        }
        brim_core::forms::POSTS_GONE_JOB => crate::forms::posts_gone_job(app, &job.payload).await?,
        brim_core::forms::DECIDED_JOB => {
            Box::pin(crate::forms::decided_job(app, gid, &job.payload)).await?
        }
        brim_core::forms::ROLES_JOB => {
            Box::pin(crate::forms::roles_job(app, gid, &job.payload)).await?
        }
        brim_core::forms::TICKET_JOB => {
            Box::pin(crate::forms::ticket_job(app, gid, &job.payload)).await?
        }
        brim_core::forms::CHANNEL_JOB => {
            Box::pin(crate::form_channel::job(
                app,
                gid,
                job.attempts,
                &job.payload,
            ))
            .await?
        }
        crate::reaction_roles::REACT_JOB => {
            crate::reaction_roles::react_job(app, gid, &job.payload).await?
        }
        crate::reaction_roles::STRIP_JOB => {
            crate::reaction_roles::strip_job(app, gid, &job.payload).await?
        }
        crate::reaction_roles::CATCHUP_JOB => {
            // The queue's worker is a task of its own and needs the shared `App`.
            let shared = crate::invites::arc(app).context("the bot is not ready yet")?;
            Box::pin(crate::reaction_roles::catchup_job(&shared, gid, job)).await?
        }
        brim_core::temp_voice::END_JOB => {
            crate::temp_voice::end_job(app, gid, &job.payload).await?
        }
        brim_core::temp_voice::DISCONNECT_JOB => {
            crate::temp_voice::disconnect_all(app, gid).await?
        }
        brim_core::temp_voice::CLAIM_JOB => {
            Box::pin(crate::temp_voice::claim_job(app, gid, &job.payload)).await?
        }
        k @ (brim_core::forms::OPEN_JOB | brim_core::forms::CLOSE_JOB) => {
            brim_core::forms::time_job(&app.pool, gid.get() as i64, k, &job.payload).await?
        }
        brim_core::change_log::NOTICE_JOB if job.payload["giveaway"] == true => {
            crate::giveaways::log_notice(app, gid).await?
        }
        brim_core::change_log::NOTICE_JOB => {
            Box::pin(crate::channel_push::change_log_notice(app, gid)).await?
        }
        brim_core::protect::OWNER_NOTICE_JOB => {
            Box::pin(crate::protected::owner_notice(app, gid, &job.payload)).await?
        }
        // A kind of a newer Brim (a rollback to an older image, a newer dashboard): kept and
        // looked at again in an hour, never deleted (B12).
        other => {
            tracing::warn!(
                kind = other,
                id = job.id,
                "unknown job kind, kept for an hour"
            );
            jobs::retry(&app.pool, job.id, 3600, false).await?;
            return Err(crate::channel_push::Held.into());
        }
    }
    Ok(true)
}

/// Jobs a person queues on the dashboard. Each runs only while that person may still do it: a job
/// whose asker lost the right while it waited is dropped and logged (security review, owner decision
/// 2026-11-17). The checks are the dashboard's at the time it queued the job.
const RECHECKED: [&str; 11] = [
    "lock",
    "unlock",
    "lock_update",
    "panic_start",
    "panic_end",
    "backup_create",
    "backup_load",
    crate::exempt_roles::KIND,
    brim_core::forms::TICKET_JOB,
    crate::channel_push::KIND,
    crate::revert_rows::KIND,
];

/// Why a [`RECHECKED`] job must not run, or None. An error (Discord did not answer) fails the job,
/// so it is tried again.
async fn refused(app: &App, gid: Id<GuildMarker>, job: &Job) -> Result<Option<&'static str>> {
    let kind = job.kind.as_str();
    if !RECHECKED.contains(&kind) {
        return Ok(None);
    }
    // A setup asks for a backup of what it made; nobody chose it.
    if kind == "backup_create" && job.payload["setup"] == true {
        return Ok(None);
    }
    // An early panic end names who ended it; the timed end names nobody.
    let key = if kind == "panic_end" {
        "ended_by"
    } else {
        "by"
    };
    let Some(by) = id_of(&job.payload, key).and_then(Id::new_checked) else {
        // The bot's own lock timers name no person, and always name their lock.
        let timer = kind == "panic_end"
            || (kind == "unlock" && !job.payload["lock"].is_null())
            || (kind == "lock" && !job.payload["finish"].is_null());
        return Ok((!timer).then_some("It names no person who asked for it."));
    };
    let owner = app.guild_info(gid).await?.owner;
    let level = app.level(gid, owner, by).await?;
    let mods_locked = app.mod_commands_locked(gid.get());
    let ok = match kind {
        "backup_create" | "backup_load" => matches!(level, Level::Owner | Level::ExtraOwner),
        // Push: everyone whose changes it holds is still Owner or Extra Owner.
        crate::channel_push::KIND => crate::channel_push::allowed(app, gid, &job.payload).await?,
        // The dashboard's Fix bar (Admin): it fills a permit.
        crate::exempt_roles::KIND => matches!(
            level,
            Level::Owner | Level::ExtraOwner | Level::TrustedAdmin
        ),
        // The dashboard's Open ticket button: the Manage Forms permit, as the review post's button.
        brim_core::forms::TICKET_JOB => level.has("forms") && (!mods_locked || level.immune()),
        // The Revert Center's bar (Admin); undoing an owner's rows is checked in the job.
        "panic_start" | crate::revert_rows::KIND => matches!(
            level,
            Level::Owner | Level::ExtraOwner | Level::TrustedAdmin
        ),
        // While an anti-nuke case is open, only the Owner and Extra Owners end it early.
        "panic_end" => match level {
            Level::Owner | Level::ExtraOwner => true,
            Level::TrustedAdmin => {
                !brim_core::protect::nuke_case_open(&app.pool, gid.get() as i64).await?
            }
            _ => false,
        },
        "lock_update" => may_lock(&level, "lock_updates", &[], mods_locked),
        "lock" => {
            let p = &job.payload;
            let channel = id_of(p, "channel");
            let Some(k) = kind_from(p["kind"].as_str().unwrap_or_default(), channel) else {
                return Ok(Some("It names no valid lock."));
            };
            may_lock(&level, "lockdown", &[k], mods_locked)
        }
        // As the dashboard asks: the permit of every lock it lifts.
        _ => {
            let which: Option<LockKind> = serde_json::from_value(job.payload["lock"].clone()).ok();
            let lifts: Vec<LockKind> = brim_automod::store::locks(&app.pool, gid.get())
                .await?
                .into_iter()
                .filter_map(|s| s.kind)
                .filter(|a| which.as_ref().is_none_or(|k| k.overlaps(a)))
                .chain(which.clone())
                .collect();
            may_lock(&level, "lockdown", &lifts, mods_locked)
        }
    };
    Ok((!ok).then_some(match kind {
        "panic_end" => "The person who ended panic mode early no longer has the level for it. Panic mode runs until its timed end.",
        _ => "The person who asked for it no longer has the level or permit for it.",
    }))
}

/// The dashboard's lock bar: TA and up always; below that the Dashboard Edit permit perm, `perm`,
/// the lock permit perm of each kind, and no panic mode lock of mod commands.
fn may_lock(level: &Level, perm: &str, kinds: &[LockKind], mods_locked: bool) -> bool {
    match level {
        Level::Owner | Level::ExtraOwner | Level::TrustedAdmin => true,
        Level::Custom { perms, .. } => {
            perms.iter().any(|p| p == "dashboard_edit")
                && level.has(perm)
                && !mods_locked
                && kinds.iter().all(|k| missing(|p| level.has(p), k).is_none())
        }
        Level::None => false,
    }
}

/// Posts what a load of a backup (`id`) or of a layout file did (`text`).
const LOAD_LOG: &str = "load_log";

/// Queues the log of a load as a job of its own: a post that fails is tried again alone. The load
/// has run, so an error here never fails its job, which would load everything again over what staff
/// changed since.
async fn queue_load_log(app: &App, gid: Id<GuildMarker>, payload: Value) {
    let guild = gid.get() as i64;
    if let Err(e) = jobs::enqueue(&app.pool, guild, LOAD_LOG, payload, now_secs()).await {
        tracing::warn!(?e, guild, "the log of a load was not queued");
    }
}

/// The log of a layout file load.
fn layout_log(text: &str) -> Log {
    let (title, color, mark, key) = match text.starts_with("Loaded") {
        true => ("Layout Loaded", DONE, YES, "log.server.layout_loaded"),
        false => ("Layout Not Loaded", RED, NO, "log.server.layout_not_loaded"),
    };
    Log::new(title, color)
        .entry(key)
        .text(&format!("{mark} **{text}**"))
        .var("result", text)
}

/// "Backup Loaded", or "Backup Not Loaded" with `load`'s refusal.
pub(crate) fn loaded_log(id: i64, text: &str) -> Log {
    let (title, color, mark, key) = match text.starts_with("Restored") {
        true => ("Backup Loaded", DONE, YES, "log.server.backup_loaded"),
        false => ("Backup Not Loaded", RED, NO, "log.server.backup_not_loaded"),
    };
    Log::new(title, color)
        .entry(key)
        .line("Id", &format!("`{id}`"))
        .text(&format!("{mark} **{text}**"))
        .var("backup", &id.to_string())
        .var("result", text)
}

pub(crate) fn dropped(kind: &str, by: Option<u64>, why: &str) -> Log {
    let name = words::name(kind);
    let mut log = Log::new("Scheduled Action Dropped", RED).line("Action", name);
    let mut asked = String::new();
    if let Some(by) = by {
        asked = brim_core::people::person(by);
        log = log.line("Asked by", &asked);
    }
    log.text(why)
        .var("job", name)
        .var("by", &asked)
        .var("reason", why)
}

async fn dropped_log(app: &App, gid: Id<GuildMarker>, job: &Job, why: &str) {
    tracing::warn!(id = job.id, kind = %job.kind, why, "dropped a queued job");
    let log = dropped(&job.kind, id_of(&job.payload, "by"), why);
    if let Err(e) = send_log(app, gid.get(), LogKind::Server, log).await {
        tracing::warn!(?e, id = job.id, "could not log the dropped job");
    }
}

/// Posts a raid report, with the Full Raid Report button when there is a page to open.
pub(crate) async fn raid_report(
    app: &App,
    gid: Id<GuildMarker>,
    log: Log,
    url: Option<String>,
) -> Result<()> {
    match url {
        Some(url) => {
            send_log_link(app, gid.get(), LogKind::JoinRaid, log, (RAID_REPORT, url)).await
        }
        None => send_job_log(app, gid.get(), LogKind::JoinRaid, log).await,
    }
}

const ONE_TARGET: [&str; 8] = [
    "unban",
    "raid_punish",
    "timeout_renew",
    "delete_message",
    "slowmode_off",
    "raider_check",
    "raider_lift",
    verify::HOLD,
];

/// How many servers' light jobs run at the same time. A light job waits on Discord and holds a
/// database connection only while it reads or writes; the pool has 10.
const LIGHT_PARALLEL: usize = 8;
/// How many servers' protection jobs run at the same time.
const PROTECT_PARALLEL: usize = 8;
/// How many servers' heavy jobs run at the same time. The pool has 10 connections and the light
/// and urgent workers need theirs. (8 places with a pool of 16 were tried: scans under Discord's
/// limit ended 25 % sooner, but the busy mix was no faster and a little slower.)
const HEAVY_PARALLEL: usize = 4;
/// How long a job may run, by lane. A job that runs longer is stopped and counts as a failed try,
/// so a hung call never holds its server's work for ever. A light one is not counted as a try:
/// see [`Overran`].
fn job_max(lane: jobs::Lane) -> Duration {
    Duration::from_secs(match lane {
        jobs::Lane::Light | jobs::Lane::Protect => 15 * 60,
        jobs::Lane::Urgent => 30 * 60,
        jobs::Lane::Heavy => 60 * 60,
    })
}
/// A job was stopped at [`job_max`]. One call ends in seconds, so a light job that runs this long
/// waits inside the client for the end of a Discord limit (two renames of a channel in 10 minutes,
/// new roles in 48 hours). That is no failure: the job tries again until a day has gone by.
#[derive(Debug)]
struct Overran(u64);

impl std::fmt::Display for Overran {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "it ran longer than {} minutes", self.0)
    }
}

impl std::error::Error for Overran {}

/// Seconds until its next try, so the server's other jobs go first.
const OVERRAN_WAIT: i32 = 300;

/// The job ends a ban, a lock or panic mode, or finishes a lock: it has something to put back, so it
/// is not given up while Discord does not answer. The same holds for the quarantine of a new member,
/// who sees every channel until then.
fn lifts(job: &jobs::Job) -> bool {
    matches!(
        job.kind.as_str(),
        verify::HOLD | "unban" | "unlock" | "panic_end" | "panic_lock" | panic::OPEN_JOB
    ) || (job.kind == "lock" && !job.payload["finish"].is_null())
}

/// How long such a job is tried again without a counted try, and the seconds in between.
const LIFT_SECS: i32 = 30 * 24 * 3600;
const LIFT_AGAIN: i32 = 60;

/// Side tasks (DMs, thread fills, catch-ups) that run at once; the rest wait their turn, so a flood
/// of them never takes the database connections the events and the lanes need.
const SIDE_TASKS: usize = 8;
static SIDE: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(SIDE_TASKS);

/// One signal per lane: a job that is due when it is queued ([`listen`]) or a free place wakes
/// the worker at once; its tick stays as the fallback.
struct Wakes {
    light: tokio::sync::Notify,
    heavy: tokio::sync::Notify,
    protect: tokio::sync::Notify,
    urgent: tokio::sync::Notify,
}

static WAKES: Wakes = Wakes {
    light: tokio::sync::Notify::const_new(),
    heavy: tokio::sync::Notify::const_new(),
    protect: tokio::sync::Notify::const_new(),
    urgent: tokio::sync::Notify::const_new(),
};

fn wake_of(lane: jobs::Lane) -> &'static tokio::sync::Notify {
    match lane {
        jobs::Lane::Light => &WAKES.light,
        jobs::Lane::Heavy => &WAKES.heavy,
        jobs::Lane::Protect => &WAKES.protect,
        jobs::Lane::Urgent => &WAKES.urgent,
    }
}

/// Wakes the worker of each new job's lane (the `jobs` signal of migration 4150). Never returns.
pub async fn listen(pool: sqlx::PgPool) {
    loop {
        if let Err(e) = listen_once(&pool).await {
            tracing::warn!(?e, "the job signal stopped, retrying");
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}

async fn listen_once(pool: &sqlx::PgPool) -> Result<()> {
    let mut l = sqlx::postgres::PgListener::connect_with(pool).await?;
    l.listen("jobs").await?;
    loop {
        match l.try_recv().await? {
            Some(n) => wake_of(jobs::Lane::of(n.payload())).notify_one(),
            // The connection dropped and came back: a signal may have been lost.
            None => {
                use jobs::Lane::{Heavy, Light, Protect, Urgent};
                for lane in [Light, Heavy, Protect, Urgent] {
                    wake_of(lane).notify_one();
                }
            }
        }
    }
}

/// The servers that have jobs of one lane claimed and not yet done.
type Busy = Arc<std::sync::Mutex<std::collections::HashSet<i64>>>;

/// Frees a server in [`Busy`] when its task ends, also when the task panics, and wakes the worker
/// so the free place is used at once, not at the next tick. The rows of the task that did not end
/// are no longer renewed: a panic must not keep a row leased for ever.
struct Free(Busy, i64, &'static tokio::sync::Notify, Vec<i64>);

impl Drop for Free {
    fn drop(&mut self) {
        jobs::forget(&self.3);
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.1);
        self.2.notify_one();
    }
}

/// [`jobs::forget`] for a row when its task ends in any way.
struct Forget(i64);

impl Drop for Forget {
    fn drop(&mut self) {
        jobs::forget(&[self.0]);
    }
}

/// One claim of the light, heavy or protection lane. It skips the servers that still have jobs of
/// the lane running, so a long job of one server never holds the work of the others, and it starts
/// at most as many servers as there are free places out of `parallel`; rows of more servers go
/// back. Each server's jobs run one after the other in the order claimed (see [`jobs::LAST`]) on a
/// task of their own, so servers use more than one core.
async fn server_round(app: &Arc<App>, lane: jobs::Lane, busy: &Busy, parallel: usize) {
    let (skip, free): (Vec<i64>, usize) = {
        let b = busy.lock().unwrap_or_else(|e| e.into_inner());
        (
            b.iter().copied().collect(),
            parallel.saturating_sub(b.len()),
        )
    };
    // Tests run their own workers on one shared database: a worker of one test must not run
    // another test's list-wide jobs (server 0), which that test reads back itself.
    #[cfg(test)]
    let skip = [skip, vec![0]].concat();
    if free == 0 {
        return;
    }
    let due = match jobs::claim_due_skipping(&app.pool, 50, lane, &skip).await {
        Ok(due) => due,
        Err(e) => return tracing::warn!(?e, "claiming jobs failed"),
    };
    share_out(app, lane, busy, free, due).await;
}

/// The part of [`server_round`] after the claim: starts the jobs of at most `free` servers.
async fn share_out(
    app: &Arc<App>,
    lane: jobs::Lane,
    busy: &Busy,
    free: usize,
    due: Vec<jobs::Job>,
) {
    let mut servers: Vec<(i64, Vec<jobs::Job>)> = Vec::new();
    let mut back = Vec::new();
    for job in due {
        if let Some(i) = servers.iter().position(|s| s.0 == job.guild_id) {
            servers[i].1.push(job);
        } else if servers.len() < free {
            servers.push((job.guild_id, vec![job]));
        } else {
            back.push(job.id);
        }
    }
    if !back.is_empty() {
        if let Err(e) = jobs::release(&app.pool, &back).await {
            tracing::warn!(?e, "giving jobs back failed");
        }
    }
    for (guild, list) in servers {
        // Side tasks start at once on tasks of their own, each with its own guard; the rest of the
        // server's rows wait in order.
        let (side, list): (Vec<_>, Vec<_>) = list
            .into_iter()
            .partition(|j| ALONE.contains(&j.kind.as_str()) || SPAWNED.contains(&j.kind.as_str()));
        for job in side {
            run_one(app, lane, job).await;
        }
        if list.is_empty() {
            continue;
        }
        busy.lock().unwrap_or_else(|e| e.into_inner()).insert(guild);
        let ids = list.iter().map(|j| j.id).collect();
        let (app, free) = (app.clone(), Free(busy.clone(), guild, wake_of(lane), ids));
        crate::stop::spawn(async move {
            let _free = free;
            for job in list {
                run_one(&app, lane, job).await;
            }
        });
    }
}

/// Tests: runs these claimed light jobs as a worker does, to their end. The worker itself would
/// also claim the rows of tests that run at the same time.
#[cfg(test)]
pub(crate) async fn run_claimed(app: &Arc<App>, due: Vec<jobs::Job>) {
    let busy = Busy::default();
    share_out(app, jobs::Lane::Light, &busy, LIGHT_PARALLEL, due).await;
    while !busy.lock().unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

/// One claim of the urgent lane: each job on a task of its own, so one server's long nuke revert
/// does not hold another server's panic start.
async fn urgent_round(app: &Arc<App>) {
    match jobs::claim_due(&app.pool, 50, jobs::Lane::Urgent).await {
        Ok(due) => {
            for job in due {
                let app = app.clone();
                crate::stop::spawn(async move { run_one(&app, jobs::Lane::Urgent, job).await });
            }
        }
        Err(e) => tracing::warn!(?e, "claiming jobs failed"),
    }
}

/// Runs one claimed job and finishes it when it is done.
async fn run_one(app: &Arc<App>, lane: jobs::Lane, job: jobs::Job) {
    // A guard whose run is still alive here: that run deletes the job when it ends. Look again
    // soon, and do not count the look as a try.
    if job.kind == "nuke_revert"
        && job.payload["actor"]
            .as_u64()
            .is_some_and(|a| crate::antinuke::nuke_running(app, job.guild_id as u64, a))
    {
        if let Err(e) = jobs::retry(&app.pool, job.id, 15, false).await {
            tracing::warn!(?e, id = job.id, "holding a guard job back failed");
        }
        return;
    }
    // Startup catch-ups page members or the audit log for minutes and DMs can wait up to 3 s: they
    // run beside the server's other jobs, so they never hold back panic_start or an unban. At most
    // SIDE_TASKS run at once; each takes its own per-guild lock. The lease is renewed while one waits.
    if SPAWNED.contains(&job.kind.as_str()) {
        let app = app.clone();
        crate::stop::spawn(async move {
            let _turn = SIDE.acquire().await;
            settle(&app, lane, job).await;
        });
        return;
    }
    // Each is about one person, and together raiders are banned in few calls. A lock never waits for
    // them. Each takes a turn of its server, as a join does.
    if ALONE.contains(&job.kind.as_str()) {
        let app = app.clone();
        crate::stop::spawn(events::with_turn(async move {
            events::hold(events::turn_in(job.guild_id as u64).await);
            settle(&app, lane, job).await;
        }));
        return;
    }
    settle(app, lane, job).await;
}

/// Runs the job and ends it: done, tried again soon ([`jobs::retry_in`]) or given up after
/// [`jobs::MAX_ATTEMPTS`] tries.
async fn settle(app: &Arc<App>, lane: jobs::Lane, job: jobs::Job) {
    let _held = Forget(job.id);
    let max = job_max(lane);
    let run = pace::once(job.id, Box::pin(dispatch(app, &job)));
    let ran = tokio::time::timeout(max, run)
        .await
        .unwrap_or_else(|_| Err(Overran(max.as_secs() / 60).into()));
    ended(app, lane, job, ran).await;
}

/// The end of [`settle`] for what the job answered.
async fn ended(app: &Arc<App>, lane: jobs::Lane, job: jobs::Job, ran: Result<()>) {
    let done = match ran {
        Ok(()) => {
            metrics::JOBS_DONE.fetch_add(1, Relaxed);
            let ends = match job.kind.as_str() {
                // Without an error too while its role stands still.
                verify::GRANT => !verify::stands(app, job.guild_id).await,
                // They say it themselves: without an error too when they only wait.
                crate::verify::given::CATCH_UP | crate::joingate::MISSED_REJOINS => false,
                _ => true,
            };
            if ends {
                solved(app, job.guild_id, &[job.kind.as_str()], &job.payload).await;
            }
            true
        }
        // One-target jobs whose member left, ban was lifted by hand or message is gone:
        // nothing left to do, and retrying would only fail again.
        // The job gave itself back for later (a pause, a long Discord wait): no try counted.
        Err(e) if e.is::<crate::channel_push::Held>() => false,
        Err(e) if ONE_TARGET.contains(&job.kind.as_str()) && http_err::gone_any(&e) => {
            tracing::info!(id = job.id, kind = %job.kind, "job target is gone");
            true
        }
        // Discord said how long to wait: the job runs again then, and that is no failed try.
        Err(e) if http_err::wait_secs(&e).is_some() => {
            let secs = http_err::wait_secs(&e).unwrap_or_default();
            tracing::info!(id = job.id, kind = %job.kind, secs, "Discord asked to wait");
            match jobs::retry(&app.pool, job.id, secs, false).await {
                Ok(()) => wake_after(lane, secs),
                Err(e) => tracing::warn!(?e, id = job.id, "setting the retry time failed"),
            }
            false
        }
        Err(e) => {
            tracing::warn!(?e, id = job.id, kind = %job.kind, "job failed");
            metrics::JOBS_FAILED.fetch_add(1, Relaxed);
            // Urgent work is not dropped for an outage, and a walk that saved a new place is not
            // dropped while it moves on: neither counts as a try, within a time budget (P11).
            let over = matches!(lane, jobs::Lane::Light | jobs::Lane::Protect) && e.is::<Overran>();
            // Staff have to change something first: a new try only fails again. Protection still tries,
            // as they may be changing it right now.
            let stands = lane != jobs::Lane::Urgent
                && !jobs::PROTECT.contains(&job.kind.as_str())
                && http_err::needs_staff(&e);
            let lift = lifts(&job) && http_err::outage(&e);
            let secs = match (over, lift) {
                (true, _) => OVERRAN_WAIT,
                (_, true) => LIFT_AGAIN,
                _ => jobs::retry_in(lane, job.attempts),
            };
            let free = if stands {
                None
            } else if over {
                Some((jobs::WALK_SECS, None))
            } else if lift {
                Some((LIFT_SECS, None))
            } else if lane == jobs::Lane::Urgent && http_err::outage(&e) {
                Some((jobs::URGENT_OUTAGE_SECS, None))
            } else if lane == jobs::Lane::Heavy {
                Some((jobs::WALK_SECS, Some(&job.payload)))
            } else {
                None
            };
            let waits = match free {
                None => false,
                Some((budget, moved)) => {
                    match jobs::retry_free(&app.pool, job.id, secs, budget, moved).await {
                        Ok(waits) => waits,
                        Err(e) => {
                            tracing::warn!(?e, id = job.id, "setting the retry time failed");
                            true
                        }
                    }
                }
            };
            let last = !waits && (stands || job.attempts >= jobs::MAX_ATTEMPTS);
            if waits {
                wake_after(lane, secs);
            } else if last {
                give_up_log(app, &job, &e).await;
                if job.kind == crate::joingate::MISSED_JOINS {
                    app.missed_raids
                        .lock()
                        .unwrap()
                        .remove(&(job.guild_id as u64));
                }
                if job.kind == "raider_lift" {
                    crate::raiders::lift_gave_up(app, &job, &e).await;
                }
                if job.kind == crate::datareq::KIND {
                    crate::datareq::gave_up(app, &job).await;
                }
                if job.kind == crate::channel_push::KIND {
                    crate::channel_push::gave_up(app, &job, &e).await;
                }
                if job.kind == brim_core::give_all::KIND {
                    crate::give_all::gave_up(app, &job, &e).await;
                }
            } else {
                match jobs::retry(&app.pool, job.id, secs, true).await {
                    Ok(()) => wake_after(lane, secs),
                    // The lease ends and the job runs again, later.
                    Err(e) => tracing::warn!(?e, id = job.id, "setting the retry time failed"),
                }
            }
            last
        }
    };
    if done {
        if let Err(e) = jobs::finish(&app.pool, job.id).await {
            tracing::warn!(?e, id = job.id, "finishing job failed");
        }
    }
}

/// Wakes the lane's worker when a retry time is up, not at its next tick.
fn wake_after(lane: jobs::Lane, secs: i32) {
    crate::stop::spawn(async move {
        tokio::time::sleep(Duration::from_secs(secs as u64)).await;
        wake_of(lane).notify_one();
    });
}

/// Protection jobs about one person each: of [`crate::joingate::queue_retry`] and [`verify::hold`].
const ALONE: [&str; 2] = ["raid_punish", verify::HOLD];

const SPAWNED: [&str; 7] = [
    // A DM can wait up to 3 s, as the giveaway DMs.
    brim_core::forms::DECIDED_JOB,
    // A DM can wait up to 3 s: 100 winner DMs must not hold back unbans and unlocks.
    brim_core::giveaways::DM_JOB,
    // Up to 100 winners go into a thread one call at a time.
    brim_core::giveaways::THREAD_JOB,
    crate::joingate::MISSED_REJOINS,
    crate::verify::given::CATCH_UP,
    "permit_sync",
    crate::reaction_roles::CATCHUP_JOB,
];

/// A dropped job (a temp ban that never ends, a lock that stays) must be visible on Discord, not
/// only in the container log.
async fn give_up_log(app: &App, job: &Job, e: &anyhow::Error) {
    let log = give_up(&job.kind, &job.payload, e, job.attempts);
    gave_up(app, job.guild_id, &job.kind, &job.payload, e, log).await;
}

/// Keeps work Brim gave up on for the Overview row "Brim gave up on some work", also with Logging
/// off (B34), and posts `log` when staff do not know of it yet ([`words::gave_up`]). They know it
/// once a post went out.
pub(crate) async fn gave_up(
    app: &App,
    guild: i64,
    kind: &str,
    payload: &Value,
    e: &anyhow::Error,
    log: Log,
) {
    let why = cause(e);
    match words::gave_up(&app.pool, guild, kind, payload, &why).await {
        Ok(true) => {}
        Ok(false) => return,
        Err(e) => tracing::warn!(?e, guild, kind, "could not keep the given-up job"),
    }
    let post = send_job_log(app, guild as u64, LogKind::Server, log);
    if let Err(e) = pace::once(crate::late_logs::work(), post).await {
        return tracing::warn!(?e, guild, kind, "could not log the failed job");
    }
    if let Err(e) = words::told(&app.pool, guild, kind, &why).await {
        tracing::warn!(
            ?e,
            guild,
            kind,
            "noting that staff know of the failed job failed"
        );
    }
}

/// [`words::solved`], its error only logged: the work itself is done.
pub(crate) async fn solved(app: &App, guild: i64, kinds: &[&str], payload: &Value) {
    if let Err(e) = words::solved(&app.pool, guild, kinds, payload).await {
        tracing::warn!(?e, guild, "taking solved work off the Overview failed");
    }
}

/// Why a job failed, in plain words and not in Discord's.
pub(crate) fn cause(e: &anyhow::Error) -> String {
    match http_err::code(e) {
        Some(50013) => {
            "Brim's role lacks a permission for it, or stands below the role or member it works on"
        }
        Some(50001) => "Brim cannot open a channel it needs",
        Some(10003) => "a channel it needs was deleted",
        Some(10008) => "the message it needs was deleted",
        Some(10011) => "a role it needs was deleted",
        Some(10007 | 10013) => "the member is not in the server",
        Some(10001..=10999) => "something it needs was deleted in Discord",
        Some(30005 | 30013) => "the server has as many roles or channels as Discord allows",
        Some(_) => "Discord refused it",
        None if e.is::<Overran>() => "it took too long",
        None => return http_err::why(e),
    }
    .into()
}

pub(crate) fn give_up(
    kind: &str,
    payload: &Value,
    e: &anyhow::Error,
    tries: impl std::fmt::Display,
) -> Log {
    let user = id_of(payload, "user").map(|u| format!(" for {}", brim_core::people::person(u)));
    let channel = id_of(payload, "channel").map(|c| format!(" in <#{c}>"));
    let job = [
        words::name(kind).into(),
        user.unwrap_or_default(),
        channel.unwrap_or_default(),
    ]
    .concat();
    let (error, todo) = (cause(e), words::then(kind));
    Log::new("Scheduled Action Failed", RED)
        .text(&format!("Brim could not finish {job}."))
        .line("Why", &error)
        .text(todo)
        .var("job", &job)
        .var("error", &error)
        .var("todo", todo)
        .var("tries", &tries.to_string())
}

pub async fn run(app: Arc<App>) {
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    let mut n: u32 = 0;
    let busy = Busy::default();
    loop {
        // A new job or a free place wakes the worker; the tick finds jobs that fall due later.
        let ticked = tokio::select! {
            _ = tick.tick() => true,
            _ = WAKES.light.notified() => false,
        };
        server_round(&app, jobs::Lane::Light, &busy, LIGHT_PARALLEL).await;
        if !ticked {
            continue;
        }
        // Every RENEW_SECS (4 ticks): the leases of the rows this process holds. Own task, so a
        // slow write never delays the next claim.
        if n.is_multiple_of(jobs::RENEW_SECS as u32 / 5) {
            let pool = app.pool.clone();
            crate::stop::spawn(async move {
                if let Err(e) = jobs::renew(&pool).await {
                    tracing::warn!(?e, "renewing the job leases failed");
                }
            });
        }
        // About once an hour (720 ticks of 5 s), and once soon after start.
        // Own task: its deletes must not hold up due jobs.
        if n % 720 == 12 {
            let app = app.clone();
            crate::stop::spawn(async move {
                if let Err(e) = crate::msghooks::sweep(&app).await {
                    tracing::warn!(?e, "removing unused message webhooks failed");
                }
                if let Err(e) = brim_core::persondata::sweep_kept(&app.pool).await {
                    tracing::warn!(?e, "finishing done data delete requests failed");
                }
                // Deletions from before the hash, or done while FORMS_KEY was not set.
                if let Err(e) = brim_core::persondata::hash_done(&app.pool).await {
                    tracing::warn!(?e, "hashing what done deletions kept failed");
                }
            });
        }
        // Own task: with many servers the first round after a start reads each one's locks.
        if n.is_multiple_of(3) {
            let app = app.clone();
            crate::stop::spawn(async move {
                if let Err(e) = crate::giveaways::sync_pauses(&app).await {
                    tracing::warn!(?e, "the giveaway pause check failed");
                }
                if let Err(e) = crate::giveaways::sync_reactions(&app).await {
                    tracing::warn!(?e, "reading the reaction giveaways failed");
                }
            });
        }
        n = n.wrapping_add(1);
        if let Err(e) = jobs::expire_cases(&app.pool).await {
            tracing::warn!(?e, "case expiry failed");
        }
    }
}

/// The restore worker: backup loads, member scans and catch-ups run here, on their own task and
/// HTTP client, so a long restore never holds up the timers in [`run`].
pub async fn run_restore(app: Arc<App>) {
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    let busy = Busy::default();
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = WAKES.heavy.notified() => {}
        }
        server_round(&app, jobs::Lane::Heavy, &busy, HEAVY_PARALLEL).await;
    }
}

/// The worker of [`jobs::PROTECT`]: locks, unlocks and raid punishments of a server go in their
/// order, and not behind its other jobs.
pub async fn run_protect(app: Arc<App>) {
    let mut tick = tokio::time::interval(Duration::from_secs(2));
    let busy = Busy::default();
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = WAKES.protect.notified() => {}
        }
        server_round(&app, jobs::Lane::Protect, &busy, PROTECT_PARALLEL).await;
    }
}

/// The urgent worker: panic starts and nuke reverts, so no server's backup load or member
/// scan delays another server's protection.
pub async fn run_urgent(app: Arc<App>) {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = tick.tick() => {}
            _ = WAKES.urgent.notified() => {}
        }
        urgent_round(&app).await;
    }
}

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod lifecycle_tests;

/// Where a member walk starts and where it saves its place. A walk pages the members in id order;
/// after each page it calls [`Walk::done_to`], so a try after a failure goes on from the last page
/// done and not from the first member.
/// A long walk gives its place back when others wait ([`Walk::turn`]).
pub(crate) struct Walk {
    id: i64,
    guild: i64,
    payload: Value,
    began: std::time::Instant,
}

/// How long a walk works before it lets others go first. With four places, four big servers would
/// hold the heavy work of every other server for as long as their walks take.
const TURN: Duration = Duration::from_secs(120);
/// Seconds a walk that gave its place back stays away, so the waiting jobs are taken first.
const TURN_AWAY: i32 = 5;

impl Walk {
    pub(crate) fn of(job: &Job) -> Walk {
        Walk {
            id: job.id,
            guild: job.guild_id,
            payload: job.payload.clone(),
            began: std::time::Instant::now(),
        }
    }

    /// A walk that starts at the first member and saves nothing (a call outside a job).
    #[cfg(test)]
    pub(crate) fn whole() -> Walk {
        Walk {
            id: 0,
            guild: 0,
            payload: Value::Null,
            began: std::time::Instant::now(),
        }
    }

    /// The member to start after, or None for the first page.
    pub(crate) fn after(&self) -> Option<Id<UserMarker>> {
        id_of(&self.payload, "after").and_then(Id::new_checked)
    }

    /// A count this walk kept in its job over its tries ([`Walk::keep`]).
    pub(crate) fn count(&self, key: &str) -> usize {
        self.payload[key].as_u64().unwrap_or(0) as usize
    }

    /// Keeps `place` (its counts, and where it is as `after`) in the job.
    pub(crate) async fn keep(&self, app: &App, place: Value) -> Result<()> {
        jobs::save_place(&app.pool, self.id, place).await
    }

    /// After its place is saved: when its turn is over and others wait, the walk ends here and goes
    /// on from that place in a few seconds, without a counted try.
    pub(crate) async fn turn(&self, app: &App) -> Result<()> {
        if self.id == 0
            || self.began.elapsed() < TURN
            || !jobs::others_wait(&app.pool, self.id, self.guild).await?
        {
            return Ok(());
        }
        jobs::retry(&app.pool, self.id, TURN_AWAY, false).await?;
        Err(crate::channel_push::Held.into())
    }

    /// Tests: its turn is over.
    #[cfg(test)]
    pub(crate) fn overdue(mut self) -> Walk {
        self.began -= TURN;
        self
    }

    /// While Brim protects the server: the walk tries again in a minute from its saved place,
    /// without a counted try. Outside a job it stops.
    pub(crate) async fn wait(&self, app: &App) -> Result<()> {
        if self.id == 0 {
            return Ok(());
        }
        jobs::retry(&app.pool, self.id, 60, false).await?;
        Err(crate::channel_push::Held.into())
    }

    /// Saves that every member up to `last` is done, and gives the place back when its turn is over
    /// ([`Walk::turn`]). A failed write only costs a longer redo.
    pub(crate) async fn done_to(&self, app: &App, last: Id<UserMarker>) -> Result<()> {
        if self.id == 0 {
            return Ok(());
        }
        if let Err(e) = jobs::save_cursor(&app.pool, self.id, last.get()).await {
            tracing::warn!(?e, id = self.id, "saving the member walk place failed");
            return Ok(());
        }
        self.turn(app).await
    }
}

/// An id in a job payload, as a number or a string.
pub(crate) fn id_of(p: &Value, k: &str) -> Option<u64> {
    p[k].as_u64().or_else(|| p[k].as_str()?.parse().ok())
}

/// [`id_of`], or an error naming the missing key.
pub(crate) fn need(p: &Value, k: &str) -> Result<u64> {
    id_of(p, k).with_context(|| format!("job payload has no {k}"))
}
