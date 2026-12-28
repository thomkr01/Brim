//! Permits belong to user ids (owner decision 2026-11-15). Brim gives a permit's roles to the members
//! listed in it and takes them from everyone else, and forgets who left the server.
use anyhow::Result;
use brim_core::permits::{self, Level};
use brim_logging::{overlay::security_log, Log, LogKind};
use futures_util::StreamExt;
use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex},
    time::Duration,
};
use twilight_http::request::AuditLogReason;
use twilight_http_ratelimiting::pace;
use twilight_model::{
    gateway::payload::incoming::MemberUpdate,
    guild::Member,
    id::{
        marker::{GuildMarker, RoleMarker, UserMarker},
        Id,
    },
};

use crate::{app::App, events::send_log, http_err};

/// Audit log reason of every permit role Brim gives.
pub(crate) const REASON: &str = "Permit: Brim gives this role to the permit's members";

static RUNS: LazyLock<Mutex<HashMap<u64, Arc<tokio::sync::Mutex<()>>>>> =
    LazyLock::new(Default::default);

fn run_lock(gid: Id<GuildMarker>) -> Arc<tokio::sync::Mutex<()>> {
    let mut all = RUNS.lock().unwrap();
    all.retain(|_, l| Arc::strong_count(l) > 1);
    all.entry(gid.get()).or_default().clone()
}

/// GuildCreate and job `permit_sync` (the dashboard queues it after a permits save). A big
/// server that was paged once is synced by id ([`lean`]); everything else pages every member
/// ([`walk`]). Nobody is punished. An outage or a long wait of Discord fails the job, and the next
/// try changes what is left.
pub async fn sync(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    http_err::short_waits(sync_now(app, gid)).await
}

/// Queues a sync for a change of a permit role that an outage stopped.
pub(crate) async fn sync_later(app: &App, gid: Id<GuildMarker>) {
    let (g, at) = (gid.get() as i64, crate::app::now_secs() + 10);
    if let Err(e) = brim_core::jobs::enqueue_once(&app.pool, g, "permit_sync", at).await {
        tracing::error!(?e, %gid, "queueing the permit sync failed");
    }
}

async fn sync_now(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    // One run per guild: GuildCreate and a queued job can meet.
    let _one = run_lock(gid).lock_owned().await;
    // A failure inside `lean` fails the job to retry: paging at once would repeat the look-ups.
    if Box::pin(lean(app, gid)).await? {
        return Ok(());
    }
    Box::pin(walk(app, gid)).await
}

/// Server size in member pages from which the sync saves where it stands, to go on by id.
const LEAN_PAGES: usize = 3;
/// Most members the audit log may name before paging is cheaper.
const AUDIT_NAMES: usize = 100;
/// Entries are read from this long before the saved one: Discord may list an entry late.
const AUDIT_SLACK_MS: u64 = 60_000;

