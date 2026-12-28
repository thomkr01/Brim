//! The guard of roles with a permit: taken back or given back, with its limits against a fight with another bot.
use super::{
    guards::dangerous_given, quarantine::quarantined, report::unsure_log,
    revert::quarantine_and_revert,
};
use crate::{app::App, events::send_log, verify::given::roles_changed};
use anyhow::Result;
use brim_core::permits;
use brim_logging::{embed::user as mention, overlay::security_log, LogKind};
use sqlx::PgPool;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use twilight_http::request::AuditLogReason;
use twilight_model::{
    guild::audit_log::AuditLogEntry,
    id::{
        marker::{GuildMarker, RoleMarker, UserMarker},
        Id,
    },
};

/// Giving a member a role that carries a permit hands out a permit, and with it any whitelist:
/// undone and the actor quarantined, unless an Owner, Extra Owner or Trusted Admin did it.
/// Once the guild's permits belong to user ids, a permit role is taken back from anyone not listed
/// in its permit, whoever gave it, and nobody is punished: a role alone gives no permit (owner decision 2026-11-15).
pub(super) async fn guard_permit_roles(
    app: &App,
    e: &AuditLogEntry,
    actor: Id<UserMarker>,
    punish: bool,
) -> Result<()> {
    let (Some(gid), Some(target)) = (e.guild_id, e.target_id) else {
        return Ok(());
    };
    let added = role_ids(e, true);
    if added.is_empty() {
        return Ok(());
    }
    // A dangerous role is `guard_perms`'s: taken back and logged once, there.
    let ids: Vec<Id<RoleMarker>> = added.iter().map(|r| Id::new(*r as u64)).collect();
    let theirs = dangerous_given(app, gid, &ids).await.unwrap_or_default();
    let added: Vec<i64> = added
        .into_iter()
        .filter(|r| !theirs.contains(&Id::new(*r as u64)))
        .collect();
    // ... but `guard_perms` spares a Trusted Admin, so their dangerous grants are checked below.
    let dangerous: Vec<i64> = theirs.iter().map(|r| r.get() as i64).collect();
    if added.is_empty() && dangerous.is_empty() {
        return Ok(());
    }
    let g = gid.get() as i64;
    let mut roles = permit_roles_in(&app.pool, g, &added).await?;
    let listed = !roles.is_empty() && permits::members_migrated(&app.pool, g).await?;
    if listed {
        let owner = app.guild_info(gid).await?.owner.get() as i64;
        let own = permits::member_roles(&app.pool, g, target.get() as i64, owner).await?;
        roles.retain(|r| !own.contains(&r.0));
    }
    if roles.is_empty() && (listed || dangerous.is_empty()) {
        return Ok(());
    }
    // Unread, the role is taken back but nobody punished (owner decision).
    let level = if listed {
        Ok(permits::Level::None)
    } else {
        match app.guild_info(gid).await {
            Ok(info) => app.level(gid, info.owner, actor).await,
            Err(e) => Err(e),
        }
    };
    // A Trusted Admin is never punished, but only an Owner or Extra Owner hands out a permit
    // with the anti-nuke or quarantine whitelist or View Staff Activity (as the dashboard's keep_exemptions).
    let mut trusted = false;
    let unsure = match level {
        Ok(permits::Level::Owner | permits::Level::ExtraOwner) => return Ok(()),
        Ok(permits::Level::TrustedAdmin) => {
            roles.extend(
                permit_roles_in(&app.pool, g, &dangerous)
                    .await
                    .unwrap_or_default(),
            );
            // Unread: taken back all the same; a Trusted Admin is never punished.
            let exempt = owner_only_roles(&app.pool, g, &roles)
                .await
                .unwrap_or_else(|_| roles.iter().map(|r| r.0).collect());
            roles.retain(|r| exempt.contains(&r.0));
            if roles.is_empty() {
                return Ok(());
            }
            trusted = true;
            false
        }
        Ok(_) => false,
        Err(e) => {
            tracing::warn!(
                ?e,
                "immunity lookup failed, taking the permit role back without punishment"
            );
            true
        }
    };
    // Only dangerous roles came: those are `guard_perms`'s for everyone but a Trusted Admin.
    if roles.is_empty() {
        return Ok(());
    }
    if listed && fight_stopped(app, gid, actor, target.cast()).await {
        return Ok(());
    }
    let rule = if listed {
        "Brim gives a permit's roles only to the members listed in the permit"
    } else if trusted {
        "only an Owner or Extra Owner gives roles of a permit with the anti-nuke or quarantine whitelist or View Staff Activity"
    } else {
        "only an Owner, Extra Owner or Trusted Admin gives permit roles"
    };
    // A failed undo must not spare the actor.
    let (mut failed, mut late) = (vec![], false);
    for &(r, _) in &roles {
        let undo = app
            .http
            .remove_guild_member_role(gid, target.cast(), Id::new(r as u64))
            .reason(if listed {
                "Anti-nuke: Brim gives a permit's roles only to the permit's members"
            } else if trusted {
                "Anti-nuke: roles of a permit with the anti-nuke or quarantine whitelist are given only by an Owner or Extra Owner"
            } else {
                "Anti-nuke: a permit role is given only by an Owner, Extra Owner or Trusted Admin"
            })
            .await;
        if let Err(err) = undo {
            tracing::warn!(?err, "taking a permit role back failed");
            failed.push(r);
            late |= crate::http_err::passing(&err.into());
        }
    }
    // After an outage the sync takes it. A server with no list of permit members has nothing to
    // compare with: its first sync would list whoever holds the role.
    if late && listed {
        crate::permit_sync::sync_later(app, gid).await;
    }
    let names: Vec<String> = roles.iter().map(|r| format!("<@&{}>", r.0)).collect();
    let mut set: Vec<i64> = roles.iter().map(|r| r.0).collect();
    set.sort();
    let key = (gid.get(), actor.get(), set);
    // Only weak permits (a link whitelist, say) are taken back too, but punish nobody: they hold
    // no moderation, dashboard or anti-nuke rights (owner decision, 11-13; bots get no exception).
    let weak = !roles.iter().any(|r| r.1);
    // A migrated guild's owner hears of a fight only from `fight_stopped`: one DM, not two.
    if !weak
        && !listed
        && !trusted
        && owner_dm_due(&mut OWNER_DMS.lock().unwrap(), (gid.get(), actor.get()))
    {
        let name = crate::reply::md(&crate::verify::guild_name(app, gid).await);
        let fix = format!("If {} should give these roles, make them an Extra Owner or Trusted Admin; else keep the permit on a staff role that only staff hand out. A bot (a reaction-role or level bot, say) cannot give permit roles: move the permit off the roles it hands out.", brim_core::people::person(actor));
        let text = format!(
            "**{name}**: {} keeps giving out roles with a staff permit (last: {}). Brim took them back {OWNER_DM_AFTER} times: {rule}. {fix}",
            brim_core::people::person(actor),
            names.join(", ")
        );
        crate::reply::dm_owner(app, gid, "dm.security", &text).await;
    }
    if unsure {
        let what = "gave a member a role that carries a permit";
        return unsure_log(app, gid, actor, Some(target.cast()), what).await;
    }
    if listed || !punish || weak || trusted {
        let why = if listed {
            "The role alone gives no permit"
        } else if trusted {
            "A Trusted Admin is never punished"
        } else if !punish {
            "Anti-nuke is off"
        } else {
            "The permits are weak"
        };
        let Some(repeats) = take_back_log_due(&mut TAKE_BACKS.lock().unwrap(), key, Instant::now())
        else {
            return Ok(());
        };
        let action = format!(
            "{}: {rule}. {why}, so nobody was punished",
            outcome("taken back", &failed, roles.len())
        );
        let repeats = repeats.map_or(String::new(), |(n, since)| {
            repeats_text("taken back", n, since)
        });
        let log = security_log(
            "Anti Nuke",
            "log.anti_nuke.permit_role_taken_back",
            &[
                ("by", &mention(actor.get())),
                ("member", &mention(target.get())),
                ("alert", "**Gave a member a role that carries a permit**"),
                ("roles", &names.join(", ")),
                ("action", &action),
                ("repeats", &repeats),
            ],
        );
        return send_log(app, gid.get(), LogKind::AntiNuke, log).await;
    }
    quarantine_and_revert(
        app,
        gid,
        actor,
        "gave a member a role that carries a permit",
    )
    .await
}

