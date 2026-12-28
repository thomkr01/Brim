//! "Remove dangerous roles": on a member update and as a sweep over the members.
use super::{first_in, permit_roles::outcome};
use crate::{app::App, events::send_log};
use anyhow::Result;
use brim_core::permits;
use brim_logging::{
    embed::{user as mention, NO, YES},
    overlay::security_log,
    LogKind,
};
use std::collections::{HashMap, HashSet};
use twilight_model::{
    gateway::payload::incoming::MemberUpdate,
    id::{
        marker::{GuildMarker, RoleMarker, UserMarker},
        Id,
    },
};

/// Roles of `member` that carry dangerous permissions and sit below the bot, so it can take them.
/// `everyone`: the permissions every member has, which make no role dangerous (0 counts them all).
pub(super) fn dangerous_below_bot(
    member: &[Id<RoleMarker>],
    perms: &HashMap<Id<RoleMarker>, u64>,
    everyone: u64,
    positions: &HashMap<Id<RoleMarker>, i64>,
    bot_top: i64,
) -> Vec<Id<RoleMarker>> {
    let dangerous = |p: &u64| brim_antinuke::dangerous_beyond_everyone(*p, everyone);
    member
        .iter()
        .copied()
        .filter(|r| perms.get(r).is_some_and(dangerous))
        .filter(|r| positions.get(r).is_some_and(|p| *p < bot_top))
        .collect()
}

/// Misc "enforce permits": a member with no permit loses the roles that give them dangerous permissions.
pub async fn enforce_permits(app: &App, m: &MemberUpdate) -> Result<()> {
    let gid = m.guild_id;
    if m.user.bot || !app.cfg(gid.get()).await?.misc.enforce_permits {
        return Ok(());
    }
    let info = crate::lockdown::unlocked_info(app, gid).await?;
    let Some(done) = enforce_one(app, gid, &info, m.user.id, &m.roles).await? else {
        return Ok(());
    };
    let (bad, failed) = (done.tried, done.refused);
    if done.late.is_some() {
        // The sweep takes what is left, and logs it.
        let at = crate::app::now_secs() + 10;
        brim_core::jobs::enqueue_once(&app.pool, gid.get() as i64, ENFORCE_SWEEP, at).await?;
        if bad.is_empty() {
            return Ok(());
        }
    }
    let names: Vec<String> = bad.iter().map(|r| format!("<@&{r}>")).collect();
    let head = match failed.is_empty() {
        true => format!("{YES} **Dangerous roles removed**"),
        false => format!("{NO} **Dangerous roles not all removed**"),
    };
    let log = security_log(
        "Anti Nuke",
        "log.anti_nuke.dangerous_roles_removed",
        &[
            ("member", &mention(m.user.id.get())),
            ("alert", &head),
            ("roles", &names.join(", ")),
            ("result", &outcome("removed", &failed, bad.len())),
        ],
    );
    send_log(app, gid.get(), LogKind::AntiNuke, log).await
}

/// A release from quarantine that gave the roles back and has not deleted its row yet, by
/// (server, member).
pub(super) struct Releasing((u64, u64));
static RELEASING: std::sync::LazyLock<std::sync::Mutex<HashSet<(u64, u64)>>> =
    std::sync::LazyLock::new(Default::default);

impl Releasing {
    pub(super) fn begin(gid: Id<GuildMarker>, user: u64) -> Self {
        let key = (gid.get(), user);
        RELEASING.lock().unwrap().insert(key);
        Self(key)
    }

    fn now(gid: Id<GuildMarker>, user: Id<UserMarker>) -> bool {
        let all = RELEASING.lock().unwrap();
        all.contains(&(gid.get(), user.get()))
    }
}

impl Drop for Releasing {
    fn drop(&mut self) {
        RELEASING.lock().unwrap().remove(&self.0);
    }
}

/// What [`enforce_one`] did for a member.
struct Enforced {
    /// The roles that Discord answered for: taken, or refused.
    tried: Vec<Id<RoleMarker>>,
    refused: Vec<i64>,
    /// The outage or wait that left a role on: a later try takes it.
    late: Option<anyhow::Error>,
}