/// Syncs without paging the members. Looks up only the members the permits name (listed, level
/// members, and those taken off a list since the last sync) and counts each permit role's holders
/// with one request. A count above the holders found means someone else holds the role: the audit
/// log since the saved place names them; if that is not enough, the members are paged, skipping
/// those already looked up and stopping at the last missing holder. Work done is never repeated:
/// `false` comes only before any change (a server never paged, a cheaper page count, a server
/// not yet moved to ids, a failed look-up of a named member), and a later failure fails the job to retry, not to start over. A
/// count never fails the job. Strips only by the same rules as [`roles`].
async fn lean(app: &App, gid: Id<GuildMarker>) -> Result<bool> {
    let g = gid.get() as i64;
    let place = snowflake_now();
    let Some((seen, size)): Option<(i64, i64)> =
        sqlx::query_as("SELECT entry_id, members FROM permit_audit_seen WHERE guild_id = $1")
            .bind(g)
            .fetch_optional(&app.pool)
            .await?
    else {
        return Ok(false);
    };
    if !permits::members_migrated(&app.pool, g).await? {
        return Ok(false);
    }
    let info = app.guild_info(gid).await?;
    let strip: Vec<i64> =
        sqlx::query_scalar("SELECT user_id FROM permit_strip WHERE guild_id = $1")
            .bind(g)
            .fetch_all(&app.pool)
            .await?;
    let owner = info.owner.get() as i64;
    let mut named: BTreeSet<i64> = strip.iter().copied().collect();
    named.extend(
        permits::members(&app.pool, g)
            .await?
            .into_iter()
            .map(|m| m.0),
    );
    named.extend(
        permits::level_members(&app.pool, g, owner)
            .await?
            .into_iter()
            .map(|m| m.0),
    );
    // Paging costs one request per page: by id wins only when it is cheaper.
    if (size as usize).div_ceil(MEMBER_PAGE) <= named.len() + 2 {
        return Ok(false);
    }
    let Some((mut members, absent)) = Box::pin(look_up(app, gid, &named)).await else {
        return Ok(false);
    };
    Box::pin(strays(app, gid, &info, seen, &mut members, &mut named)).await?;
    let gone: Vec<i64> = listed(app, g)
        .await?
        .into_iter()
        .filter(|u| absent.contains(u) && *u != owner)
        .collect();
    settle(app, gid, &info, &gone, &members, false).await?;
    unmark(app, g, &strip).await?;
    sqlx::query("UPDATE permit_audit_seen SET entry_id = $2 WHERE guild_id = $1")
        .bind(g)
        .bind(place)
        .execute(&app.pool)
        .await?;
    Ok(true)
}

/// Everyone Brim lists with a permit, as Extra Owner or as Trusted Admin.
async fn listed(app: &App, g: i64) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT user_id FROM permit_members WHERE guild_id = $1
         UNION SELECT user_id FROM extra_owners WHERE guild_id = $1
         UNION SELECT user_id FROM trusted_admins WHERE guild_id = $1",
    )
    .bind(g)
    .fetch_all(&app.pool)
    .await?)
}

/// The end of both ways of a sync: forgets the `gone` and gives and takes the permit roles of
/// `members`. `changed`: something changed the permits before.
async fn settle(
    app: &App,
    gid: Id<GuildMarker>,
    info: &crate::hierarchy::GuildInfo,
    gone: &[i64],
    members: &[Member],
    mut changed: bool,
) -> Result<()> {
    if !gone.is_empty() {
        changed |= forget(app, gid, gone).await?;
    }
    let done = roles(app, gid, info, members).await;
    if changed || !matches!(done, Ok(false)) {
        app.forget_guild_levels(gid.get());
    }
    done?;
    Ok(())
}

