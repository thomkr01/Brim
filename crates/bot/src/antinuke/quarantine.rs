//! The quarantine of a member: the row with the saved roles, the role, and a rejoin.
use super::{
    contain::{contain, Applied, Contained},
    enforce::dangerous_below_bot,
    first_in,
    hold::note_rejoin,
    report::{action_text, open_case},
};
use crate::{
    app::{now_secs, App, GuildCfg},
    events::send_log,
};
use anyhow::Result;
use brim_antinuke::{has_dangerous, Inverse};
use brim_core::jobs;
use brim_logging::{
    embed::{user as mention, NO},
    overlay::security_log,
    LogKind,
};
use serde_json::json;
use sqlx::{
    types::chrono::{DateTime, Utc},
    PgPool,
};
use std::time::Duration;
use twilight_http::request::AuditLogReason;
use twilight_http_ratelimiting::pace;
use twilight_model::id::{
    marker::{GuildMarker, RoleMarker, UserMarker},
    Id,
};

/// Which quarantine a `quarantines` row holds (`on_join`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Kind {
    /// Anti-nuke, staff, the Raider List, a rate limit.
    Real,
    /// Verification's quarantine on join: verifying lifts it.
    Join,
    /// Verification's time limit: a join quarantine only when the member has no roles to save,
    /// as before the flag existed (the owner has not decided whether verifying lifts it).
    Deadline,
    /// Puts an existing quarantine back on (a rejoin, sticky roles): the row keeps its saved
    /// roles, and `on_join` says which kind it is.
    Again(bool),
}

/// Strips the member's roles (saving them) so their permissions are gone. Bots go through
/// [`contain`].
pub(crate) async fn quarantine_as(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    reason: Option<&str>,
    kind: Kind,
) -> Result<()> {
    // Containment comes first: an unreadable config quarantines with the defaults (no
    // Quarantine role known, so every role that can be taken goes).
    let read = app.cfg(gid.get()).await;
    let cfg_ok = read.is_ok();
    let cfg = read.unwrap_or_else(|e| {
        tracing::warn!(
            ?e,
            "reading the config for a quarantine failed, using the defaults"
        );
        Default::default()
    });
    // Without the config the Quarantine role is unknown: a member with a row keeps the role that
    // holds them, and loses only dangerous ones. A failed row read contains as usual.
    if !cfg_ok && quarantined(app, gid, user).await.unwrap_or(false) {
        return strip_dangerous(app, gid, user).await;
    }
    let member = app.http.guild_member(gid, user).await?.model().await?;
    // Read before the row is written, so a failed read leaves no quarantine row behind.
    let (q, managed) = quarantine_parts(app, gid, &cfg).await?;
    if q.is_none() && cfg.antinuke.quarantine_role.is_some() {
        quarantine_role_missing(app, gid).await;
    }
    let roles = role_list(q, &member.roles, |r| managed.contains(r));
    let saved: Vec<i64> = member.roles.iter().map(|r| r.get() as i64).collect();
    let (on_join, released) = row_flags(kind, cfg_ok, other_roles(&member.roles, q, &managed));
    // Saved before the roles go, so a crash between the two never loses them. A second
    // quarantine keeps the first saved list, unless a new real one finds the member holding
    // other roles again in the same membership (released by hand): then the old list is stale.
    let (g, u) = (gid.get() as i64, user.get() as i64);
    let joined = member
        .joined_at
        .and_then(|t| DateTime::from_timestamp_micros(t.as_micros()));
    let row = (
        saved.as_slice(),
        on_join,
        released.then_some(joined).flatten(),
    );
    let old = save_row(&app.pool, (g, u), row).await?;
    let update = app.http.update_guild_member(gid, user).roles(&roles);
    let update = match reason {
        Some(r) => update.reason(r),
        None => update,
    };
    if let Err(e) = update.await {
        // Role too low or permission missing: they are not quarantined, so the row goes back.
        restore_row(&app.pool, (g, u), old).await?;
        return Err(e.into());
    }
    // A join quarantine is only "not verified yet": no punishment, links stay.
    if kind != Kind::Join {
        crate::invite_cmds::revoke_links_later(app, gid, user);
    }
    // The member is quarantined: a missing revert row must not report them as free.
    if let Err(e) = record_quarantine(app, gid, user).await {
        tracing::warn!(?e, "logging the quarantine for the revert center failed");
    }
    Ok(())
}

