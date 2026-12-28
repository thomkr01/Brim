//! What staff and the owner read about a nuke: case, log, DM and incident.
use super::{
    contain::{Applied, Contained},
    first_in,
    revert::RevertSummary,
    HOUR,
};
use crate::{
    app::{now_secs, App},
    events::send_log,
};
use anyhow::Result;
use brim_antinuke::{Inverse, NukeCase};
use brim_core::cases::{self, NewCase};
use brim_logging::{
    embed::{user as mention, ALERT, NO, YES},
    overlay::security_log,
    Log, LogKind,
};
use serde_json::json;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use twilight_model::id::{
    marker::{GuildMarker, UserMarker},
    Id,
};

pub(super) async fn open_case(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    why: &str,
) -> Result<i32> {
    cases::create(
        &app.pool,
        NewCase {
            guild_id: gid.get() as i64,
            kind: "quarantine",
            user_id: actor.get() as i64,
            mod_id: app.me.get() as i64,
            reason: Some(why),
            points: 0,
            duration_s: None,
            proof: None,
            inverse: Some(json!({"op": "unquarantine", "user": actor.get()})),
            feature: "antinuke",
        },
    )
    .await
}

/// The error a nuke run ends with when the actor's level could not be read: it keeps the guard
/// job, whose retry asks the level again.
#[derive(Debug)]
pub(super) struct LevelUnread;

impl std::fmt::Display for LevelUnread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the nuker's level could not be read, the containment is tried again")
    }
}

/// Why an unread actor was not contained, in the report and the case line.
pub(super) const UNREAD: &str = "their level could not be read, so nobody was punished";

/// A nuke run stopped because the actor is immune. At most one log per actor in 10 minutes.
pub(super) async fn immune_log(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
) -> Result<()> {
    if !first_in(
        ("immune_nuke", gid.get(), actor.get()),
        Some(Duration::from_secs(600)),
    ) {
        return Ok(());
    }
    let log = security_log(
        "Anti Nuke",
        "log.anti_nuke.immune_permits_unread",
        &[
            ("by", &mention(actor.get())),
            (
                "alert",
                "**A limit was reached only because their permits could not be read**",
            ),
        ],
    );
    send_log(app, gid.get(), LogKind::AntiNuke, log).await
}

/// (guild, actor) whose nuke was already reported: its guard job's retry does not report again
/// (no second case, incident count, owner DM or panic count).
/// The value: when, and whether that report's run stopped the actor.
type Reports = HashMap<(u64, u64), (Instant, bool)>;
pub(super) static REPORTED: std::sync::LazyLock<std::sync::Mutex<Reports>> =
    std::sync::LazyLock::new(Default::default);

/// Marks the report done, in memory and on the guard job (which survives a restart). Best effort:
/// a lost mark only means a second report.
pub(super) async fn mark_reported(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    stopped: bool,
) {
    {
        let mut all = REPORTED.lock().unwrap_or_else(|p| p.into_inner());
        all.retain(|_, (at, _)| at.elapsed() < HOUR);
        all.insert((gid.get(), actor.get()), (Instant::now(), stopped));
    }
    let r = sqlx::query(
        "UPDATE scheduled_jobs SET payload = payload || '{\"reported\": true}'
         WHERE guild_id = $1 AND kind = 'nuke_revert' AND payload->>'actor' = $2",
    )
    .bind(gid.get() as i64)
    .bind(actor.get().to_string())
    .execute(&app.pool)
    .await;
    if let Err(e) = r {
        tracing::warn!(?e, "marking the nuke as reported failed");
    }
}

pub(super) fn reported(gid: Id<GuildMarker>, actor: Id<UserMarker>) -> bool {
    let all = REPORTED.lock().unwrap_or_else(|p| p.into_inner());
    all.get(&(gid.get(), actor.get()))
        .is_some_and(|(at, _)| at.elapsed() < HOUR)
}

/// A later run stopped the actor after a report that said it did not.
pub(super) fn mark_stopped(gid: Id<GuildMarker>, actor: Id<UserMarker>) {
    let mut all = REPORTED.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((_, stopped)) = all.get_mut(&(gid.get(), actor.get())) {
        *stopped = true;
    }
}