/// Ends the strip marks a sync has acted on.
async fn unmark(app: &App, g: i64, users: &[i64]) -> Result<()> {
    sqlx::query("DELETE FROM permit_strip WHERE guild_id = $1 AND user_id = ANY($2)")
        .bind(g)
        .bind(users)
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// Looks the named members up by id, 8 at a time: those found, and those Discord says are not
/// in the server. `None` when a look-up fails (nothing is changed yet).
async fn look_up(
    app: &App,
    gid: Id<GuildMarker>,
    named: &BTreeSet<i64>,
) -> Option<(Vec<Member>, HashSet<i64>)> {
    let mut members = vec![];
    let mut absent = HashSet::new();
    let found = futures_util::stream::iter(named.iter().copied().filter(|u| *u > 0))
        .map(|u| async move { (u, http_err::member(&app.http, gid, Id::new(u as u64)).await) })
        .buffer_unordered(8)
        .collect::<Vec<_>>()
        .await;
    for (u, m) in found {
        match m {
            Ok(Some(m)) => members.push(m),
            Ok(None) => {
                absent.insert(u);
            }
            // Nothing is changed yet: the members are paged instead, as for a server never paged.
            Err(e) => {
                tracing::warn!(?e, user = u, "looking up a permit member failed, paging");
                return None;
            }
        }
    }
    Some((members, absent))
}

/// Finds the unlisted holders of the permit roles that the named members do not show: the count
/// says how many are missing, the audit log or the paging says who. They are added to `members`.
async fn strays(
    app: &App,
    gid: Id<GuildMarker>,
    info: &crate::hierarchy::GuildInfo,
    seen: i64,
    members: &mut Vec<Member>,
    named: &mut BTreeSet<i64>,
) -> Result<()> {
    let g = gid.get() as i64;
    let fits = fitting(app, g, info).await?;
    let wanted: Vec<i64> = permits::permit_roles(&app.pool, g)
        .await?
        .into_iter()
        .filter(|r| fits(*r))
        .collect();
    if !wanted.is_empty() {
        // A failed count is no failure: the members are then searched without knowing how many.
        let counts = match app.http.role_member_counts(gid).await {
            Ok(r) => r.model().await.ok(),
            Err(e) => {
                tracing::warn!(?e, "role member counts failed, searching the members");
                None
            }
        };
        // Holders of each role not yet found (every role when the count is unknown).
        let missing = |members: &[Member]| -> HashMap<Id<RoleMarker>, Option<u64>> {
            wanted
                .iter()
                .map(|r| Id::new(*r as u64))
                .filter_map(|r| {
                    let held = members.iter().filter(|m| m.roles.contains(&r)).count() as u64;
                    match &counts {
                        Some(c) => {
                            let left = c.get(&r).copied().unwrap_or(0).saturating_sub(held);
                            (left > 0).then_some((r, Some(left)))
                        }
                        None => Some((r, None)),
                    }
                })
                .collect()
        };
        let mut left = missing(members);
        if !left.is_empty() && counts.is_some() {
            // The audit log since the saved place names who got the roles. A failed read or a
            // long list only means the search below does the work.
            let after = (seen as u64).saturating_sub(AUDIT_SLACK_MS << 22);
            let roles: HashSet<_> = left.keys().copied().collect();
            if let Ok((by, None)) =
                crate::verify::given::newest_changes(app, gid, &roles, after).await
            {
                let more: BTreeSet<i64> = by
                    .keys()
                    .map(|(u, _)| u.get() as i64)
                    .filter(|u| !named.contains(u))
                    .collect();
                if more.len() <= AUDIT_NAMES {
                    for u in more {
                        named.insert(u);
                        // A failed look-up leaves the holder missing: the search below finds them.
                        if let Ok(Some(m)) =
                            http_err::member(&app.http, gid, Id::new(u as u64)).await
                        {
                            members.push(m);
                        }
                    }
                    left = missing(members);
                }
            }
        }
        if !left.is_empty() {
            // Last resort: page the members, skipping those already looked up, and stop when
            // every missing holder is found (no stop when the count is unknown).
            let mut after = None;
            loop {
                let page = members_page(app, gid, after).await?;
                let more = page.len() == MEMBER_PAGE;
                after = page.last().map(|m| m.user.id);
                for m in page {
                    if named.contains(&(m.user.id.get() as i64)) {
                        continue;
                    }
                    let mut holds = false;
                    for r in m.roles.iter() {
                        if let Some(n) = left.get_mut(r) {
                            holds = true;
                            *n = n.map(|n| n.saturating_sub(1));
                        }
                    }
                    if holds {
                        members.push(m);
                    }
                }
                let found = left.values().all(|n| *n == Some(0));
                if !more || found {
                    break;
                }
            }
        }
    }
    Ok(())
}

/// Discord's snowflake for this moment: an audit entry with a larger id is newer.
pub(crate) fn snowflake_now() -> i64 {
    let ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    (ms - 1_420_070_400_000).max(0) << 22
}

/// Pages every member first and changes nothing when the paging fails: a cut-short list would drop
/// listed people as gone. Moves role holders to user ids once, forgets listed people who are gone,
/// gives listed members their permit's roles and takes permit roles from everyone else. On a big
/// server it then saves where the audit log stands, so the next sync can go by id.
async fn walk(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    let g = gid.get() as i64;
    let strip: Vec<i64> =
        sqlx::query_scalar("SELECT user_id FROM permit_strip WHERE guild_id = $1")
            .bind(g)
            .fetch_all(&app.pool)
            .await?;
    // Taken before the paging: a change during it is read again next time.
    let place = snowflake_now();
    let members = all_members(app, gid).await?;
    let info = app.guild_info(gid).await?;
    let mut changed = false;
    if !permits::members_migrated(&app.pool, g).await? {
        // A quarantined holder's roles are saved, not on them: their permit moves too (owner decision).
        let saved: HashMap<i64, Vec<i64>> = sqlx::query_as(
            "SELECT user_id, saved_roles FROM quarantines WHERE guild_id = $1 AND NOT on_join",
        )
        .bind(g)
        .fetch_all(&app.pool)
        .await?
        .into_iter()
        .collect();
        let holders: Vec<(i64, Vec<i64>)> = members
            .iter()
            .map(|m| {
                let u = m.user.id.get() as i64;
                let mut roles = ids(&m.roles);
                roles.extend(saved.get(&u).into_iter().flatten());
                (u, roles)
            })
            .collect();
        let (mut tx, version, mut doc) = crate::settings::locked(app, gid).await?;
        let moved = permits::migrate_members(&mut tx, g, &holders).await?;
        if moved.is_empty() {
            tx.commit().await?;
        } else {
            crate::settings::append(app, tx, gid, version, &mut doc, app.me.get()).await?;
            let list: Vec<String> = moved.iter().map(|(u, p)| format!("<@{u}>: {p}")).collect();
            let log = security_log(
                "Permits",
                "log.anti_nuke.permits_moved",
                &[
                    ("alert", "**Permits now belong to members, not roles**"),
                    ("listed", &capped(&list)),
                ],
            );
            warn_log(app, gid, log).await;
            changed = true;
        }
        // "Remove dangerous roles" did nothing before the move: its member sweep runs now.
        if app.cfg(gid.get()).await?.misc.enforce_permits {
            let now = crate::app::now_secs();
            brim_core::jobs::enqueue_once(&app.pool, g, crate::antinuke::ENFORCE_SWEEP, now)
                .await?;
        }
    }
    let here: HashSet<i64> = members.iter().map(|m| m.user.id.get() as i64).collect();
    let owner = info.owner.get() as i64;
    let mut gone = vec![];
    let mut unread = None;
    for u in listed(app, g)
        .await?
        .into_iter()
        .filter(|u| !here.contains(u) && *u != owner)
    {
        // Someone who joined during the paging is not on it: only Discord's "not a member" forgets.
        let Some(id) = Id::new_checked(u as u64) else {
            continue;
        };
        match http_err::member(&app.http, gid, id).await {
            Ok(None) => gone.push(u),
            Ok(Some(_)) => {}
            Err(e) => {
                tracing::warn!(?e, user = u, "checking a listed member failed, kept");
                if http_err::passing(&e) {
                    unread = Some(e);
                }
            }
        }
    }
    settle(app, gid, &info, &gone, &members, changed).await?;
    if let Some(e) = unread {
        return Err(e.context("checking who left the server"));
    }
    unmark(app, g, &strip).await?;
    if members.len().div_ceil(MEMBER_PAGE) >= LEAN_PAGES {
        sqlx::query(
            "INSERT INTO permit_audit_seen (guild_id, entry_id, members) VALUES ($1, $2, $3)
             ON CONFLICT (guild_id) DO UPDATE SET entry_id = $2, members = $3",
        )
        .bind(g)
        .bind(place)
        .bind(members.len() as i64)
        .execute(&app.pool)
        .await?;
    }
    Ok(())
}

/// Roles Brim may change: not managed, not given by Discord, below its top role.
async fn fitting<'a>(
    app: &App,
    g: i64,
    info: &'a crate::hierarchy::GuildInfo,
) -> Result<impl Fn(i64) -> bool + 'a> {
    let discord: HashSet<i64> =
        sqlx::query_scalar("SELECT role_id FROM unpermittable_roles WHERE guild_id = $1")
            .bind(g)
            .fetch_all(&app.pool)
            .await?
            .into_iter()
            .collect();
    Ok(move |r: i64| {
        let id = Id::new(r as u64);
        !info.managed.contains(&id)
            && !discord.contains(&r)
            && info.roles.get(&id).is_some_and(|p| *p < info.bot_top)
    })
}

