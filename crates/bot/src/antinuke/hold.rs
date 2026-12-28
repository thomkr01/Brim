//! Nobody but staff ends a quarantine by hand: role and overwrite changes of a held member are undone.
use super::{
    contain::deny_member,
    quarantine::{is_bot, quarantine_kind, quarantine_parts, quarantine_roles},
    report::{undone_log, unsure_log, OFF},
    revert::quarantine_and_revert,
};
use crate::{
    app::{App, GuildCfg},
    events::send_log,
    verify::given::roles_changed,
};
use anyhow::Result;
use brim_antinuke::hold_violation;
use brim_core::permits;
use brim_logging::{
    embed::{user as mention, NO},
    overlay::security_log,
    LogKind,
};
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use twilight_model::{
    guild::{
        audit_log::{AuditLogChange, AuditLogEntry, AuditLogEventType as A},
        Permissions,
    },
    http::permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
    id::{
        marker::{GuildMarker, RoleMarker, UserMarker},
        Id,
    },
};

/// Someone changed a quarantined member's roles: quarantine them too (if `punish`) and undo the
/// change.
pub(super) async fn hold(
    app: &App,
    e: &AuditLogEntry,
    actor: Id<UserMarker>,
    punish: bool,
) -> Result<()> {
    let (Some(gid), Some(target)) = (e.guild_id, e.target_id) else {
        return Ok(());
    };
    let target = target.cast::<UserMarker>();
    let Some(on_join) = quarantine_kind(app, gid, target).await? else {
        return Ok(());
    };
    let cfg = app.cfg_or_last(gid.get()).await.unwrap_or_else(|(c, _)| c);
    let (whitelisted, unsure) = hold_whitelisted(app, &cfg, gid, actor, target, on_join).await;
    if !hold_violation(actor.get(), target.get(), true, whitelisted) {
        return Ok(());
    }
    // A join quarantine keeps the joiner held, but an autorole bot or staff touching them is
    // normal work, not a nuke (owner decision, 11-11).
    if on_join {
        if e.action_type == A::MemberRoleUpdate {
            // Q2 (owner decision 11-14): a verify permit verifies by hand, as at the button.
            let v = &cfg.verification;
            if v.enabled
                && roles_changed(e, true).iter().any(|r| v.roles.contains(r))
                && crate::verify::given::may_verify(app, gid, actor).await
            {
                // A failed grant falls back to the undo: the member stays held, not half verified.
                // The guard reads the quarantine again: a real one since the read above holds.
                match crate::verify::self_grant(app, gid, target, v).await {
                    Ok(()) => return Ok(()),
                    Err(err) => tracing::warn!(?err, "verifying by hand failed, undoing"),
                }
            }
            undo_role_change(app, &cfg, gid, target).await;
            if !punish {
                let names: Vec<String> = roles_changed(e, true)
                    .iter()
                    .map(|r| format!("<@&{r}>"))
                    .collect();
                let log = security_log(
                    "Anti Nuke",
                    "log.anti_nuke.unverified_roles_taken",
                    &[
                        ("by", &mention(actor.get())),
                        ("member", &mention(target.get())),
                        (
                            "alert",
                            "**Gave roles to a member who has not verified yet**",
                        ),
                        ("roles", &names.join(", ")),
                    ],
                );
                return send_log(app, gid.get(), LogKind::AntiNuke, log).await;
            }
        }
        return Ok(());
    }
    // Switched off, nobody is punished for touching a quarantined member (owner decision, 11-12).
    if !cfg.antinuke.quarantine_hold {
        return Ok(());
    }
    // A kick, ban or other member change cannot be undone: with anti-nuke off there is nothing to
    // do, and an "undone" log would be false.
    if !punish && e.action_type != A::MemberRoleUpdate {
        return Ok(());
    }
    if unsure {
        if e.action_type == A::MemberRoleUpdate {
            undo_role_change(app, &cfg, gid, target).await;
        }
        return unsure_log(
            app,
            gid,
            actor,
            Some(target),
            "touched a quarantined member",
        )
        .await;
    }
    if e.action_type != A::MemberRoleUpdate {
        let what = "touched a quarantined member";
        return quarantine_and_revert(app, gid, actor, what).await;
    }
    // An autorole bot right after a rejoin's quarantine: undone, not punished (as 11-11).
    // Any number of bots and changes in the grace, but only plain roles: a dangerous or permit
    // role is punished as before.
    if rejoined_recently(gid, target)
        && is_bot(app, actor).await
        && plain_roles_added(app, gid, e).await
    {
        undo_role_change(app, &cfg, gid, target).await;
        return Ok(());
    }
    if !punish {
        undo_role_change(app, &cfg, gid, target).await;
        let what = "changed the roles of a quarantined member";
        return undone_log(app, gid, actor, Some(target), what, OFF).await;
    }
    // A failed undo must not spare the actor, nor wait for its retry.
    let undone = back_to_quarantine(app, &cfg, gid, target).await;
    let r =
        quarantine_and_revert(app, gid, actor, "changed the roles of a quarantined member").await;
    if let Err(err) = undone {
        tracing::warn!(?err, "undoing a quarantined member's role change failed");
        undo_role_change(app, &cfg, gid, target).await;
    }
    r
}