/// Reported in the last hour by a run that did not stop the actor. A nuker staff released and
/// who nukes again is reported again: their last report said stopped.
pub(super) fn reported_free(gid: Id<GuildMarker>, actor: Id<UserMarker>) -> bool {
    let all = REPORTED.lock().unwrap_or_else(|p| p.into_inner());
    all.get(&(gid.get(), actor.get()))
        .is_some_and(|(at, stopped)| !stopped && at.elapsed() < HOUR)
}

pub(super) async fn report(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    why: &str,
    done: Contained,
    sum: &RevertSummary,
) -> Result<()> {
    // Best effort: a database error must not keep the log and the owner DM from going out.
    // Nobody was quarantined on an unread level, so there is no quarantine case.
    let case = match done.applied {
        Applied::Failed(UNREAD) => Ok(None),
        _ => open_case(app, gid, actor, why).await.map(Some),
    };
    let (nuke, saved) = record_nuke(app, gid, actor, &sum.done, done.stopped()).await;
    if let Ok(Some(case)) = case {
        crate::raiders::nuked(app, gid, actor, (case, &nuke, sum.ops), done.stopped()).await;
    }
    let unsaved: Vec<String> = [case.as_ref().err(), saved.as_ref().err()]
        .into_iter()
        .flatten()
        .map(|e| format!("{e:#}"))
        .collect();
    let case = case.ok().flatten();
    count_nuke(app, gid, why, done, sum, case);
    let mut log = report_log((case, &nuke), actor.get(), done, why, sum);
    if !unsaved.is_empty() {
        tracing::warn!(?unsaved, "saving the nuke case or record failed");
        log = log.fact(
            "Not saved",
            "not_saved",
            "the case or the nuke record could not be saved because of an error inside Brim",
        );
    }
    // A nuker who hid the log channel from the bot must not keep the owner from hearing of it.
    if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
        tracing::warn!(?e, "anti-nuke log failed");
    }
    dm_report(app, gid, (case, &nuke), actor.get(), done, sum).await;
    Ok(())
}

/// The stats of one reported nuke, by its cause: `nuke`, `containment` when the nuker was stopped,
/// `revert` with the changes undone, and `nuke_blocked` when every change was undone too.
fn count_nuke(
    app: &App,
    gid: Id<GuildMarker>,
    why: &str,
    done: Contained,
    sum: &RevertSummary,
    case: Option<i32>,
) {
    let (pool, g, f) = (&app.pool, gid.get() as i64, cause(why));
    // A failed revert reports an empty summary: nothing undone is never a blocked nuke.
    let blocked =
        done.stopped() && !sum.done.is_empty() && sum.failed.is_empty() && sum.missing == 0;
    brim_core::stats::spawn(pool, g, "nuke", f.clone(), 1, case);
    brim_core::stats::spawn(
        pool,
        g,
        "containment",
        f.clone(),
        done.stopped().into(),
        case,
    );
    brim_core::stats::spawn(pool, g, "revert", f.clone(), sum.done.len() as i64, case);
    brim_core::stats::spawn(pool, g, "nuke_blocked", f, blocked.into(), case);
}

/// The stats cause of a containment: the limit hit (`channel_delete`), `heat`, or `guard` for the
/// other protections (a quarantined member touched, a higher level changed).
pub(super) fn cause(why: &str) -> String {
    match why.split_once(" limit reached") {
        // Only `breach`'s own text: a bare action name. Other text may hold Discord's words.
        Some((a, _)) if !a.is_empty() && a.chars().all(|c| c.is_ascii_alphabetic()) => {
            brim_core::stats::slug(a)
        }
        _ if why.starts_with("anti-nuke heat") => "heat".into(),
        _ => "guard".into(),
    }
}