/// Gives listed members the roles of their permit and takes permit roles from everyone else.
/// Skips roles Brim cannot or must not change: managed ones, deleted ones, those at or above
/// its top role, and roles Discord hands out (`unpermittable_roles`). A quarantine holds its
/// member's roles, so a quarantined member gets nothing. A role that is refused is only logged. An
/// outage is the error at the end, after all others were changed, and a long wait ends it at once.
async fn roles(
    app: &App,
    gid: Id<GuildMarker>,
    info: &crate::hierarchy::GuildInfo,
    members: &[Member],
) -> Result<bool> {
    let g = gid.get() as i64;
    let listed = permits::members(&app.pool, g).await?;
    let mut own: HashMap<i64, Vec<i64>> = listed.into_iter().map(|(u, _, r)| (u, r)).collect();
    // Trusted Admins, Extra Owners and the owner get their level's role the same way.
    for (u, r) in permits::level_members(&app.pool, g, info.owner.get() as i64).await? {
        own.entry(u).or_default().push(r);
    }
    let permit_roles: HashSet<i64> = permits::permit_roles(&app.pool, g)
        .await?
        .into_iter()
        .collect();
    let held: HashSet<i64> =
        sqlx::query_scalar("SELECT user_id FROM quarantines WHERE guild_id = $1")
            .bind(g)
            .fetch_all(&app.pool)
            .await?
            .into_iter()
            .collect();
    let fits = fitting(app, g, info).await?;
    let mut changed = false;
    let mut taken = vec![];
    // The last outage, or the wait that ended this.
    let mut late: Option<anyhow::Error> = None;
    let mut failed = |e: twilight_http::Error, user: i64, role: i64, what: &str| {
        tracing::warn!(?e, user, role, "{what} a permit role failed");
        let e = anyhow::Error::from(e);
        let wait = http_err::held(&e).is_some();
        if http_err::passing(&e) {
            late = Some(e.context("changing permit roles"));
        }
        wait
    };
    'members: for m in members {
        let u = m.user.id.get() as i64;
        if held.contains(&u) {
            continue;
        }
        let has = ids(&m.roles);
        let mine: &[i64] = own.get(&u).map_or(&[], |r| r.as_slice());
        for &r in mine.iter().filter(|r| !has.contains(r) && fits(**r)) {
            // `held` is from before this run's REST calls: a quarantine since then holds too,
            // so the member is skipped as if held.
            if now_held(app, g, u).await? {
                continue 'members;
            }
            let give = app
                .http
                .add_guild_member_role(gid, m.user.id, Id::new(r as u64))
                .reason(REASON)
                .await;
            if let Err(e) = give {
                if failed(e, u, r, "giving") {
                    break 'members;
                }
                continue;
            }
            changed = true;
            if undo_if_held(app, gid, m.user.id, &[Id::new(r as u64)]).await? {
                continue 'members;
            }
        }
        let extra: Vec<i64> = has
            .into_iter()
            .filter(|r| permit_roles.contains(r) && !mine.contains(r) && fits(*r))
            .collect();
        let mut gone = vec![];
        let mut wait = false;
        for r in extra {
            let take = app
                .http
                .remove_guild_member_role(gid, m.user.id, Id::new(r as u64))
                .reason("Permit: only the permit's members hold its roles")
                .await;
            match take {
                Ok(_) => gone.push(format!("<@&{r}>")),
                Err(e) => wait |= failed(e, u, r, "taking"),
            }
        }
        if !gone.is_empty() {
            taken.push(format!("<@{u}>: {}", gone.join(", ")));
        }
        if wait {
            break;
        }
    }
    if !taken.is_empty() {
        let log = security_log(
            "Anti Nuke",
            "log.anti_nuke.permit_roles_taken",
            &[
                (
                    "alert",
                    "**Permit roles taken from members not listed in the permit**",
                ),
                ("taken", &capped(&taken)),
            ],
        );
        warn_log(app, gid, log).await;
    }
    match late {
        Some(e) => Err(e),
        None => Ok(changed || !taken.is_empty()),
    }
}