/// [`quarantine_as`] without the config, for a member with a row: a released, re-armed member may
/// hold staff roles again, so every role with dangerous permissions goes. Ok only while they look
/// held (at most one role besides managed ones: the Quarantine role) and keep nothing dangerous.
async fn strip_dangerous(app: &App, gid: Id<GuildMarker>, user: Id<UserMarker>) -> Result<()> {
    let info = match crate::lockdown::unlocked_info(app, gid).await {
        Ok(i) => i,
        Err(e) => {
            tracing::warn!(?e, "reading the locks failed, judging live permissions");
            app.guild_info(gid).await?
        }
    };
    let member = app.http.guild_member(gid, user).await?.model().await?;
    let bad = dangerous_below_bot(
        &member.roles,
        &info.role_perms,
        0,
        &info.roles,
        info.bot_top,
    );
    let bad: Vec<_> = bad
        .into_iter()
        .filter(|r| !info.managed.contains(r))
        .collect();
    if !bad.is_empty() {
        let keep: Vec<_> = member
            .roles
            .iter()
            .filter(|r| !bad.contains(r))
            .copied()
            .collect();
        app.http.update_guild_member(gid, user).roles(&keep).await?;
    }
    let left = member
        .roles
        .iter()
        .filter(|r| !bad.contains(r) && !info.managed.contains(r))
        .count();
    // A dangerous role the bot cannot take (above it, or managed) still leaves them armed.
    let armed = member
        .roles
        .iter()
        .any(|r| !bad.contains(r) && info.role_perms.get(r).is_some_and(|p| has_dangerous(*p)));
    anyhow::ensure!(
        left <= 1 && !armed,
        "the settings could not be read, so only roles with dangerous permissions were taken"
    );
    Ok(())
}

/// A `quarantines` row: saved roles, on_join, created_at.
type Row = (Vec<i64>, bool, DateTime<Utc>);

/// Which row version [`save_row`] wrote (`xmin`, new on every write), and the row it replaced
/// (None after an insert).
#[derive(Debug, PartialEq)]
pub(super) struct Saved {
    pub(super) inserted: bool,
    version: i64,
    pub(super) old: Option<Row>,
}

/// Writes the quarantine row. A real quarantine wins over a join one. `released`: the member
/// holds other roles again and joined at this time; when that was before the row's quarantine,
/// the saved list is stale, so today's roles are saved and the quarantine starts again.
pub(super) async fn save_row(
    pool: &PgPool,
    (g, u): (i64, i64),
    (saved, on_join, released): (&[i64], bool, Option<DateTime<Utc>>),
) -> Result<Saved> {
    type Out = (
        bool,
        i64,
        Option<Vec<i64>>,
        Option<bool>,
        Option<DateTime<Utc>>,
    );
    let r: Out = sqlx::query_as(
        "WITH old AS (SELECT saved_roles, on_join, created_at FROM quarantines
                      WHERE guild_id = $1 AND user_id = $2)
         INSERT INTO quarantines AS q (guild_id, user_id, saved_roles, on_join) VALUES ($1, $2, $3, $4)
         ON CONFLICT (guild_id, user_id) DO UPDATE SET
             saved_roles = CASE WHEN $5 < q.created_at THEN EXCLUDED.saved_roles ELSE q.saved_roles END,
             created_at = CASE WHEN $5 < q.created_at THEN now() ELSE q.created_at END,
             on_join = q.on_join AND EXCLUDED.on_join
         RETURNING q.xmax = 0, q.xmin::text::bigint,
                   (SELECT saved_roles FROM old), (SELECT on_join FROM old), (SELECT created_at FROM old)",
    )
    .bind(g)
    .bind(u)
    .bind(saved)
    .bind(on_join)
    .bind(released)
    .fetch_one(pool)
    .await?;
    let old = match (r.2, r.3, r.4) {
        (Some(s), Some(j), Some(at)) if !r.0 => Some((s, j, at)),
        _ => None,
    };
    Ok(Saved {
        inserted: r.0,
        version: r.1,
        old,
    })
}