/// A member listed in a permit keeps its roles (owner decision 2026-11-15): a role of it that anyone but
/// Brim removes is given back. Not while a quarantine holds the member's roles.
pub(super) async fn guard_permit_removal(
    app: &App,
    e: &AuditLogEntry,
    actor: Id<UserMarker>,
) -> Result<()> {
    let (Some(gid), Some(target)) = (e.guild_id, e.target_id) else {
        return Ok(());
    };
    let removed = role_ids(e, false);
    let g = gid.get() as i64;
    if removed.is_empty() || !permits::members_migrated(&app.pool, g).await? {
        return Ok(());
    }
    let owner = app.guild_info(gid).await?.owner.get() as i64;
    let own = permits::member_roles(&app.pool, g, target.get() as i64, owner).await?;
    let back: Vec<i64> = removed.into_iter().filter(|r| own.contains(r)).collect();
    if back.is_empty()
        || quarantined(app, gid, target.cast()).await?
        || fight_stopped(app, gid, actor, target.cast()).await
    {
        return Ok(());
    }
    let (mut failed, mut late) = (vec![], false);
    for &r in &back {
        let give = app
            .http
            .add_guild_member_role(gid, target.cast(), Id::new(r as u64))
            .reason(crate::permit_sync::REASON)
            .await;
        if let Err(err) = give {
            tracing::warn!(?err, "giving a permit role back failed");
            failed.push(r);
            late |= crate::http_err::passing(&err.into());
            continue;
        }
        let given = [Id::new(r as u64)];
        if crate::permit_sync::undo_if_held(app, gid, target.cast(), &given).await? {
            return Ok(());
        }
    }
    if late {
        crate::permit_sync::sync_later(app, gid).await;
    }
    let mut set = back.clone();
    set.sort();
    let key = (gid.get(), actor.get(), set);
    let Some(repeats) = take_back_log_due(&mut GIVE_BACKS.lock().unwrap(), key, Instant::now())
    else {
        return Ok(());
    };
    let permit: String = sqlx::query_scalar(
        "SELECT p.name FROM permit_members m JOIN permits p ON p.id = m.permit_id
         WHERE m.guild_id = $1 AND m.user_id = $2",
    )
    .bind(g)
    .bind(target.get() as i64)
    .fetch_optional(&app.pool)
    .await?
    .unwrap_or_default();
    let names: Vec<String> = back.iter().map(|r| format!("<@&{r}>")).collect();
    let action = format!(
        "{}: Brim gives a permit's roles to its listed members. Nobody was punished",
        outcome("given back", &failed, back.len())
    );
    let repeats = repeats.map_or(String::new(), |(n, since)| {
        repeats_text("given back", n, since)
    });
    let log = security_log(
        "Anti Nuke",
        "log.anti_nuke.permit_role_given_back",
        &[
            ("by", &mention(actor.get())),
            ("member", &mention(target.get())),
            (
                "alert",
                "**Removed a permit role from a member listed in the permit**",
            ),
            ("permit", &permit),
            ("roles", &names.join(", ")),
            ("action", &action),
            ("repeats", &repeats),
        ],
    );
    send_log(app, gid.get(), LogKind::AntiNuke, log).await
}