pub(crate) async fn now_held(app: &App, g: i64, u: i64) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quarantines WHERE guild_id = $1 AND user_id = $2)",
    )
    .bind(g)
    .bind(u)
    .fetch_one(&app.pool)
    .await?)
}

/// Right after a give to many members: a quarantine that began meanwhile did not see the roles, so
/// they are taken back, however long Discord holds the call: no later run would see that the role
/// is left. True when the member is held.
pub(crate) async fn undo_if_held(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    roles: &[Id<RoleMarker>],
) -> Result<bool> {
    if !now_held(app, gid.get() as i64, user.get() as i64).await? {
        return Ok(false);
    }
    for role in roles {
        let back = app.http.remove_guild_member_role(gid, user, *role);
        let back = back.reason("The member was quarantined during the give");
        if let Err(e) = pace::hand_back(Duration::MAX, async { back.await }).await {
            tracing::warn!(?e, %gid, %user, "taking back the role failed");
        }
    }
    Ok(true)
}

/// MemberUpdate: a permit role the member is not listed for is taken, nobody punished. Catches a
/// give whose audit entry was missed; the audit guard logs, this only traces. A role of the
/// member's own permit is never taken, so this never undoes Brim's own gives. After an outage
/// [`sync`] takes it.
pub async fn on_member_update(app: &App, m: &MemberUpdate) -> Result<()> {
    if m.roles.is_empty() {
        return Ok(());
    }
    let (g, u) = (m.guild_id.get() as i64, m.user.id.get() as i64);
    // Without the owner first (no lookup for most updates): it can only add roles to the list.
    let extra = permits::unentitled_roles(&app.pool, g, u, 0, &ids(&m.roles)).await?;
    if extra.is_empty() {
        return Ok(());
    }
    let info = app.guild_info(m.guild_id).await?;
    let owner = info.owner.get() as i64;
    let extra = permits::unentitled_roles(&app.pool, g, u, owner, &extra).await?;
    let extra: Vec<i64> = extra
        .into_iter()
        .filter(|r| {
            let id = Id::new(*r as u64);
            !info.managed.contains(&id) && info.roles.get(&id).is_some_and(|p| *p < info.bot_top)
        })
        .collect();
    // Only an attempted take uses the fight breaker's once-a-minute slot.
    if extra.is_empty() || crate::antinuke::permit_fight_stopped(m.guild_id.get(), m.user.id.get())
    {
        return Ok(());
    }
    let mut late = false;
    for r in extra {
        let id = Id::new(r as u64);
        let take = app
            .http
            .remove_guild_member_role(m.guild_id, m.user.id, id)
            .reason("Permit: only the permit's members hold its roles")
            .await;
        match take {
            Ok(_) => tracing::info!(
                user = u,
                role = r,
                "took a permit role from a member not listed"
            ),
            Err(e) => {
                tracing::warn!(?e, user = u, role = r, "taking a permit role failed");
                late |= http_err::passing(&e.into());
            }
        }
    }
    if late {
        sync_later(app, m.guild_id).await;
    }
    Ok(())
}