/// Undoes [`save_row`] only while the row is still the version it wrote, so a quarantine written
/// meanwhile (even an identical one) is never deleted or downgraded.
pub(super) async fn restore_row(pool: &PgPool, (g, u): (i64, i64), s: Saved) -> Result<()> {
    let q = match (s.inserted, s.old) {
        (true, _) => sqlx::query(
            "DELETE FROM quarantines WHERE guild_id = $1 AND user_id = $2 AND xmin::text::bigint = $3",
        )
        .bind(g)
        .bind(u),
        (false, Some(old)) => sqlx::query(
            "UPDATE quarantines SET saved_roles = $1, on_join = $2, created_at = $3
             WHERE guild_id = $4 AND user_id = $5 AND xmin::text::bigint = $6",
        )
        .bind(old.0)
        .bind(old.1)
        .bind(old.2)
        .bind(g)
        .bind(u),
        (false, None) => return Ok(()),
    };
    q.bind(s.version).execute(pool).await?;
    Ok(())
}

/// Brim takes `role` from `user` (None: from everyone) for good: it also leaves the lists that a
/// release from quarantine and a rejoin give back.
pub(crate) async fn forget_saved_role(
    pool: &PgPool,
    gid: Id<GuildMarker>,
    user: Option<Id<UserMarker>>,
    role: Id<RoleMarker>,
) -> sqlx::Result<()> {
    for q in [
        "UPDATE quarantines SET saved_roles = array_remove(saved_roles, $3)
         WHERE guild_id = $1 AND ($2::bigint IS NULL OR user_id = $2) AND $3 = ANY(saved_roles)",
        "UPDATE member_roles SET roles = array_remove(roles, $3)
         WHERE guild_id = $1 AND ($2::bigint IS NULL OR user_id = $2) AND $3 = ANY(roles)",
    ] {
        sqlx::query(q)
            .bind(gid.get() as i64)
            .bind(user.map(|u| u.get() as i64))
            .bind(role.get() as i64)
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// The quarantine role while it still exists in Discord, and the managed roles, read live.
pub(super) async fn quarantine_parts(
    app: &App,
    gid: Id<GuildMarker>,
    cfg: &GuildCfg,
) -> Result<(Option<Id<RoleMarker>>, Vec<Id<RoleMarker>>)> {
    let live = app.http.roles(gid).await?.models().await?;
    let q = cfg
        .antinuke
        .quarantine_role
        .filter(|q| live.iter().any(|r| r.id == *q));
    let managed = live
        .into_iter()
        .filter(|r| r.managed)
        .map(|r| r.id)
        .collect();
    Ok((q, managed))
}

/// The job that gives the members in quarantine the Quarantine role saved since ([`role_saved`]).
pub(crate) const ROLE_MOVE: &str = "quarantine_role_move";
/// Members of one step of [`role_move`].
const MOVE_STEP: i64 = 50;

/// Queues [`ROLE_MOVE`] when the saved `version` (the newest when unknown) set another Quarantine
/// role than the version before it and members are held: they have the old role, or none when it
/// was deleted.
pub(crate) async fn role_saved(
    app: &App,
    gid: Id<GuildMarker>,
    version: Option<i32>,
) -> Result<()> {
    let g = gid.get() as i64;
    let newest_first: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT config #>> '{antinuke,quarantine_role}' FROM guild_config
         WHERE guild_id = $1 AND ($2::int IS NULL OR version <= $2)
           AND EXISTS (SELECT 1 FROM quarantines WHERE guild_id = $1)
         ORDER BY version DESC LIMIT 2",
    )
    .bind(g)
    .bind(version)
    .fetch_all(&app.pool)
    .await?;
    let old = newest_first.get(1).cloned().flatten();
    if newest_first
        .first()
        .is_none_or(|new| new.is_none() || *new == old)
    {
        return Ok(());
    }
    jobs::enqueue(&app.pool, g, ROLE_MOVE, json!({ "old": old }), now_secs()).await?;
    Ok(())
}

/// Job [`ROLE_MOVE`]: each member in quarantine gets the Quarantine role as it is saved now and loses
/// `old`. It waits while Brim protects the server and goes on from its saved place. A refusal that
/// would meet every member ends it.
pub(crate) async fn role_move(
    app: &App,
    gid: Id<GuildMarker>,
    walk: &crate::scheduler::Walk,
    old: Option<Id<RoleMarker>>,
) -> Result<()> {
    crate::http_err::short_waits(move_walk(app, gid, walk, old)).await
}

async fn move_walk(
    app: &App,
    gid: Id<GuildMarker>,
    walk: &crate::scheduler::Walk,
    old: Option<Id<RoleMarker>>,
) -> Result<()> {
    let mut after = walk.after().map_or(0, |u| u.get() as i64);
    loop {
        if crate::protecting::now(app, gid).await?.is_some() {
            return walk.wait(app).await;
        }
        let Some(role) = app.cfg(gid.get()).await?.antinuke.quarantine_role else {
            return Ok(());
        };
        let info = app.guild_info(gid).await?;
        let old = old.filter(|o| *o != role && info.roles.contains_key(o));
        let held: Vec<i64> = sqlx::query_scalar(
            "SELECT user_id FROM quarantines WHERE guild_id = $1 AND user_id > $2
             ORDER BY user_id LIMIT $3",
        )
        .bind(gid.get() as i64)
        .bind(after)
        .bind(MOVE_STEP)
        .fetch_all(&app.pool)
        .await?;
        let Some(last) = held.last().copied() else {
            return Ok(());
        };
        let moved = move_step(app, gid, &held, (role, old), &info).await;
        free_released(app, gid, &held, role).await?;
        moved?;
        after = last;
        walk.done_to(app, Id::new(last as u64)).await?;
    }
}

/// One step of [`move_walk`]. An error ends it; the next try reads the step again.
async fn move_step(
    app: &App,
    gid: Id<GuildMarker>,
    held: &[i64],
    (role, old): (Id<RoleMarker>, Option<Id<RoleMarker>>),
    info: &crate::hierarchy::GuildInfo,
) -> Result<()> {
    const WHY: &str = "The server has a new Quarantine role";
    for user in held.iter().filter_map(|u| Id::new_checked(*u as u64)) {
        let Some(m) = crate::http_err::member(&app.http, gid, user).await? else {
            continue;
        };
        // A row stays after a release by hand: only a member still held in Discord gets the role.
        let still_held = match old {
            Some(old) => m.roles.contains(&old),
            None => m.roles.iter().all(|r| info.managed.contains(r)),
        };
        if !still_held {
            continue;
        }
        let give = app.http.add_guild_member_role(gid, user, role);
        if let Err(e) = give.reason(WHY).await {
            // They left: a rejoin quarantines them with the new role.
            if crate::http_err::api_code(&e) == Some(10007) {
                continue;
            }
            return Err(anyhow::Error::from(e).context("giving the new Quarantine role"));
        }
        if let Some(old) = old {
            let take = app.http.remove_guild_member_role(gid, user, old);
            if let Err(e) = take.reason(WHY).await {
                tracing::warn!(?e, %gid, %user, "taking the old Quarantine role failed");
            }
        }
    }
    Ok(())
}

/// A release while the step ran did not see the role it gave: it goes again. The pause covers a
/// release that has set the roles and has not dropped its row yet.
async fn free_released(
    app: &App,
    gid: Id<GuildMarker>,
    users: &[i64],
    role: Id<RoleMarker>,
) -> Result<()> {
    tokio::time::sleep(Duration::from_secs(1)).await;
    let free: Vec<i64> = sqlx::query_scalar(
        "SELECT u FROM unnest($2::bigint[]) u WHERE NOT EXISTS (
           SELECT 1 FROM quarantines WHERE guild_id = $1 AND user_id = u)",
    )
    .bind(gid.get() as i64)
    .bind(users)
    .fetch_all(&app.pool)
    .await?;
    for user in free.into_iter().filter_map(|u| Id::new_checked(u as u64)) {
        let back = app.http.remove_guild_member_role(gid, user, role);
        let back = back.reason("The member was released meanwhile");
        if let Err(e) = pace::hand_back(Duration::MAX, async { back.await }).await {
            tracing::warn!(?e, %gid, %user, "taking the Quarantine role from a released member failed");
        }
    }
    Ok(())
}