/// The role ids an entry added (`added`) or removed.
pub(super) fn role_ids(e: &AuditLogEntry, added: bool) -> Vec<i64> {
    let ids = roles_changed(e, added).into_iter();
    ids.map(|r| r.get() as i64).collect()
}

/// What a take-back or give-back of `all` roles did: `done`, or which roles failed.
pub(super) fn outcome(done: &str, failed: &[i64], all: usize) -> String {
    let f: Vec<String> = failed.iter().map(|r| format!("<@&{r}>")).collect();
    match failed.len() {
        0 => done.into(),
        n if n == all => format!("failed, not {done}"),
        _ => format!("{done}, except {} (failed)", f.join(", ")),
    }
}

/// After this many take-backs plus give-backs on one (guild, actor, member) in
/// [`TAKE_BACK_LOG_EVERY`], Brim reverts them only once per [`FIGHT_SLOW`] for the rest of
/// that window: another bot or user fights it, and each revert feeds the loop. It never stops: a
/// stop would leave the role where the fighter put it.
pub(super) const FIGHT_MAX: u32 = 5;
const FIGHT_SLOW: Duration = Duration::from_secs(60);
/// Per (guild, actor, member): when the window started, how many reverts it counted, and when
/// the last one was done.
pub(super) type Fights = HashMap<(u64, u64, u64), (Instant, u32, Instant)>;
static FIGHTS: std::sync::LazyLock<std::sync::Mutex<Fights>> =
    std::sync::LazyLock::new(Default::default);