/// A member overwrite that gives a quarantined member channel access is the hold's matter too
///: undone, and the actor quarantined as for a role change. A join quarantine only undoes.
/// Lifting the quarantine's own deny (clearing its bits or deleting the overwrite) is a grant too.
pub(crate) async fn hold_overwrite(
    app: &App,
    e: &AuditLogEntry,
    actor: Id<UserMarker>,
    punish: bool,
) -> Result<()> {
    let (Some(gid), Some(channel), Some(o)) = (e.guild_id, e.target_id, e.options.as_ref()) else {
        return Ok(());
    };
    // A create has no old values and a delete no new ones: both read as empty.
    let bits = |allow: bool| {
        e.changes.iter().find_map(|c| match c {
            AuditLogChange::Allow { old, new } if allow => Some((*old, *new)),
            AuditLogChange::Deny { old, new } if !allow => Some((*old, *new)),
            _ => None,
        })
    };
    let empty = Permissions::empty();
    let allow = bits(true);
    let (old_allow, new_allow) = allow.unwrap_or((None, None));
    let (old_deny, new_deny) = bits(false).map_or((empty, empty), |(o, n)| {
        (o.unwrap_or(empty), n.unwrap_or(empty))
    });
    let gained = new_allow.unwrap_or(empty) - old_allow.unwrap_or(empty);
    // Removing a deny grants as much as adding an allow (a delete removes all of it).
    let lost = old_deny - new_deny;
    if gained.is_empty() && lost.is_empty() {
        return Ok(());
    }
    let user = match (o.id, o.kind.as_deref()) {
        (Some(user), Some("1")) => user.cast::<UserMarker>(),
        (Some(role), Some("0")) => {
            return hold_role_overwrite(app, gid, channel.cast(), role.cast(), gained | lost).await
        }
        _ => return Ok(()),
    };
    // A member's lost deny matters only where the quarantine put it (`quarantine_overwrites`).
    if gained.is_empty() && !hid_channel(app, gid, user, channel.get()).await? {
        return Ok(());
    }
    let Some(on_join) = quarantine_kind(app, gid, user).await? else {
        return Ok(());
    };
    let cfg = app.cfg_or_last(gid.get()).await.unwrap_or_else(|(c, _)| c);
    let (whitelisted, unsure) = hold_whitelisted(app, &cfg, gid, actor, user, on_join).await;
    if !hold_violation(actor.get(), user.get(), true, whitelisted) {
        return Ok(());
    }
    let undo = async {
        let live = app.http.channel(channel.cast()).await?.model().await?;
        let now = live
            .permission_overwrites
            .unwrap_or_default()
            .into_iter()
            .find(|o| o.id.get() == user.get());
        // The allow as it was, and the lost deny back on top of what is there now.
        let o = PermissionOverwrite {
            id: user.cast(),
            kind: PermissionOverwriteType::Member,
            allow: Some(match allow {
                Some((old, _)) => old.unwrap_or(empty),
                None => now.as_ref().map_or(empty, |o| o.allow),
            }),
            deny: Some(now.map_or(empty, |o| o.deny) | lost),
        };
        crate::live::put_overwrite(app, gid, channel.cast(), &o, None).await?;
        anyhow::Ok(())
    };
    // A failed undo must not spare the actor, and staff are told.
    let failed = undo.await.err();
    if let Some(err) = &failed {
        tracing::warn!(?err, "undoing a quarantined member's overwrite failed");
        let alert =
            format!("{NO} **Could not take back channel access given to a quarantined member**");
        let log = security_log(
            "Anti Nuke",
            "log.anti_nuke.overwrite_not_taken_back",
            &[
                ("by", &mention(actor.get())),
                ("member", &mention(user.get())),
                ("alert", &alert),
                ("channel", &format!("<#{channel}>")),
                ("error", &crate::http_err::why(err)),
            ],
        );
        if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
            tracing::warn!(?e, "failed undo log failed");
        }
    }
    if on_join || !cfg.antinuke.quarantine_hold {
        return Ok(());
    }
    let what = "gave a quarantined member channel access";
    // After a failed undo, an "undone" log would be false; the failure log above says it.
    if (unsure || !punish) && failed.is_some() {
        return Ok(());
    }
    if unsure {
        return unsure_log(app, gid, actor, Some(user), what).await;
    }
    if !punish {
        return undone_log(app, gid, actor, Some(user), what, OFF).await;
    }
    quarantine_and_revert(app, gid, actor, what).await
}