/// A deleted Quarantine role: members are still stripped (to their managed roles), and staff
/// learn why they no longer get the role (at most every 10 minutes, a raid quarantines many).
async fn quarantine_role_missing(app: &App, gid: Id<GuildMarker>) {
    tracing::warn!(guild = gid.get(), "quarantine role missing");
    if !first_in(("q_missing", gid.get(), 0), Some(Duration::from_secs(600))) {
        return;
    }
    let alert = format!("{NO} **Quarantine role missing**");
    let log = security_log(
        "Anti Nuke",
        "log.anti_nuke.quarantine_role_missing",
        &[("alert", &alert)],
    );
    if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
        tracing::warn!(?e, "quarantine role missing log failed");
    }
}

/// The whole role list a member (who holds `member` now) gets when Brim sets it to `wanted`:
/// Discord refuses a list that adds or drops a managed (bot, booster or integration) role, so
/// those they hold stay and no other is sent.
pub(crate) fn role_list(
    wanted: impl IntoIterator<Item = Id<RoleMarker>>,
    member: &[Id<RoleMarker>],
    managed: impl Fn(&Id<RoleMarker>) -> bool,
) -> Vec<Id<RoleMarker>> {
    wanted
        .into_iter()
        .filter(|r| !managed(r))
        .chain(member.iter().copied().filter(&managed))
        .collect()
}