/// How long [`left_level`] remembers a leaver's level: the kick or ban audit entry comes within it.
const LEFT_FOR_MS: i64 = 600_000;
/// (guild, user) -> the level a leaver held, and when they left (Unix milliseconds).
type Left = HashMap<(u64, u64), (Level, i64)>;
static LEFT: LazyLock<Mutex<Left>> = LazyLock::new(Default::default);

/// The level `user` held when they left in the last 10 minutes, for an audit entry made at
/// `entry_ms`: MemberRemove may forget a kicked or banned holder before anti-nuke reads the entry.
/// An entry more than 5 seconds after the leave did not cause it (a ban by id after a voluntary
/// leave): None. In memory: a restart forgets it.
pub(crate) fn left_level(
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    entry_ms: i64,
) -> Option<Level> {
    let all = LEFT.lock().unwrap();
    let (l, at) = all.get(&(gid.get(), user.get()))?;
    (crate::automod::now_ms() - at < LEFT_FOR_MS && entry_ms <= at + 5000).then(|| l.clone())
}

/// MemberAdd: a returning member is judged by their new level, not the one they left with.
pub(crate) fn forget_left(gid: Id<GuildMarker>, user: Id<UserMarker>) {
    LEFT.lock().unwrap().remove(&(gid.get(), user.get()));
}