/// Counts one revert of (guild, actor, member) in its window: the count, and whether to revert
/// now. In memory: a restart starts over.
pub(super) fn fight_count(m: &mut Fights, key: (u64, u64, u64), now: Instant) -> (u32, bool) {
    m.retain(|_, (at, _, _)| now.duration_since(*at) < TAKE_BACK_LOG_EVERY);
    if m.len() > 10_000 {
        crate::caps::drop_biggest(m, |k| k.0);
    }
    let (_, n, last) = m.entry(key).or_insert((now, 0, now));
    *n = n.saturating_add(1);
    let due = *n <= FIGHT_MAX || now.duration_since(*last) >= FIGHT_SLOW;
    if due {
        *last = now;
    }
    (*n, due)
}

/// Whether Brim skips this revert of `actor`'s permit role change on `target` (past
/// [`FIGHT_MAX`], within [`FIGHT_SLOW`] of the last); the first time past it sends one log and
/// one owner DM.
async fn fight_stopped(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    target: Id<UserMarker>,
) -> bool {
    let key = (gid.get(), actor.get(), target.get());
    let (n, due) = fight_count(&mut FIGHTS.lock().unwrap(), key, Instant::now());
    if n == FIGHT_MAX + 1 {
        let what = format!("{actor_p} changed the permit roles of {target_p} {FIGHT_MAX} times in 10 minutes, and Brim set them back each time. Another bot or user keeps changing this member's permit roles and should be stopped; for 10 minutes Brim sets them back at most once a minute.", actor_p = brim_core::people::person(actor), target_p = brim_core::people::person(target));
        let log = security_log(
            "Anti Nuke",
            "log.anti_nuke.permit_roles_slowed",
            &[
                ("by", &mention(actor.get())),
                ("member", &mention(target.get())),
                ("alert", "**Slowed down reverting a member's permit roles**"),
                ("action", &what),
            ],
        );
        if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
            tracing::warn!(?e, "permit fight log failed");
        }
        let name = crate::reply::md(&crate::verify::guild_name(app, gid).await);
        crate::reply::dm_owner(app, gid, "dm.security", &format!("**{name}**: {what}")).await;
    }
    !due
}

/// Whether the member update path, which knows no actor, skips taking `target`'s permit roles in
/// `guild`: a fight on them is past [`FIGHT_MAX`] and one was reverted in the last [`FIGHT_SLOW`].
/// Else a revert now counts as that minute's one.
pub(crate) fn permit_fight_stopped(guild: u64, target: u64) -> bool {
    fight_held(&mut FIGHTS.lock().unwrap(), guild, target, Instant::now())
}

pub(super) fn fight_held(m: &mut Fights, guild: u64, target: u64, now: Instant) -> bool {
    let mut lasts: Vec<&mut Instant> = m
        .iter_mut()
        .filter(|(k, (at, n, _))| {
            k.0 == guild
                && k.2 == target
                && *n > FIGHT_MAX
                && now.duration_since(*at) < TAKE_BACK_LOG_EVERY
        })
        .map(|(_, f)| &mut f.2)
        .collect();
    if lasts.iter().any(|l| now.duration_since(**l) < FIGHT_SLOW) {
        return true;
    }
    for l in &mut lasts {
        **l = now;
    }
    false
}

/// The log's "Repeats" line: `n` take-backs (or give-backs) since `since`, not logged one by one.
fn repeats_text(what: &str, n: u32, since: Instant) -> String {
    let at = crate::app::now_secs() - since.elapsed().as_secs() as i64;
    format!("{what} {n} times since <t:{at}:R>, not logged one by one")
}

/// After this many take-backs by one (guild, actor) with a staff permit, the owner gets one DM
/// (owner decision: staff permits only).
const OWNER_DM_AFTER: u32 = 5;
/// Take-backs per (guild, actor), and the pairs whose owner was DMed already.
#[derive(Default)]
pub(super) struct OwnerDms {
    pub(super) counts: HashMap<(u64, u64), u32>,
    // shortcut: grows by one per DM sent and is never pruned; DMs are rare, prune if that changes.
    sent: std::collections::HashSet<(u64, u64)>,
}
static OWNER_DMS: std::sync::LazyLock<std::sync::Mutex<OwnerDms>> =
    std::sync::LazyLock::new(Default::default);