/// The member holds only what [`role_list`] leaves: they are still held in Discord.
pub(super) fn held(
    member: &[Id<RoleMarker>],
    quarantine: Option<Id<RoleMarker>>,
    managed: &[Id<RoleMarker>],
) -> bool {
    quarantine.is_none_or(|q| member.contains(&q)) && !other_roles(member, quarantine, managed)
}

/// The row's (on_join, released) for a quarantine of `kind`; `other`: [`other_roles`].
/// Without the config the Quarantine role is unknown and counts as "other", so neither may
/// change the row: on_join true keeps the row's value (`save_row` ANDs it), and the saved roles
/// stay.
pub(super) fn row_flags(kind: Kind, cfg_ok: bool, other: bool) -> (bool, bool) {
    let on_join = match kind {
        Kind::Real => false,
        Kind::Join => true,
        Kind::Deadline => !cfg_ok || !other,
        Kind::Again(j) => j,
    };
    (on_join, cfg_ok && kind == Kind::Real && other)
}

/// The member holds a role [`role_list`] would take.
fn other_roles(
    member: &[Id<RoleMarker>],
    quarantine: Option<Id<RoleMarker>>,
    managed: &[Id<RoleMarker>],
) -> bool {
    member
        .iter()
        .any(|r| Some(*r) != quarantine && !managed.contains(r))
}