/// MemberRemove (a kick or ban too): the user leaves every per-id trust list. Their level is kept
/// for [`left_level`] first.
pub async fn on_leave(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    bot: bool,
) -> Result<()> {
    let (g, u) = (gid.get() as i64, user.get() as i64);
    // Most leavers hold nothing: no config lock for them (a raid's mass kick).
    let listed: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM permit_members WHERE guild_id = $1 AND user_id = $2)
             OR EXISTS (SELECT 1 FROM extra_owners WHERE guild_id = $1 AND user_id = $2)
             OR EXISTS (SELECT 1 FROM trusted_admins WHERE guild_id = $1 AND user_id = $2)",
    )
    .bind(g)
    .bind(u)
    .fetch_one(&app.pool)
    .await?;
    if !listed {
        return Ok(());
    }
    // A failed lookup must not keep the leaver listed: the record is best effort.
    let level = async {
        let owner = app.guild_info(gid).await?.owner.get() as i64;
        permits::resolve(&app.pool, g, owner, u, bot).await
    };
    match level.await {
        Ok(level) => {
            let now = crate::automod::now_ms();
            let mut all = LEFT.lock().unwrap();
            all.retain(|_, (_, at)| now - *at < LEFT_FOR_MS);
            all.insert((gid.get(), user.get()), (level, now));
        }
        Err(e) => tracing::warn!(?e, user = u, "keeping a leaver's level failed"),
    }
    if forget(app, gid, &[u]).await? {
        app.forget_level(gid.get(), user.get());
    }
    Ok(())
}

/// Takes `users` out of the permits, Extra Owners and Trusted Admins in one config version, and
/// logs it. Returns whether anything was removed.
async fn forget(app: &App, gid: Id<GuildMarker>, users: &[i64]) -> Result<bool> {
    let (mut tx, version, mut doc) = crate::settings::locked(app, gid).await?;
    let mut lines = vec![];
    for &u in users {
        let held = permits::forget_member(&mut tx, gid.get() as i64, u).await?;
        if !held.is_empty() {
            lines.push(format!(
                "{} left the server: removed {}",
                brim_core::people::person(u),
                held.join(", ")
            ));
        }
    }
    if lines.is_empty() {
        tx.commit().await?;
        return Ok(false);
    }
    crate::settings::append(app, tx, gid, version, &mut doc, app.me.get()).await?;
    let log = security_log(
        "Permits",
        "log.anti_nuke.permit_holders_left",
        &[("gone", &capped(&lines))],
    );
    warn_log(app, gid, log).await;
    Ok(true)
}

/// The change is done and saved: a failed log is only a warning.
async fn warn_log(app: &App, gid: Id<GuildMarker>, log: Log) {
    if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
        tracing::warn!(?e, "permit log failed");
    }
}

/// `lines` joined up to about 1500 characters, then "and N more": a log holds 4096 in all.
fn capped(lines: &[String]) -> String {
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        if out.len() + l.len() > 1500 {
            return format!("{out}\nand {} more", lines.len() - i);
        }
        if i > 0 {
            out.push('\n');
        }
        out.push_str(l);
    }
    out
}

fn ids(roles: &[Id<RoleMarker>]) -> Vec<i64> {
    roles.iter().map(|r| r.get() as i64).collect()
}