/// Counts a take-back; true once per (guild, actor), at the [`OWNER_DM_AFTER`]th. The size cap
/// clears only the counts, so it never sends again. In memory: a restart may DM again.
pub(super) fn owner_dm_due(m: &mut OwnerDms, key: (u64, u64)) -> bool {
    if m.sent.contains(&key) {
        return false;
    }
    if m.counts.len() > 10_000 {
        crate::caps::drop_biggest(&mut m.counts, |k| k.0);
    }
    let n = m.counts.entry(key).or_insert(0);
    *n = n.saturating_add(1);
    if *n < OWNER_DM_AFTER {
        return false;
    }
    m.counts.remove(&key);
    m.sent.insert(key)
}

/// How often a take-back of one (guild, actor, role set) is logged; repeats in between are counted.
pub(super) const TAKE_BACK_LOG_EVERY: Duration = Duration::from_secs(600);

/// Per (guild, actor, sorted role set): when its take-back was last logged, and how many came since.
pub(super) type TakeBacks = HashMap<(u64, u64, Vec<i64>), (Instant, u32)>;
pub(super) static TAKE_BACKS: std::sync::LazyLock<std::sync::Mutex<TakeBacks>> =
    std::sync::LazyLock::new(Default::default);
/// The same throttle for permit roles given back to a listed member (a role-stripping bot loops).
static GIVE_BACKS: std::sync::LazyLock<std::sync::Mutex<TakeBacks>> =
    std::sync::LazyLock::new(Default::default);

/// Whether this take-back is logged: `None` counts it as a repeat; `Some` logs it, with the
/// repeats since the last log (and that log's time) when there were any.
pub(super) fn take_back_log_due(
    m: &mut TakeBacks,
    key: (u64, u64, Vec<i64>),
    now: Instant,
) -> Option<Option<(u32, Instant)>> {
    let fresh = |at: &Instant| now.duration_since(*at) < TAKE_BACK_LOG_EVERY;
    // Expired entries without repeats hold nothing to tell.
    m.retain(|_, (at, n)| *n > 0 || fresh(at));
    if m.len() > 10_000 {
        crate::caps::drop_biggest(m, |k| k.0);
    }
    match m.get_mut(&key) {
        Some((at, n)) if fresh(at) => {
            *n += 1;
            None
        }
        Some((at, n)) => {
            let was = (*n, *at);
            (*at, *n) = (now, 0);
            Some(Some(was))
        }
        None => {
            m.insert(key, (now, 0));
            Some(None)
        }
    }
}

/// Which of `roles` carry a permit or a level in the guild, and whether one of their permits is
/// guarded (any perm or flag outside `permits::WEAK_PERMS`, `WEAK_WHITELIST`). A level role
/// (Trusted Admin, Owner) is always guarded.
pub(super) async fn permit_roles_in(
    pool: &PgPool,
    guild: i64,
    roles: &[i64],
) -> Result<Vec<(i64, bool)>> {
    Ok(sqlx::query_as(
        "SELECT role_id, bool_or(guarded) FROM (
           SELECT r.role_id, NOT (p.perms <@ $3 AND p.whitelist <@ $4) AS guarded FROM permit_roles r
           JOIN permits p ON p.id = r.permit_id WHERE r.guild_id = $1 AND r.role_id = ANY($2)
           UNION ALL SELECT role_id, true FROM level_roles WHERE guild_id = $1 AND role_id = ANY($2)
         ) x GROUP BY role_id",
    )
    .bind(guild)
    .bind(roles)
    .bind(permits::WEAK_PERMS)
    .bind(permits::WEAK_WHITELIST)
    .fetch_all(pool)
    .await?)
}

/// The roles among `roles` whose permit has a flag only an Owner or Extra Owner may hand out: the
/// anti-nuke or quarantine whitelist (`all`, `antinuke`, `quarantine`, `wl_*`) or View Staff Activity.
pub(super) async fn owner_only_roles(
    pool: &PgPool,
    guild: i64,
    roles: &[(i64, bool)],
) -> Result<Vec<i64>> {
    let ids: Vec<i64> = roles.iter().map(|r| r.0).collect();
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT r.role_id FROM permit_roles r JOIN permits p ON p.id = r.permit_id
         WHERE r.guild_id = $1 AND r.role_id = ANY($2)
           AND (p.whitelist && ARRAY['all', 'antinuke', 'quarantine']
                OR EXISTS (SELECT 1 FROM unnest(p.whitelist) w WHERE left(w, 3) = 'wl_')
                OR 'mod_stats' = ANY(p.perms))",
    )
    .bind(guild)
    .bind(&ids)
    .fetch_all(pool)
    .await?)
}