/// The case part of a nuke log and DM: the case, or why there is none.
fn case_line(case: Option<i32>, nuke: &str, done: Contained) -> String {
    match (case, done.applied) {
        (Some(c), _) => format!("`{c}` (nuke incident `{nuke}`)"),
        (None, Applied::Failed(UNREAD)) => {
            format!("none, nobody was quarantined (nuke incident `{nuke}`)")
        }
        (None, _) => format!("not saved (nuke incident `{nuke}`)"),
    }
}

/// DMs the owner [`nuke_dm`]. Best effort: a failed DM never fails the report.
async fn dm_report(
    app: &App,
    gid: Id<GuildMarker>,
    ids: (Option<i32>, &str),
    actor: u64,
    done: Contained,
    sum: &RevertSummary,
) {
    static LAST: std::sync::Mutex<std::collections::BTreeMap<u64, i64>> =
        std::sync::Mutex::new(std::collections::BTreeMap::new());
    // One DM per server per 60 s, apart from the alert limit: a new nuke case starts only after 600 s quiet (NUKE_GAP), so each case's first report always reaches the owner; later actors' reports are in the log.
    if !crate::reply::alert_due(&mut LAST.lock().unwrap(), gid.get(), now_secs(), 60) {
        return;
    }
    // Takes the alert slot (its result unused): the owner already hears of the attack here.
    crate::reply::alert_due(
        &mut crate::reply::ALERTED.lock().unwrap(),
        gid.get(),
        now_secs(),
        600,
    );
    let owner = match app.bot_owner(gid).await {
        Ok(o) => o,
        Err(e) => return tracing::warn!(?e, "nuke report DM: guild lookup failed"),
    };
    let logs = app
        .cfg(gid.get())
        .await
        .ok()
        .and_then(|c| c.logging.target(LogKind::AntiNuke, None))
        .map(|ch| format!("https://discord.com/channels/{gid}/{ch}"));
    let text = nuke_dm(ids, actor, done, sum, logs.as_deref());
    crate::reply::dm_msg(
        app,
        Some(gid),
        owner,
        "dm.security",
        &[("text", &text)],
        &[],
    )
    .await;
}

/// Most failed steps or re-invites a report names; the rest are counted.
pub(super) const LIST_CAP: usize = 10;

/// The first [`LIST_CAP`] items, then "and N more".
pub(crate) fn capped(items: impl ExactSizeIterator<Item = String>) -> Vec<String> {
    let more = items.len().saturating_sub(LIST_CAP);
    let mut out: Vec<String> = items.take(LIST_CAP).collect();
    if more > 0 {
        out.push(format!("and {more} more"));
    }
    out
}