/// Every member, paged as in `sticky::sync`; an error anywhere fails the whole list.
/// Job `staff_role_off`: the owner turned the Staff role off and it was a role of theirs, so it
/// stays; Brim takes it from every member who holds it. Skipped when the role is a level or
/// permit role again (turned on again meanwhile): then `sync` owns it. An outage fails the job after
/// the page and a long wait at once: the next try reads the page again.
pub async fn staff_role_off(
    app: &App,
    gid: Id<GuildMarker>,
    role: u64,
    walk: &crate::scheduler::Walk,
) -> Result<()> {
    http_err::short_waits(take_staff_role(app, gid, role, walk)).await
}

async fn take_staff_role(
    app: &App,
    gid: Id<GuildMarker>,
    role: u64,
    walk: &crate::scheduler::Walk,
) -> Result<()> {
    let g = gid.get() as i64;
    let Some(role) = Id::<RoleMarker>::new_checked(role) else {
        return Ok(());
    };
    let _one = run_lock(gid).lock_owned().await;
    let info = app.guild_info(gid).await?;
    if info.roles.get(&role).is_none_or(|p| *p >= info.bot_top) {
        return Ok(());
    }
    let mut after = walk.after();
    loop {
        // Looked at again for each page: turned on again meanwhile (a level or permit role), then
        // `sync` owns the role and the walk stops.
        if permits::permit_roles(&app.pool, g)
            .await?
            .contains(&(role.get() as i64))
        {
            return Ok(());
        }
        // Members in quarantine, and those who left, do not hold it now but would get it back.
        crate::antinuke::forget_saved_role(&app.pool, gid, None, role).await?;
        let page = members_page(app, gid, after).await?;
        let mut late = None;
        for m in page.iter().filter(|m| m.roles.contains(&role)) {
            let take = app
                .http
                .remove_guild_member_role(gid, m.user.id, role)
                .reason("Staff role: turned off in the dashboard")
                .await;
            let Err(e) = take else { continue };
            // They left meanwhile, or the role is deleted.
            if http_err::gone(&e) {
                continue;
            }
            tracing::warn!(?e, user = m.user.id.get(), "taking the Staff role failed");
            let e = anyhow::Error::from(e);
            let wait = http_err::held(&e).is_some();
            if http_err::passing(&e) {
                late = Some(e.context("taking the Staff role"));
            }
            if wait {
                break;
            }
        }
        if let Some(e) = late {
            return Err(e);
        }
        match page.last() {
            Some(m) if page.len() == MEMBER_PAGE => {
                after = Some(m.user.id);
                walk.done_to(app, m.user.id).await?;
            }
            _ => return Ok(()),
        }
    }
}

pub(crate) const MEMBER_PAGE: usize = 1000;

/// One page of members in id order, after `after`.
pub(crate) async fn members_page(
    app: &App,
    gid: Id<GuildMarker>,
    after: Option<Id<UserMarker>>,
) -> Result<Vec<Member>> {
    let req = app.http.guild_members(gid).limit(MEMBER_PAGE as u16);
    let req = match after {
        Some(a) => req.after(a),
        None => req,
    };
    Ok(req.await?.models().await?)
}

pub(crate) async fn all_members(app: &App, gid: Id<GuildMarker>) -> Result<Vec<Member>> {
    let mut all = vec![];
    let mut after = None;
    loop {
        let page = members_page(app, gid, after).await?;
        let more = page.len() == MEMBER_PAGE;
        after = page.last().map(|m| m.user.id);
        all.extend(page);
        if !more {
            return Ok(all);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn long_lists_are_capped() {
        let lines: Vec<String> = (0..200)
            .map(|i| format!("<@{i:018}>: Moderators"))
            .collect();
        let out = super::capped(&lines);
        assert!(out.len() < 1600, "{}", out.len());
        assert!(out.ends_with(" more"), "{out}");
        let n: usize = out.lines().last().unwrap()[4..]
            .trim_end_matches(" more")
            .parse()
            .unwrap();
        assert_eq!(out.lines().count() - 1 + n, 200);
        assert_eq!(super::capped(&lines[..2]), lines[..2].join("\n"));
    }
}