/// One member: takes the dangerous roles below Brim when the member holds no permit, Owner,
/// Extra Owner or Trusted Admin. None when there was nothing to take. The member update and the
/// sweep after a switch-on share it.
async fn enforce_one(
    app: &App,
    gid: Id<GuildMarker>,
    info: &crate::hierarchy::GuildInfo,
    user: Id<UserMarker>,
    roles: &[Id<RoleMarker>],
) -> Result<Option<Enforced>> {
    let everyone = info.role_perms.get(&gid.cast()).copied().unwrap_or(0);
    let (managed, bad): (Vec<_>, Vec<_>) =
        dangerous_below_bot(roles, &info.role_perms, everyone, &info.roles, info.bot_top)
            .into_iter()
            .partition(|r| info.managed.contains(r));
    // Discord refuses to take a managed (bot or integration) role off: staff are told once.
    for r in managed
        .iter()
        .filter(|r| first_in(("managed", gid.get(), r.get()), None))
    {
        let alert = format!("{NO} **A managed role holds dangerous permissions**");
        let log = security_log(
            "Anti Nuke",
            "log.anti_nuke.managed_role_dangerous",
            &[("alert", &alert), ("role", &format!("<@&{r}>"))],
        );
        if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
            tracing::warn!(?e, "managed role log failed");
        }
    }
    if bad.is_empty() {
        return Ok(None);
    }
    // Until the first permit sync listed the role holders by id, nobody holds a permit: taking
    // their roles now would lose the staff for good (the migration reads who holds them).
    if !permits::members_migrated(&app.pool, gid.get() as i64).await? {
        return Ok(None);
    }
    // Until its row is gone a release reads as a quarantine, and that has no permit: the sweep
    // looks again.
    if Releasing::now(gid, user) {
        return Ok(Some(Enforced {
            tried: vec![],
            refused: vec![],
            late: Some(anyhow::anyhow!("a release from quarantine still runs")),
        }));
    }
    let level = permits::resolve(
        &app.pool,
        gid.get() as i64,
        info.owner.get() as i64,
        user.get() as i64,
        false,
    )
    .await?;
    if level != permits::Level::None {
        return Ok(None);
    }
    // One refused role must not leave the others on.
    let mut done = Enforced {
        tried: vec![],
        refused: vec![],
        late: None,
    };
    for r in bad {
        if let Err(e) = app.http.remove_guild_member_role(gid, user, r).await {
            tracing::warn!(?e, "removing a dangerous role failed");
            let e = anyhow::Error::from(e);
            if crate::http_err::passing(&e) {
                done.late = Some(e.context("removing a dangerous role"));
                continue;
            }
            done.refused.push(r.get() as i64);
        }
        done.tried.push(r);
    }
    Ok(Some(done))
}

/// The job kind of the sweep after "Remove dangerous roles" is turned on (B21).
pub const ENFORCE_SWEEP: &str = "enforce_permits_sweep";

/// Queues [`ENFORCE_SWEEP`] when the saved `version` turned "Remove dangerous roles" on: until
/// then, members who already held such a role kept it until their roles changed.
pub async fn enforce_on_saved(app: &App, gid: Id<GuildMarker>, version: Option<i32>) -> Result<()> {
    let on: Vec<bool> = sqlx::query_scalar(
        "SELECT COALESCE((config->'misc'->>'enforce_permits')::boolean, false)
         FROM guild_config WHERE guild_id = $1 AND ($2::int IS NULL OR version <= $2)
         ORDER BY version DESC LIMIT 2",
    )
    .bind(gid.get() as i64)
    .bind(version)
    .fetch_all(&app.pool)
    .await?;
    if matches!(on.as_slice(), [true] | [true, false]) {
        brim_core::jobs::enqueue_once(
            &app.pool,
            gid.get() as i64,
            ENFORCE_SWEEP,
            crate::app::now_secs(),
        )
        .await?;
    }
    Ok(())
}

/// Job [`ENFORCE_SWEEP`]: every member, a page at a time from the saved place, through
/// [`enforce_one`]; one log line at the end. Stops when the switch is off again. An outage fails the
/// job after the page and a long wait of Discord at once: the next try reads the page again.
pub async fn enforce_sweep(
    app: &App,
    gid: Id<GuildMarker>,
    walk: &crate::scheduler::Walk,
) -> Result<()> {
    crate::http_err::short_waits(enforce_walk(app, gid, walk)).await
}

async fn enforce_walk(
    app: &App,
    gid: Id<GuildMarker>,
    walk: &crate::scheduler::Walk,
) -> Result<()> {
    let info = crate::lockdown::unlocked_info(app, gid).await?;
    // Kept over its tries: the log line at the end counts them all.
    let (mut members, mut failed) = (walk.count("members"), walk.count("failed"));
    let mut after = walk.after();
    loop {
        if !app.cfg(gid.get()).await?.misc.enforce_permits {
            return Ok(());
        }
        let page = crate::permit_sync::members_page(app, gid, after).await?;
        let mut late = None;
        // Refused roles stay on the member, so a page that is read again finds them again: they count
        // when the page is done.
        let mut refused = (0, 0);
        for m in page.iter().filter(|m| !m.user.bot) {
            let Some(done) = enforce_one(app, gid, &info, m.user.id, &m.roles).await? else {
                continue;
            };
            if done.late.is_some() {
                late = done.late;
                if late.as_ref().and_then(crate::http_err::held).is_some() {
                    break;
                }
                // Counted when the rest is taken.
                continue;
            }
            match done.refused.len() {
                0 => members += 1,
                n => refused = (refused.0 + 1, refused.1 + n),
            }
        }
        if late.is_none() {
            members += refused.0;
            failed += refused.1;
        }
        let counts = serde_json::json!({"members": members, "failed": failed});
        if let Some(e) = late {
            walk.keep(app, counts).await?;
            return Err(e);
        }
        match page.last() {
            Some(m) if page.len() == crate::permit_sync::MEMBER_PAGE => {
                after = Some(m.user.id);
                walk.keep(app, counts).await?;
                walk.done_to(app, m.user.id).await?;
            }
            _ => break,
        }
    }
    if members == 0 {
        return Ok(());
    }
    let head = match failed {
        0 => format!("{YES} **Dangerous roles removed**"),
        _ => format!("{NO} **Dangerous roles not all removed**"),
    };
    let log = security_log(
        "Anti Nuke",
        "log.anti_nuke.dangerous_roles_removed",
        &[
            ("member", &format!("{members} members without a permit")),
            ("alert", &head),
            ("roles", "every role with dangerous permissions below Brim"),
            ("result", &format!("{failed} roles Discord refused")),
        ],
    );
    send_log(app, gid.get(), LogKind::AntiNuke, log).await
}