/// Whether the hold spares `actor` (quarantine whitelist), and whether that could not be read.
/// Unread, the hold undoes but punishes nobody: a lookup error must not quarantine staff (#97),
/// nor leave the quarantined member what they were given (owner decision: undo, not punish).
async fn hold_whitelisted(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    target: Id<UserMarker>,
    on_join: bool,
) -> (bool, bool) {
    // A Trusted Admin is not exempt from a quarantine (owner decision 11-17, option A): only an Owner or
    // Extra Owner gives a quarantined member roles back. A join quarantine (an unverified joiner)
    // still lets a Trusted Admin through, as do a permit's `quarantine` flag and the quarantine
    // whitelist.
    // Below Extra Owner, the flag and the whitelist spare the actor only for a member who held no
    // staff roles: staff go free only through an Owner or Extra Owner, as `unquarantine` asks.
    let listed = async {
        let level = app.cached_level(gid, actor, None).await?;
        if matches!(level, permits::Level::Owner | permits::Level::ExtraOwner) {
            return anyhow::Ok(true);
        }
        if !(app.quarantine_listed(cfg, gid, actor).await? || hold_exempt(&level, on_join)) {
            return Ok(false);
        }
        let saved: Option<Vec<i64>> = sqlx::query_scalar(
            "SELECT saved_roles FROM quarantines WHERE guild_id = $1 AND user_id = $2",
        )
        .bind(gid.get() as i64)
        .bind(target.get() as i64)
        .fetch_optional(&app.pool)
        .await?;
        let owner = app.guild_info(gid).await?.owner;
        Ok(
            !held_staff(app, gid, owner, target, &saved.unwrap_or_default())
                .await?
                .1,
        )
    };
    match listed.await {
        Ok(w) => (w, false),
        Err(e) => {
            tracing::warn!(
                ?e,
                "quarantine whitelist lookup failed, undoing without punishment"
            );
            (false, true)
        }
    }
}

/// The level a quarantined member's saved `roles` give back, and whether that makes them staff: a
/// permit, or a role with dangerous permissions (judged as before a role lock stripped them).
pub(crate) async fn held_staff(
    app: &App,
    gid: Id<GuildMarker>,
    owner: Id<UserMarker>,
    target: Id<UserMarker>,
    roles: &[i64],
) -> Result<(permits::Level, bool)> {
    let member = crate::http_err::member(&app.http, gid, target).await?;
    let held = permits::resolve(
        &app.pool,
        gid.get() as i64,
        owner.get() as i64,
        target.get() as i64,
        member.is_some_and(|m| m.user.bot),
    )
    .await?;
    let perms = crate::lockdown::unlocked_role_perms(app, gid).await?;
    let dangerous = roles.iter().any(|r| {
        Id::new_checked(*r as u64)
            .and_then(|r| perms.get(&r))
            .is_some_and(|p| p & brim_antinuke::DANGEROUS_PERMS != 0)
    });
    // `resolve` gives a quarantined member no permit at all, so the member's own rows are read here.
    let permit: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM permit_members WHERE guild_id = $1 AND user_id = $2)",
    )
    .bind(gid.get() as i64)
    .bind(target.get() as i64)
    .fetch_one(&app.pool)
    .await?;
    let staff = held != permits::Level::None || permit || dangerous;
    Ok((held, staff))
}

/// The level half of the quarantine hold's exemption: Owner, Extra Owner, or a permit with the
/// `quarantine` whitelist flag. A Trusted Admin only for a join quarantine.
pub(super) fn hold_exempt(level: &permits::Level, on_join: bool) -> bool {
    (on_join || !matches!(level, permits::Level::TrustedAdmin)) && level.whitelisted("quarantine")
}

/// Whether the quarantine put a deny on `user`'s overwrite in `channel` (`hide_channels`).
async fn hid_channel(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    channel: u64,
) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM quarantine_overwrites WHERE guild_id = $1 AND user_id = $2 AND channel_id = $3)",
    )
    .bind(gid.get() as i64)
    .bind(user.get() as i64)
    .bind(channel as i64)
    .fetch_one(&app.pool)
    .await?)
}