/// The failed revert steps, one per line, for the log and the owner's DM.
pub(super) fn failed_list(failed: &[Inverse]) -> String {
    capped(failed.iter().map(undo_text))
        .iter()
        .map(|l| format!("- {l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A revert step in words. No server text (a nuker's server name) goes in.
fn undo_text(op: &Inverse) -> String {
    use brim_logging::embed::{channel, role, user};
    match op {
        Inverse::Unban { user: u } => format!("Unban {}", user(*u)),
        Inverse::DeleteChannel { id } => format!("Delete the new channel {}", channel(*id)),
        Inverse::DeleteRole { id } => format!("Delete the new role {}", role(*id)),
        Inverse::DeleteWebhook { id } => format!("Delete the new webhook `{id}`"),
        // Short: ten of these go in the owner's DM (under 2000 characters). "Safe": no staff or
        // dangerous role, and nothing to a quarantined member.
        Inverse::AddRoles { user: u, roles } => {
            format!(
                "Give {} back `{}` safe removed roles",
                user(*u),
                roles.len()
            )
        }
        Inverse::Unquarantine { user: u } => format!("Release {} from quarantine", user(*u)),
        Inverse::Ban { user: u, .. } => format!("Ban {} again", user(*u)),
        Inverse::Timeout { user: u, .. } => format!("Time out {} again", user(*u)),
        Inverse::Reinvite { user: u } => format!("Re-invite {}", user(*u)),
        Inverse::RolePerms { id, .. } => format!("Give {} its permissions back", role(*id)),
        Inverse::DeleteIntegration { id } => format!("Remove the new app `{id}`"),
        Inverse::DeleteEmoji { id } => format!("Delete the new emoji `{id}`"),
        Inverse::DeleteSticker { id } => format!("Delete the new sticker `{id}`"),
        Inverse::DeleteScheduledEvent { id } => format!("Delete the new event `{id}`"),
        Inverse::GuildName { .. } => "Put the server name back".into(),
        Inverse::GuildIcon { .. } => "Put the server icon back".into(),
        Inverse::EndTimeout { user: u, .. } | Inverse::Untimeout { user: u, .. } => {
            format!("End the timeout of {}", user(*u))
        }
        Inverse::Rename { id, role: true, .. } => format!("Put the name of {} back", role(*id)),
        Inverse::Rename { id, .. } => format!("Put the name of {} back", channel(*id)),
    }
}

/// The owner's DM after a nuke report: who, what was done to them, what was undone, what failed
/// and what cannot be undone. Empty sections are left out; under 2000 characters.
pub(crate) fn nuke_dm(
    (case, nuke): (Option<i32>, &str),
    actor: u64,
    done: Contained,
    sum: &RevertSummary,
    logs: Option<&str>,
) -> String {
    use brim_logging::emoji::PANIC;
    let mut s = format!(
        "{PANIC} **A nuke attempt was stopped** on your server.\n**Responsible:** {}\n{}\n**Undone:** {} of {} steps",
        brim_logging::embed::user(actor),
        action_text(done),
        sum.ops - sum.failed.len(),
        sum.ops
    );
    if sum.recreated > 0 {
        s.push_str(&format!("\n**Recreated from backup:** {}", sum.recreated));
    }
    if !sum.failed.is_empty() {
        s.push_str(&format!(
            "\n**Could not undo** (use `/revert` to try again):\n{}",
            failed_list(&sum.failed)
        ));
    }
    let mut never = vec![];
    if !sum.reinvite.is_empty() {
        let who = capped(sum.reinvite.iter().map(|u| format!("<@{u}>")));
        never.push(format!("Kicked, re-invite them: {}", who.join(" ")));
    }
    if sum.missing > 0 {
        never.push(format!(
            "`{}` deleted channels or roles did not come back: no backup holds them, or restoring them failed",
            sum.missing
        ));
    }
    if sum.stripped > 0 {
        never.push(format!(
            "`{}` recreated roles or channels came from an older backup without dangerous permissions: give them back by hand if they should have them",
            sum.stripped
        ));
    }
    if !never.is_empty() {
        s.push_str(&format!(
            "\n**Cannot be undone:**\n- {}",
            never.join("\n- ")
        ));
    }
    s.push_str(&format!("\nCase {}", case_line(case, nuke, done)));
    if let Some(l) = logs {
        s.push_str(&format!("\nDetails: {l}"));
    }
    s
}

/// What happened to the nuker, as the log's action line.
pub(super) fn action_text(done: Contained) -> String {
    match (done.applied, done.bot_role) {
        (Applied::Quarantined, Some(true)) => format!("{YES} **Quarantined**, bot role cleared"),
        (Applied::Quarantined, _) => format!("{YES} **Quarantined**"),
        (Applied::Kicked, _) => format!("{YES} **Kicked** (the bot could not be quarantined)"),
        (Applied::Failed(why), _) => format!("{NO} **NOT quarantined** ({why})"),
        (Applied::Off, _) => format!("{NO} **Not quarantined** (auto quarantine is off)"),
    }
}

/// The log after a nuke is stopped and reverted.
pub(crate) fn report_log(
    (case, nuke): (Option<i32>, &str),
    actor: u64,
    done: Contained,
    why: &str,
    sum: &RevertSummary,
) -> Log {
    let action = action_text(done);
    let reinvite = if sum.reinvite.is_empty() {
        "None".into()
    } else {
        capped(sum.reinvite.iter().map(|u| format!("<@{u}>"))).join(" ")
    };
    let mark = |b: bool| if b { YES } else { NO }.to_string();
    let given = |b: bool, s: String| if b { s } else { String::new() };
    Log::new("Anti Nuke Report:", ALERT)
        .entry("log.anti_nuke.report")
        .fact("CASE", "case", &case_line(case, nuke, done))
        .user_fact("Responsible", "by", actor)
        .fact_text("alert", &action)
        .fact("Reason", "reason", why)
        .section("More Details:")
        .fact("Action Applied", "applied", &mark(done.stopped()))
        .fact("Bot Role Cleansing", "bot_role", &done.bot_role.map_or(String::new(), mark))
        .section("Revert Report:")
        .fact(
            "Reverted",
            "reverted",
            &format!("`{}/{}`", sum.ops - sum.failed.len(), sum.ops),
        )
        .fact("Recreated", "recreated", &format!("`{}`", sum.recreated))
        .fact("Kicked, re-invite", "reinvite", &reinvite)
        .fact(
            "Could not undo",
            "not_undone",
            &given(!sum.failed.is_empty(), format!("\n{}", failed_list(&sum.failed))),
        )
        .fact(
            "Not recreated",
            "not_recreated",
            &given(sum.missing > 0, format!(
                "`{}` deleted channels or roles did not come back: no backup holds them, or restoring them failed. Turn on Backups so anti-nuke can recreate them.",
                sum.missing
            )),
        )
        .fact(
            "Older backup",
            "older_backup",
            &given(sum.stripped > 0, format!(
                "`{}` recreated roles or channels came from an older backup and got no dangerous permissions (role permissions or channel overwrite allows). Give them back by hand if they should have them.",
                sum.stripped
            )),
        )
        // Set by the caller when the case could not be saved.
        .var("not_saved", "")
}

/// A quiet gap this long starts a new nuke case instead of extending the last one.
pub(crate) const NUKE_GAP: Duration =
    Duration::from_secs(brim_core::protect::NUKE_CASE_SECS as u64);

/// Adds the quarantined actor and their reverted ops to the guild's open nuke case and saves it.
pub(super) async fn record_nuke(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    ops: &[Inverse],
    contained: bool,
) -> (String, Result<()>) {
    let seed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos() as u64
        ^ gid.get();
    let case = {
        let mut open = app.nukes.lock().unwrap();
        let entry = open
            .entry(gid.get())
            .or_insert_with(|| (NukeCase::new(seed), Instant::now()));
        if entry.1.elapsed() > NUKE_GAP {
            *entry = (NukeCase::new(seed), Instant::now());
        }
        entry.1 = Instant::now();
        entry.0.add(actor.get(), ops.iter().cloned(), contained);
        entry.0.clone()
    };
    let saved = sqlx::query(
        "INSERT INTO nuke_incidents (guild_id, case_id, data) VALUES ($1,$2,$3)
         ON CONFLICT (guild_id, case_id) DO UPDATE SET data = $3, updated_at = now()",
    )
    .bind(gid.get() as i64)
    .bind(&case.id)
    .bind(sqlx::types::Json(&case))
    .execute(&app.pool)
    .await;
    // The id stays: the next upsert inside NUKE_GAP saves the case under it.
    (case.id, saved.map(drop).map_err(Into::into))
}

/// A guarded change undone without punishment, because the actor's permits could not be read.
pub(super) async fn unsure_log(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    target: Option<Id<UserMarker>>,
    what: &str,
) -> Result<()> {
    let why = "undone where it can be; not quarantined: their permits could not be read";
    undone_log(app, gid, actor, target, what, why).await
}

/// The Action line of a guarded change undone with anti-nuke off.
pub(super) const OFF: &str = "undone where it can be. Anti-nuke is off, so nobody was punished";

/// A guarded change undone without punishment, `action` saying why.
pub(super) async fn undone_log(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    target: Option<Id<UserMarker>>,
    what: &str,
    action: &str,
) -> Result<()> {
    let member = target.map_or(String::new(), |t| mention(t.get()));
    let log = security_log(
        "Anti Nuke",
        "log.anti_nuke.change_undone",
        &[
            ("by", &mention(actor.get())),
            ("member", &member),
            ("alert", &format!("**{what}**")),
            ("action", action),
        ],
    );
    send_log(app, gid.get(), LogKind::AntiNuke, log).await
}