/// Logs the bot's quarantine so the revert center can undo it. Written after the role change
/// succeeded, so a failed quarantine never leaves an unquarantine to run.
pub(super) async fn record_quarantine(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
) -> Result<()> {
    sqlx::query("INSERT INTO action_log (guild_id, actor_id, action, target_id, inverse) VALUES ($1,$2,$3,$4,$5)")
        .bind(gid.get() as i64)
        .bind(app.me.get() as i64)
        .bind("quarantine")
        .bind(user.get() as i64)
        .bind(json!(Inverse::Unquarantine { user: user.get() }))
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// Quarantine without a revert (a command-rate-limit breach, a deleted verification channel).
/// A bot also loses its managed role's permissions, as in a nuke.
pub(crate) async fn quarantine_actor(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    why: &str,
) -> Result<Contained> {
    let done = contain(app, gid, actor, None, Kind::Real).await?;
    if done.applied == Applied::Quarantined {
        crate::reply::queue_quarantine_dm(app, gid, actor).await;
    }
    // Best effort: the quarantine worked, so the log must go out.
    let case = match open_case(app, gid, actor, why).await {
        Ok(c) => format!("`{c}`"),
        Err(e) => {
            tracing::warn!(?e, "opening a quarantine case failed");
            "not saved".into()
        }
    };
    let log = security_log(
        "Anti Nuke",
        "log.anti_nuke.quarantined",
        &[
            ("case", &case),
            ("by", &mention(actor.get())),
            ("alert", &action_text(done)),
            ("reason", why),
        ],
    );
    send_log(app, gid.get(), LogKind::AntiNuke, log).await?;
    Ok(done)
}

/// A `quarantines` row exists: anti-nuke, staff or verification's join quarantine holds them.
pub(crate) async fn quarantined(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
) -> Result<bool> {
    Ok(quarantine_kind(app, gid, user).await?.is_some())
}

/// The row's `on_join` (verification's join quarantine), or None without a row.
pub(crate) async fn quarantine_kind(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
) -> Result<Option<bool>> {
    Ok(
        sqlx::query_scalar("SELECT on_join FROM quarantines WHERE guild_id = $1 AND user_id = $2")
            .bind(gid.get() as i64)
            .bind(user.get() as i64)
            .fetch_optional(&app.pool)
            .await?,
    )
}

/// What [`requarantine_rejoin`] found.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Rejoin {
    Free,
    /// Quarantined again (anti-nuke, staff, the Raider List).
    Held,
    /// Back in verification's join quarantine: still has to verify.
    Verifying,
}

/// Leaving does not end a quarantine: a member who rejoins while their quarantine row exists is
/// contained again.
pub(crate) async fn requarantine_rejoin(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
) -> Result<Rejoin> {
    let Some(on_join) = quarantine_kind(app, gid, user).await? else {
        return Ok(Rejoin::Free);
    };
    // With verification off nobody can verify out of a join quarantine: it ends (as in N1).
    if on_join && !app.cfg(gid.get()).await?.verification.enabled {
        sqlx::query("DELETE FROM quarantines WHERE guild_id = $1 AND user_id = $2 AND on_join")
            .bind(gid.get() as i64)
            .bind(user.get() as i64)
            .execute(&app.pool)
            .await?;
        return Ok(Rejoin::Free);
    }
    // Before the roles go: an autorole bot can act at once.
    note_rejoin(gid, user);
    let done = contain(app, gid, user, None, Kind::Again(on_join)).await?;
    // Not verified yet is not an anti-nuke matter.
    if on_join {
        return Ok(Rejoin::Verifying);
    }
    if done.applied == Applied::Quarantined {
        crate::reply::queue_quarantine_dm(app, gid, user).await;
    }
    let log = security_log(
        "Anti Nuke",
        "log.anti_nuke.quarantined_rejoined",
        &[
            ("member", &mention(user.get())),
            ("alert", &action_text(done)),
        ],
    );
    if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
        tracing::warn!(?e, "rejoin quarantine log failed");
    }
    Ok(Rejoin::Held)
}

/// A bot account; a failed lookup counts as no bot, so the hold punishes as before.
pub(crate) async fn is_bot(app: &App, user: Id<UserMarker>) -> bool {
    async { anyhow::Ok(app.http.user(user).await?.model().await?.bot) }
        .await
        .unwrap_or(false)
}