/// A managed role's overwrite (booster, a bot's role) that now grants more in a channel: the
/// members it holds who are really quarantined get a member deny over those bits, as at contain
///. Nobody is punished: staff set up booster channels as normal work.
async fn hold_role_overwrite(
    app: &App,
    gid: Id<GuildMarker>,
    channel: Id<twilight_model::id::marker::ChannelMarker>,
    role: Id<RoleMarker>,
    gained: Permissions,
) -> Result<()> {
    if !app.guild_info(gid).await?.managed.contains(&role) {
        return Ok(());
    }
    // A quarantined member keeps their managed roles, and the saved list holds them.
    let held: Vec<i64> = sqlx::query_scalar(
        "SELECT user_id FROM quarantines WHERE guild_id = $1 AND NOT on_join AND $2 = ANY(saved_roles)",
    )
    .bind(gid.get() as i64)
    .bind(role.get() as i64)
    .fetch_all(&app.pool)
    .await?;
    if held.is_empty() {
        return Ok(());
    }
    let ows = app
        .http
        .channel(channel)
        .await?
        .model()
        .await?
        .permission_overwrites
        .unwrap_or_default();
    for u in held {
        let user = Id::new(u as u64);
        let own = ows
            .iter()
            .find(|o| o.id.get() == user.get())
            .map(|o| (o.allow, o.deny));
        if let Err(e) = deny_member(app, gid, user, channel, gained, own).await {
            tracing::warn!(
                ?e,
                user = u,
                "denying a quarantined member a role's new access failed"
            );
        }
    }
    Ok(())
}

/// Sets a quarantined member's roles back to what [`quarantine_roles`] leaves.
async fn back_to_quarantine(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
) -> Result<()> {
    let member = app.http.guild_member(gid, user).await?.model().await?;
    let (q, managed) = quarantine_parts(app, gid, cfg).await?;
    let roles = quarantine_roles(q, &member.roles, &managed);
    app.http
        .update_guild_member(gid, user)
        .roles(&roles)
        .await?;
    Ok(())
}

/// Undoes a role change on a held member without punishing anyone. Discord failing is tried once
/// more after 2 s, then told to staff in the anti-nuke log.
async fn undo_role_change(app: &App, cfg: &GuildCfg, gid: Id<GuildMarker>, user: Id<UserMarker>) {
    let Err(e) = back_to_quarantine(app, cfg, gid, user).await else {
        return;
    };
    tracing::warn!(
        ?e,
        "undoing a quarantined member's role change failed, trying again"
    );
    tokio::time::sleep(Duration::from_secs(2)).await;
    let Err(e) = back_to_quarantine(app, cfg, gid, user).await else {
        return;
    };
    tracing::warn!(
        ?e,
        "undoing a quarantined member's role change failed twice"
    );
    let alert = format!("{NO} **Could not take back roles given to a quarantined member**");
    let log = security_log(
        "Anti Nuke",
        "log.anti_nuke.roles_not_taken_back",
        &[
            ("member", &mention(user.get())),
            ("alert", &alert),
            ("error", &crate::http_err::why(&e)),
        ],
    );
    if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
        tracing::warn!(?e, "failed undo log failed");
    }
}

/// How long after a rejoin's quarantine a bot's role change counts as an autorole.
const REJOIN_GRACE: Duration = Duration::from_secs(60);

type Rejoins = std::sync::Mutex<HashMap<(u64, u64), Instant>>;
static REJOINED: std::sync::LazyLock<Rejoins> = std::sync::LazyLock::new(Default::default);

/// Notes a quarantine put back on a rejoin. In memory: after a restart the grace is gone and the
/// bot is quarantined as before, which fails safe.
pub(super) fn note_rejoin(gid: Id<GuildMarker>, user: Id<UserMarker>) {
    let mut all = REJOINED.lock().unwrap_or_else(|p| p.into_inner());
    all.retain(|_, at| at.elapsed() < REJOIN_GRACE);
    all.insert((gid.get(), user.get()), Instant::now());
}

fn rejoined_recently(gid: Id<GuildMarker>, user: Id<UserMarker>) -> bool {
    let all = REJOINED.lock().unwrap_or_else(|p| p.into_inner());
    all.get(&(gid.get(), user.get()))
        .is_some_and(|at| at.elapsed() < REJOIN_GRACE)
}

/// The entry adds only roles an autorole gives: no dangerous permissions (as held before a role
/// lock, read live) and no permit. A failed lookup or an unknown role counts as not plain.
async fn plain_roles_added(app: &App, gid: Id<GuildMarker>, e: &AuditLogEntry) -> bool {
    let added = roles_changed(e, true);
    let check = async {
        // Read live: a role created a moment ago is not in the cached guild info.
        let live = app.http.roles(gid).await?.models().await?;
        let live = live.iter().map(|r| (r.id, r.permissions.bits())).collect();
        let perms = crate::lockdown::unlocked(app, gid, live).await?;
        let permit = permits::permit_roles(&app.pool, gid.get() as i64).await?;
        anyhow::Ok(added.iter().all(|r| {
            !permit.contains(&(r.get() as i64))
                && perms
                    .get(r)
                    .is_some_and(|p| p & brim_antinuke::DANGEROUS_PERMS == 0)
        }))
    };
    check.await.unwrap_or(false)
}
