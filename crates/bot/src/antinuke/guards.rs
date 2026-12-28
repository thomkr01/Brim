//! The guards of dangerous changes: permissions given to a role, a member, a bot or a channel, the vanity
//! URL, punishments up the ranks, locked channels and added apps.
use super::{
    contain::bot_role,
    count,
    permit_roles::{role_ids, take_back_log_due, TAKE_BACKS, TAKE_BACK_LOG_EVERY},
    report::{undone_log, OFF},
    revert::{quarantine_and_revert, REVERT_REASON},
    watched,
};
use crate::{
    app::{App, GuildCfg},
    events::send_log,
    live::Of,
    verify::given::roles_changed,
};
use anyhow::Result;
use brim_antinuke::{gained_dangerous, has_dangerous, Action};
use brim_core::permits;
use brim_logging::{
    embed::{user as mention, NO},
    overlay::security_log,
    LogKind,
};
use serde_json::json;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use twilight_http::request::{AuditLogReason, Method, RequestBuilder};
use twilight_model::{
    guild::{
        audit_log::{AuditLogChange, AuditLogEntry, AuditLogEventType as A},
        Permissions,
    },
    http::permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
    id::{
        marker::{GenericMarker, GuildMarker, RoleMarker, UserMarker},
        Id,
    },
};

/// How long the BotAdd guard waits before reading a bot's own role a second time.
#[cfg(not(test))]
const BOT_ROLE_RETRY: Duration = Duration::from_secs(3);
#[cfg(test)]
const BOT_ROLE_RETRY: Duration = Duration::from_millis(10);

/// The dangerous grant guard (roles, members, bots, channel overwrites) and the vanity guard.
/// Undoes the change where the bot can, then quarantines the actor if `punish`.
pub(super) async fn guard_perms(
    app: &App,
    cfg: &GuildCfg,
    e: &AuditLogEntry,
    actor: Id<UserMarker>,
    punish: bool,
) -> Result<()> {
    let (Some(gid), Some(target)) = (e.guild_id, e.target_id) else {
        return Ok(());
    };
    let an = &cfg.antinuke;
    // Owner 2026-11-15: dangerous permissions are given only by an Owner, Extra Owner or Trusted
    // Admin, whatever the toggles and whitelist flags say; never by a bot.
    let grant = matches!(
        e.action_type,
        A::RoleCreate
            | A::RoleUpdate
            | A::MemberRoleUpdate
            | A::BotAdd
            | A::ChannelCreate
            | A::ChannelOverwriteCreate
            | A::ChannelOverwriteUpdate
    );
    if !(grant || an.vanity_guard) {
        return Ok(());
    }
    // The quarantine role itself: power given to it reaches every quarantined member, staff too,
    // so only an Owner or Extra Owner gives it any (owner decision 2026-11-18). A Trusted Admin's change
    // is undone, never punished.
    let q_role = an.quarantine_role.is_some_and(|q| match e.action_type {
        A::RoleUpdate => target.cast() == q,
        A::ChannelOverwriteCreate | A::ChannelOverwriteUpdate => e
            .options
            .as_ref()
            .is_some_and(|o| o.kind.as_deref() == Some("0") && o.id.is_some_and(|i| i.cast() == q)),
        A::ChannelCreate => e.changes.iter().any(|c| match c {
            AuditLogChange::PermissionOverwrites {
                new: Some(list), ..
            } => list
                .iter()
                .any(|o| o.id.cast() == q && has_dangerous(o.allow.bits())),
            _ => false,
        }),
        _ => false,
    });
    let guard = Guard {
        app,
        e,
        gid,
        target,
        actor,
        q_role,
        grant,
    };
    let found = match e.action_type {
        A::RoleCreate => guard.role_create().await?,
        A::RoleUpdate => guard.role_update().await?,
        A::MemberRoleUpdate => guard.member_roles().await?,
        A::BotAdd => guard.bot_add().await?,
        A::ChannelCreate => guard.channel_create().await?,
        A::ChannelOverwriteCreate | A::ChannelOverwriteUpdate => guard.overwrite().await?,
        A::GuildUpdate if an.vanity_guard => guard.vanity().await?,
        _ => None,
    };
    let Some(Guarded {
        why,
        undo,
        skipped,
        doubt,
    }) = found
    else {
        return Ok(());
    };
    let failed = undo.err().map(|err| {
        tracing::warn!(?err, why, "undoing a guarded change failed");
        format!("NOT undone: {err}. Check it and set it back by hand")
    });
    let member = match e.action_type {
        A::MemberRoleUpdate | A::BotAdd => Some(target.cast()),
        A::ChannelOverwriteCreate | A::ChannelOverwriteUpdate => e
            .options
            .as_ref()
            .filter(|o| o.kind.as_deref() == Some("1"))
            .and_then(|o| o.id)
            .map(|id| id.cast()),
        _ => None,
    };
    let quiet = doubt != Doubt::No || !punish;
    // A reaction-role or sticky bot gives the role again at once: log each loop once (as permit roles).
    let mut repeats = String::new();
    if quiet && failed.is_none() && e.action_type == A::MemberRoleUpdate {
        let mut set = role_ids(e, true);
        set.sort();
        let key = (gid.get(), actor.get(), set);
        match take_back_log_due(&mut TAKE_BACKS.lock().unwrap(), key, Instant::now()) {
            None => return Ok(()),
            Some(Some((n, since))) => {
                let at = crate::app::now_secs() - since.elapsed().as_secs() as i64;
                repeats =
                    format!(" Taken back {n} more times since <t:{at}:R>, not logged one by one.");
            }
            Some(None) => {}
        }
    }
    let skip = "not set back: the permissions were changed again since, so that later change stays. Check them";
    let action = match (&failed, skipped) {
        (Some(f), _) => Some(f.as_str()),
        (None, true) => Some(skip),
        (None, false) => None,
    };
    if let Some(action) = action {
        let logged = undone_log(app, gid, actor, member, why, action).await;
        if quiet {
            return logged;
        }
        if let Err(err) = logged {
            tracing::warn!(?err, "anti-nuke log failed");
        }
    } else if doubt != Doubt::No {
        let action = if doubt == Doubt::TrustedAdmin {
            format!("undone: only an Owner or Extra Owner gives the quarantine role permissions. A Trusted Admin is never punished.{repeats}")
        } else {
            format!(
                "undone where it can be; not quarantined: their permits could not be read.{repeats}"
            )
        };
        return undone_log(app, gid, actor, member, why, &action).await;
    } else if !punish {
        return undone_log(app, gid, actor, member, why, &format!("{OFF}.{repeats}")).await;
    }
    quarantine_and_revert(app, gid, actor, why).await
}

/// Why a guarded change is undone but its actor not punished.
#[derive(Clone, Copy, PartialEq)]
enum Doubt {
    No,
    /// A level or a role could not be read.
    Unread,
    /// A Trusted Admin gave the quarantine role power.
    TrustedAdmin,
}

/// A guarded change by someone who may not make it.
struct Guarded {
    why: &'static str,
    /// The undo; a failed one is logged and the actor is still quarantined.
    undo: Result<()>,
    /// A later change already replaced the entry's value: setting back would undo that one too.
    skipped: bool,
    doubt: Doubt,
}

/// The dangerous permissions `new` has over `old`: gives `old`.
fn gained(old: Option<Permissions>, new: Option<Permissions>) -> Option<Permissions> {
    let bits = |p: Option<Permissions>| p.map_or(0, |p| p.bits());
    gained_dangerous(bits(old), bits(new)).then(|| old.unwrap_or(Permissions::empty()))
}

/// One audit entry under [`guard_perms`]. Each guard gives None for a change it allows.
struct Guard<'a> {
    app: &'a App,
    e: &'a AuditLogEntry,
    gid: Id<GuildMarker>,
    target: Id<GenericMarker>,
    actor: Id<UserMarker>,
    /// The change gives the quarantine role power.
    q_role: bool,
    /// The change gives permissions; else it is the vanity URL.
    grant: bool,
}

impl Guard<'_> {
    /// Asked only once the entry is a guarded change. None: the actor may do it. Unread, the change
    /// is undone but nobody punished (owner decision).
    async fn spared(&self) -> Option<Doubt> {
        let &Self {
            app, gid, actor, ..
        } = self;
        let exempt = if self.q_role {
            match app.guild_info(gid).await {
                Ok(info) => match app.level(gid, info.owner, actor).await {
                    Ok(permits::Level::TrustedAdmin) => return Some(Doubt::TrustedAdmin),
                    level => level
                        .map(|l| matches!(l, permits::Level::Owner | permits::Level::ExtraOwner)),
                },
                Err(e) => Err(e),
            }
        } else if self.grant {
            app.is_immune(gid, actor).await
        } else {
            app.whitelisted(gid, actor, "antinuke").await
        };
        match exempt {
            Ok(true) => None,
            Ok(false) => Some(Doubt::No),
            Err(e) => {
                tracing::warn!(
                    ?e,
                    "anti-nuke exemption lookup failed, undoing without punishment"
                );
                Some(Doubt::Unread)
            }
        }
    }

    /// A new role with dangerous permissions.
    async fn role_create(&self) -> Result<Option<Guarded>> {
        let &Self {
            app,
            e,
            gid,
            target,
            ..
        } = self;
        if !e.changes.iter().any(|c| matches!(c, AuditLogChange::Permissions { new, .. } if gained(None, *new).is_some())) {
            return Ok(None);
        }
        let Some(mut doubt) = self.spared().await else {
            return Ok(None);
        };
        let mut keep_bits = None;
        let mut skipped = false;
        // A bot's own role is judged on its BotAdd entry, by who added the bot: this entry
        // may name the bot. Unread, the role is emptied but nobody punished.
        match async { anyhow::Ok(app.http.roles(gid).await?.models().await?) }.await {
            Ok(roles) => {
                let bot_own = |r: &twilight_model::guild::Role| {
                    r.id == target.cast() && r.tags.as_ref().is_some_and(|t| t.bot_id.is_some())
                };
                if roles.iter().any(bot_own) {
                    return Ok(None);
                }
                // Only the dangerous bits it still holds go: a catch-up has no age limit, and a
                // later change by someone else must stay.
                // Deleted since: nothing to undo, and nothing "changed again" to log.
                let Some(now) = roles
                    .iter()
                    .find(|r| r.id == target.cast())
                    .map(|r| r.permissions.bits())
                else {
                    return Ok(None);
                };
                keep_bits = Some(now & !brim_antinuke::DANGEROUS_PERMS);
                skipped = !has_dangerous(now);
            }
            Err(err) => {
                tracing::warn!(
                    ?err,
                    "reading the new role failed, emptying it without punishment"
                );
                doubt = Doubt::Unread;
            }
        }
        let mut undo = Ok(());
        if !skipped {
            // Unread, every permission goes.
            let rest = Permissions::from_bits_retain(keep_bits.unwrap_or(0));
            undo = app
                .http
                .update_role(gid, target.cast())
                .permissions(rest)
                .await
                .map(drop)
                .map_err(Into::into);
        }
        Ok(Some(Guarded {
            why: "created a role with dangerous permissions",
            undo,
            skipped,
            doubt,
        }))
    }

    /// A role that got dangerous permissions.
    async fn role_update(&self) -> Result<Option<Guarded>> {
        let &Self {
            app,
            e,
            gid,
            target,
            ..
        } = self;
        let Some((old, new)) = e.changes.iter().find_map(|c| match c {
            AuditLogChange::Permissions { old, new } => gained(*old, *new).map(|o| (o, *new)),
            _ => None,
        }) else {
            return Ok(None);
        };
        // Mention @everyone alone on a staff permit role (not a main role) is allowed, as on
        // the security score. Unread staff roles count as none.
        let added = new.map_or(0, |n| n.bits()) & !old.bits();
        if added & brim_antinuke::STAFF_DANGEROUS == 0 {
            let staff = brim_core::permits::all_staff_roles(&app.pool, gid.get() as i64).await;
            let main = app
                .cfg(gid.get())
                .await
                .map(|c| c.lockdown.main_roles.clone());
            if staff.is_ok_and(|s| s.contains(&(target.get() as i64)))
                && main.is_ok_and(|m| !m.contains(&target.cast()))
            {
                return Ok(None);
            }
        }
        let Some(doubt) = self.spared().await else {
            return Ok(None);
        };
        let mut skipped = false;
        let undo = async {
            let roles = app.http.roles(gid).await?.models().await?;
            let now = roles
                .iter()
                .find(|r| r.id == target.cast())
                .map(|r| r.permissions);
            if now != new {
                skipped = true;
                return Ok(());
            }
            app.http
                .update_role(gid, target.cast())
                .permissions(old)
                .await?;
            Ok(())
        }
        .await;
        Ok(Some(Guarded {
            why: "gave a role dangerous permissions",
            undo,
            skipped,
            doubt,
        }))
    }

    /// A member who got a role with dangerous permissions.
    async fn member_roles(&self) -> Result<Option<Guarded>> {
        let &Self {
            app,
            e,
            gid,
            target,
            ..
        } = self;
        let given = roles_changed(e, true);
        if given.is_empty() {
            return Ok(None);
        }
        // Only Discord gives a managed role, and it cannot be taken off (a bot's own role is
        // judged on its BotAdd entry). Fails closed: unread, every given role is taken back.
        let (added, unread) = match dangerous_given(app, gid, &given).await {
            Ok(added) => (added, false),
            Err(err) => {
                tracing::warn!(
                    ?err,
                    "reading the given roles failed, taking them back without punishment"
                );
                (given, true)
            }
        };
        if added.is_empty() {
            return Ok(None);
        }
        let Some(mut doubt) = self.spared().await else {
            return Ok(None);
        };
        if unread {
            doubt = Doubt::Unread;
        }
        let mut undo = Ok(());
        // Each role on its own: unread, the list may hold a managed role Discord refuses, and
        // that must not keep the dangerous ones after it.
        for r in added {
            if let Err(err) = app
                .http
                .remove_guild_member_role(gid, target.cast(), r)
                .await
            {
                undo = Err(err.into());
            }
        }
        Ok(Some(Guarded {
            why: "gave a member a role with dangerous permissions",
            undo,
            skipped: false,
            doubt,
        }))
    }

    /// A new bot whose own role has dangerous permissions.
    async fn bot_add(&self) -> Result<Option<Guarded>> {
        let &Self {
            app,
            gid,
            target,
            actor,
            ..
        } = self;
        // The bot's own role, made with the bot; its RoleCreate entry is skipped above.
        // Unread, staff are told to check the bot: an error must not pass as "no dangerous role".
        // Read again once after a while: the role may not be listed yet when the entry comes.
        let mut found = bot_role(app, gid, target.cast()).await;
        if !matches!(found, Ok(Some(_))) {
            tokio::time::sleep(BOT_ROLE_RETRY).await;
            found = bot_role(app, gid, target.cast()).await;
        }
        let found = match found {
            Ok(Some(r)) => r,
            // Still not listed after the second read: unchecked, as for an error.
            res => {
                tracing::warn!(?res, "reading a new bot's role failed");
                if self.spared().await.is_none() {
                    return Ok(None);
                }
                let action = "not checked: the bot's role could not be read. Check its permissions";
                undone_log(app, gid, actor, Some(target.cast()), "added a bot", action).await?;
                return Ok(None);
            }
        };
        let (role, perms) = found;
        if !has_dangerous(perms) {
            return Ok(None);
        }
        let Some(doubt) = self.spared().await else {
            return Ok(None);
        };
        let undo = app
                .http
                .update_role(gid, role)
                .permissions(Permissions::empty())
                .reason("Anti-nuke: only an Owner, Extra Owner or Trusted Admin adds a bot with dangerous permissions")
                .await
                .map(drop)
                .map_err(Into::into);
        Ok(Some(Guarded {
            why: "added a bot with dangerous permissions",
            undo,
            skipped: false,
            doubt,
        }))
    }

    /// A new channel that gives dangerous permissions beyond its category.
    async fn channel_create(&self) -> Result<Option<Guarded>> {
        let &Self {
            app,
            e,
            gid,
            target,
            ..
        } = self;
        // A channel can be made with its overwrites (S22): Discord logs them in the create
        // entry, not as overwrite entries, so the grant guard reads them here.
        use twilight_model::channel::permission_overwrite::PermissionOverwriteType as K;
        let given: Vec<(Id<GenericMarker>, K)> = e
            .changes
            .iter()
            .find_map(|c| match c {
                AuditLogChange::PermissionOverwrites {
                    new: Some(list), ..
                } => Some(list),
                _ => None,
            })
            .into_iter()
            .flatten()
            .filter(|o| has_dangerous(o.allow.bits()))
            .map(|o| (o.id, o.kind))
            .collect();
        if given.is_empty() {
            return Ok(None);
        }
        let channel = target.cast();
        // The category's overwrites: a channel made in a category copies them, so only what
        // the new channel gives beyond its category is a grant.
        let live = async {
            let c = app.http.channel(channel).await?.model().await?;
            let parent = match c.parent_id {
                Some(p) => {
                    app.http
                        .channel(p)
                        .await?
                        .model()
                        .await?
                        .permission_overwrites
                }
                None => None,
            };
            anyhow::Ok((
                c.permission_overwrites.unwrap_or_default(),
                parent.unwrap_or_default(),
            ))
        }
        .await;
        let danger = Permissions::from_bits_retain(brim_antinuke::DANGEROUS_PERMS);
        // Only the new dangerous bits each overwrite still holds go; its other bits stay.
        let left: Vec<_> = match &live {
            Ok((l, parent)) => l
                .iter()
                .filter(|o| given.contains(&(o.id, o.kind)))
                .filter_map(|o| {
                    let had = parent
                        .iter()
                        .find(|p| (p.id, p.kind) == (o.id, o.kind))
                        .map_or(Permissions::empty(), |p| p.allow);
                    let extra = (o.allow & danger) - had;
                    (!extra.is_empty()).then_some((*o, extra))
                })
                .collect(),
            Err(_) => vec![],
        };
        // Taken off already (an overwrite entry of the same channel) or deleted: nothing to do.
        if live.is_ok() && left.is_empty() {
            return Ok(None);
        }
        let Some(doubt) = self.spared().await else {
            return Ok(None);
        };
        let undo = async {
            live?;
            for (o, extra) in left {
                let o = PermissionOverwrite {
                    id: o.id,
                    kind: match o.kind {
                        K::Member => PermissionOverwriteType::Member,
                        _ => PermissionOverwriteType::Role,
                    },
                    allow: Some(o.allow - extra),
                    deny: Some(o.deny),
                };
                crate::live::put_overwrite(app, gid, channel, &o, None).await?;
            }
            anyhow::Ok(())
        }
        .await;
        Ok(Some(Guarded {
            why: "made a channel that gives a role or member dangerous permissions",
            undo,
            skipped: false,
            doubt,
        }))
    }

    /// A channel overwrite that gives dangerous permissions.
    async fn overwrite(&self) -> Result<Option<Guarded>> {
        let &Self {
            app,
            e,
            gid,
            target,
            ..
        } = self;
        // Any role or member (owner 2026-11-15); "1" is a member overwrite, "0" a role one.
        let Some((id, kind)) = e.options.as_ref().and_then(|o| match o.kind.as_deref() {
            Some("0") => Some((o.id?, PermissionOverwriteType::Role)),
            Some("1") => Some((o.id?, PermissionOverwriteType::Member)),
            _ => None,
        }) else {
            return Ok(None);
        };
        let Some((old, new)) = e.changes.iter().find_map(|c| match c {
            AuditLogChange::Allow { old, new } => gained(*old, *new).map(|o| (o, *new)),
            _ => None,
        }) else {
            return Ok(None);
        };
        let Some(doubt) = self.spared().await else {
            return Ok(None);
        };
        let channel = target.cast();
        let mut skipped = false;
        let undo = async {
            let now = app
                .http
                .channel(channel)
                .await?
                .model()
                .await?
                .permission_overwrites
                .unwrap_or_default()
                .into_iter()
                .find(|o| {
                    use twilight_model::channel::permission_overwrite::PermissionOverwriteType as K;
                    let member = matches!(kind, PermissionOverwriteType::Member);
                    o.id == id && (o.kind == K::Member) == member
                });
            if now.as_ref().map(|o| o.allow) != new {
                skipped = true;
                return Ok(());
            }
            if e.action_type == A::ChannelOverwriteCreate {
                let of = match kind {
                    PermissionOverwriteType::Member => Of::Member(id.cast()),
                    _ => Of::Role(id.cast()),
                };
                crate::live::drop_overwrite(app, gid, channel, of, None).await?;
                return Ok(());
            }
            // Keep the overwrite's current denies; only the allow change is undone.
            let deny = now.map(|o| o.deny);
            let o = PermissionOverwrite {
                id,
                kind,
                allow: Some(old),
                deny,
            };
            crate::live::put_overwrite(app, gid, channel, &o, None).await?;
            Ok(())
        }
        .await;
        Ok(Some(Guarded {
            why: "gave a role or member dangerous channel permissions",
            undo,
            skipped,
            doubt,
        }))
    }

    /// A changed vanity URL.
    async fn vanity(&self) -> Result<Option<Guarded>> {
        let &Self { app, e, gid, .. } = self;
        let Some(old) = e.changes.iter().find_map(|c| match c {
            AuditLogChange::VanityUrlCode { old, .. } => Some(old.clone()),
            _ => None,
        }) else {
            return Ok(None);
        };
        let Some(doubt) = self.spared().await else {
            return Ok(None);
        };
        // twilight has no vanity route, so this is a raw PATCH (needs Manage Server).
        let undo = match old {
            Some(code) => {
                async {
                    let req =
                        RequestBuilder::raw(Method::Patch, format!("guilds/{gid}/vanity-url"))
                            .json(&json!({ "code": code }))
                            .build()?;
                    app.http.request::<()>(req).await?;
                    anyhow::Ok(())
                }
                .await
            }
            None => Err(anyhow::anyhow!("the server had no vanity URL before")),
        };
        Ok(Some(Guarded {
            why: "changed the vanity URL",
            undo,
            skipped: false,
            doubt,
        }))
    }
}

/// A kick, ban or timeout done outside Brim to someone the actor does not outrank (owner decision
/// 2026-11-15): a ban is lifted, a timeout removed, a kicked or banned victim gets a one-use
/// invite by DM, and the actor is quarantined like any breach; with anti-nuke off or an immune
/// actor, only undone and logged. The guild owner outranks all. A leaver still loses their permit
/// (`permit_sync::on_leave`).
pub(super) async fn guard_rank(
    app: &App,
    cfg: &GuildCfg,
    e: &AuditLogEntry,
    actor: Id<UserMarker>,
    punish: bool,
) -> Result<()> {
    let (Some(gid), Some(target)) = (e.guild_id, e.target_id) else {
        return Ok(());
    };
    let target: Id<UserMarker> = target.cast();
    // Any unread level: undone and logged as if the victim held the highest level and the
    // actor none, and nobody is punished (owner decision 11-17: no punishment retry).
    let owner = app
        .guild_info(gid)
        .await
        .map(|i| i.owner)
        .inspect_err(|e| tracing::warn!(?e, "reading the owner for the rank guard failed"))
        .ok();
    // The bot owner skips the guard; a Discord owner paused by a rescue claim does not.
    let bot_owner = match owner {
        Some(_) => app.bot_owner(gid).await.ok(),
        None => None,
    };
    if bot_owner == Some(actor) || actor == target {
        return Ok(());
    }
    let timeout = e.action_type == A::MemberUpdate;
    let at = crate::voice_nuke::created_ms(e.id.get());
    let mut unread = owner.is_none();
    let victim = match (owner, crate::permit_sync::left_level(gid, target, at)) {
        (_, Some(l)) if !timeout => Ok(l),
        (None, _) => Ok(permits::Level::Owner),
        // A kick or ban whose MemberRemove did not run yet: still listed by id. `false`: only the
        // id is known, and the member is gone.
        (Some(owner), _) if !timeout => {
            let (g, o, u) = (gid.get() as i64, owner.get() as i64, target.get() as i64);
            permits::resolve(&app.pool, g, o, u, false).await
        }
        (Some(owner), _) => app.level(gid, owner, target).await,
    };
    let victim = victim.unwrap_or_else(|e| {
        tracing::warn!(
            ?e,
            "reading the victim's level failed, undoing without punishment"
        );
        unread = true;
        permits::Level::Owner
    });
    if victim == permits::Level::None {
        return Ok(());
    }
    // An actor who left since is judged by the level they had.
    let mine = match (owner, crate::permit_sync::left_level(gid, actor, at)) {
        (_, Some(l)) => l,
        (None, None) => permits::Level::None,
        (Some(owner), None) => app.level(gid, owner, actor).await.unwrap_or_else(|e| {
            tracing::warn!(
                ?e,
                "reading the actor's level failed, undoing without punishment"
            );
            unread = true;
            permits::Level::None
        }),
    };
    if mine.outranks(&victim) {
        return Ok(());
    }
    const REASON: &str = "Anti-nuke: only a higher level acts against a permit holder";
    let (what, undone) = match e.action_type {
        A::MemberBanAdd => {
            let r = app.http.delete_ban(gid, target).reason(REASON).await;
            ("banned", Some(("ban lifted", r.map(drop))))
        }
        A::MemberUpdate => {
            let r = app
                .http
                .update_guild_member(gid, target)
                .communication_disabled_until(None)
                .reason(REASON)
                .await;
            ("timed out", Some(("timeout removed", r.map(drop))))
        }
        _ => ("kicked", None),
    };
    let mut done = vec![];
    let mut undo_failed = false;
    match undone {
        Some((ok, Ok(()))) => done.push(ok.to_string()),
        Some((ok, Err(err))) => {
            tracing::warn!(
                ?err,
                "undoing a kick, ban or timeout of a higher level failed"
            );
            undo_failed = true;
            done.push(format!("failed, not {ok}"));
        }
        None => {}
    }
    if !timeout && undo_failed {
        done.push("no invite: the ban stays".into());
    } else if !timeout {
        done.push(reinvite(app, cfg, gid, target, what).await.into());
    }
    let why = format!(
        "{what} {}, who holds the same or a higher level; only a higher level may ({})",
        brim_core::people::person(target),
        done.join("; ")
    );
    let immune = mine.immune();
    if punish && !immune && !unread {
        return quarantine_and_revert(app, gid, actor, &why).await;
    }
    let tail = match (unread, immune, undo_failed) {
        (true, ..) => "not punished: a level could not be read",
        (_, true, false) => "undone, the actor is immune",
        (_, true, true) => "not undone, the actor is immune",
        (_, false, _) => "Anti-nuke is off, so nobody was punished",
    };
    let name = crate::reply::md(&crate::verify::guild_name(app, gid).await);
    crate::reply::dm_owner(
        app,
        gid,
        "dm.security",
        &format!(
            "**{name}**: {} {why}: {tail}.",
            brim_core::people::person(actor)
        ),
    )
    .await;
    let head = format!("{what} a member of the same or a higher level");
    let action = if immune || unread {
        format!("{}; {tail}", done.join("; "))
    } else {
        format!("{}. {OFF}", done.join("; "))
    };
    undone_log(app, gid, actor, Some(target), &head, &action).await
}

/// (guild, user) -> when Brim last made them an invite back.
static INVITED: std::sync::LazyLock<std::sync::Mutex<HashMap<(u64, u64), Instant>>> =
    std::sync::LazyLock::new(Default::default);

/// Best effort: a one-use invite, valid 24 hours, DMed to a member kicked or banned against the
/// rank rule, at most one per (guild, user) in 10 minutes (in memory). Made on the verification
/// channel, else the system channel; none for a bot. Returns the line for the log.
async fn reinvite(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    what: &str,
) -> &'static str {
    let bot = async { anyhow::Ok(app.http.user(user).await?.model().await?.bot) };
    match bot.await {
        Ok(false) => {}
        Ok(true) => return "no invite: a bot",
        Err(e) => {
            tracing::warn!(?e, "reading a kicked or banned user failed");
            return "no invite: Brim could not read the user";
        }
    }
    // A stored id from before the save-time checks may name another server's channel.
    let ours = match cfg.verification.channel {
        Some(c) => match app.guild_info(gid).await {
            Ok(info) => info.channels.contains(&c).then_some(c),
            Err(e) => {
                tracing::warn!(?e, "reading the server's channels for an invite failed");
                return "no invite: Brim could not read the server's channels";
            }
        },
        None => None,
    };
    let channel = match ours {
        Some(c) => Some(c),
        None => match app.http.guild(gid).await {
            Ok(r) => r.model().await.ok().and_then(|g| g.system_channel_id),
            Err(e) => {
                tracing::warn!(?e, "reading the system channel for an invite failed");
                None
            }
        },
    };
    let Some(ch) = channel else {
        return "no invite: no verification or system channel";
    };
    {
        let mut all = INVITED.lock().unwrap();
        all.retain(|_, at| at.elapsed() < TAKE_BACK_LOG_EVERY);
        if all.contains_key(&(gid.get(), user.get())) {
            return "no invite: one was sent in the last 10 minutes";
        }
        all.insert((gid.get(), user.get()), Instant::now());
    }
    let made = async {
        let req = app
            .http
            .create_invite(ch)
            .max_age(86_400)
            .max_uses(1)
            .unique(true);
        let bytes = req
            .reason("Anti-nuke: invite back after a kick or ban against the rank rule")
            .await?
            .bytes()
            .await?;
        let v: serde_json::Value = serde_json::from_slice(&bytes)?;
        anyhow::Ok(v["code"].as_str().map(String::from))
    };
    let code = match made.await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(?e, channel = ch.get(), "creating an invite failed");
            None
        }
    };
    let Some(code) = code else {
        INVITED.lock().unwrap().remove(&(gid.get(), user.get()));
        return "no invite: Brim could not create one";
    };
    let name = crate::reply::md(&crate::verify::guild_name(app, gid).await);
    let text = format!("You were {what} from **{name}** by someone who may not act against your level, so Brim set it aside. Join again with this invite (one use, valid 24 hours): https://discord.gg/{code}\nLeaving took your permit, Extra Owner or Trusted Admin: ask the owner to add you again.");
    if crate::reply::dm_msg(
        app,
        Some(gid),
        user,
        "dm.invite_back",
        &[("text", &text)],
        &[],
    )
    .await
    {
        "invite DM sent"
    } else {
        "invite DM failed (DMs closed?)"
    }
}

/// The roles of `given` that are not managed and carry dangerous permissions (a lock's saved ones
/// count). A failed lock read falls back to the live roles. Mention @everyone alone on a staff
/// permit role does not count: Auto Setup gives it on purpose, and the permit guard handles who
/// may hold that role.
pub(super) async fn dangerous_given(
    app: &App,
    gid: Id<GuildMarker>,
    given: &[Id<RoleMarker>],
) -> Result<Vec<Id<RoleMarker>>> {
    let staff = brim_core::permits::all_staff_roles(&app.pool, gid.get() as i64).await?;
    let main = app.cfg(gid.get()).await?.lockdown.main_roles.clone();
    // As the security score: a main role (every member has it) never gets the staff exception.
    let mask = |r: Id<RoleMarker>| {
        if staff.contains(&(r.get() as i64)) && !main.contains(&r) {
            brim_antinuke::STAFF_DANGEROUS
        } else {
            brim_antinuke::DANGEROUS_PERMS
        }
    };
    let pick = |managed: &dyn Fn(Id<RoleMarker>) -> bool,
                perms: &dyn Fn(Id<RoleMarker>) -> Option<u64>| {
        given
            .iter()
            .copied()
            .filter(|r| !managed(*r) && perms(*r).is_some_and(|p| p & mask(*r) != 0))
            .collect()
    };
    match crate::lockdown::unlocked_info(app, gid).await {
        Ok(info) => Ok(pick(&|r| info.managed.contains(&r), &|r| {
            info.role_perms.get(&r).copied()
        })),
        Err(err) => {
            tracing::warn!(
                ?err,
                "reading the saved lock permissions failed, using the live roles"
            );
            let roles = app.http.roles(gid).await?.models().await?;
            let find = |r: Id<RoleMarker>| roles.iter().find(|x| x.id == r);
            Ok(pick(&|r| find(r).is_some_and(|x| x.managed), &|r| {
                find(r).map(|x| x.permissions.bits())
            }))
        }
    }
}

/// A change to something an active lock holds, with the value the lock left there.
#[derive(Debug, PartialEq)]
pub(super) enum Locked {
    /// A stripped role's permissions changed: `to` is what the locks left it.
    Role { id: u64, to: Permissions },
    /// A locked overwrite changed or was deleted: `allow`/`deny` are what the lock wrote.
    Overwrite {
        channel: u64,
        role: u64,
        allow: Permissions,
        deny: Permissions,
    },
}

/// What `e` changed of the active locks' targets, if anything. The target comes from the lock
/// snapshots, never from the entry: two quick edits would otherwise set back to the first edit.
pub(super) fn lock_target(
    e: &AuditLogEntry,
    locks: &[brim_automod::lockdown::Snapshot],
) -> Option<Locked> {
    use brim_automod::lockdown::DANGEROUS;
    let target = e.target_id?.get();
    match e.action_type {
        A::RoleUpdate => {
            let old = e.changes.iter().find_map(|c| match c {
                AuditLogChange::Permissions { old, .. } => Some(old.map_or(0, |o| o.bits())),
                _ => None,
            })?;
            let held = brim_automod::lockdown::held_role(locks, target)?;
            // A set-back never adds a dangerous bit the role lacked before this change: a channel
            // lock takes none, and the saved value may hold some staff removed since.
            Some(Locked::Role {
                id: target,
                to: Permissions::from_bits_retain(held & !(DANGEROUS & !old)),
            })
        }
        A::ChannelOverwriteUpdate | A::ChannelOverwriteDelete => {
            let role = e.options.as_ref()?.id?.get();
            let (allow, deny) = brim_automod::lockdown::held_overwrite(locks, target, role)?;
            // As for a role: never allow a dangerous bit the entry's old allow lacked.
            let old_allow = e
                .changes
                .iter()
                .find_map(|c| match c {
                    AuditLogChange::Allow { old, .. } => Some(old.map_or(0, |o| o.bits())),
                    _ => None,
                })
                .unwrap_or(0);
            let allow = allow & !(DANGEROUS & !old_allow);
            Some(Locked::Overwrite {
                channel: target,
                role,
                allow: Permissions::from_bits_retain(allow),
                deny: Permissions::from_bits_retain(deny),
            })
        }
        _ => None,
    }
}

/// During a lock, a change to a locked role or overwrite is set back (unless an Owner, Extra
/// Owner or Trusted Admin made it), logged, and counted on the Channel or Role Updates card
/// if `punish` (anti-nuke on).
pub(crate) async fn guard_lock(
    app: &App,
    cfg: &GuildCfg,
    e: &AuditLogEntry,
    actor: Id<UserMarker>,
    punish: bool,
) -> Result<()> {
    let Some(gid) = e.guild_id else {
        return Ok(());
    };
    let target = async || {
        let locks = crate::lockdown::active_locks(app, gid.get()).await?;
        anyhow::Ok(lock_target(e, &locks))
    };
    if target().await?.is_none() {
        return Ok(());
    }
    // Unknown is set back as for anyone, but not counted: undo, not punish.
    let lookup = app.is_immune(gid, actor).await;
    let unsure = lookup.is_err();
    let immune = lookup.unwrap_or(false);
    // Read again while no lock or unlock runs: a set-back after an unlock would lock for good.
    let one = crate::lockdown::exclusive(app, gid).await;
    let Some(locked) = target().await? else {
        return Ok(());
    };
    let set_back: Result<()> = async {
        match &locked {
            _ if immune => {}
            Locked::Role { id, to } => {
                app.http
                    .update_role(gid, Id::new(*id))
                    .permissions(*to)
                    .await?;
            }
            Locked::Overwrite {
                channel,
                role,
                allow,
                deny,
            } => {
                let o = PermissionOverwrite {
                    id: Id::new(*role),
                    kind: PermissionOverwriteType::Role,
                    allow: Some(*allow),
                    deny: Some(*deny),
                };
                crate::live::put_overwrite(app, gid, Id::new(*channel), &o, None).await?;
            }
        }
        Ok(())
    }
    .await;
    drop(one);
    let (what, action) = match &locked {
        Locked::Role { id, .. } => (format!("<@&{id}>"), Action::RoleUpdate),
        Locked::Overwrite { channel, role, .. } => {
            (format!("<#{channel}> (<@&{role}>)"), Action::ChannelUpdate)
        }
    };
    let result = match (&set_back, immune) {
        (_, true) => "left as is (Owner, Extra Owner or Trusted Admin)".to_string(),
        (Ok(()), _) if unsure => {
            "set back; not counted: their permits could not be read".to_string()
        }
        (Ok(()), _) => "set back".to_string(),
        (Err(err), _) => format!("could not be set back: {}", crate::http_err::why(err)),
    };
    let alert = format!("{NO} **Changed a locked target during a lockdown**");
    let log = security_log(
        "Anti Nuke",
        "log.anti_nuke.locked_target_changed",
        &[
            ("by", &mention(actor.get())),
            ("alert", &alert),
            ("target", &what),
            ("result", &result),
        ],
    );
    if let Err(err) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
        tracing::warn!(?err, "lock change log failed");
    }
    // A rename is already counted as a Role Update by `watched`.
    if !punish || immune || unsure || watched(e) == Some(action) {
        return Ok(());
    }
    let exempt = app
        .whitelisted(gid, actor, "antinuke")
        .await
        .unwrap_or(false);
    let target = e.target_id.map(|t| t.get());
    count(app, cfg, gid, actor, action, target, &[], exempt, 1).await
}

/// Owner decision 2026-11-15: an app added by anyone but an Owner, Extra Owner or Trusted Admin is
/// removed and logged; nobody is quarantined for one add (the app-add limit still counts it).
pub(super) async fn guard_app_add(
    app: &App,
    e: &AuditLogEntry,
    actor: Id<UserMarker>,
) -> Result<()> {
    let (Some(gid), Some(bot)) = (e.guild_id, e.target_id) else {
        return Ok(());
    };
    if bot.cast() == app.me {
        return Ok(());
    }
    // Unread: removed anyway, as for any change only those levels may make.
    if app.is_immune(gid, actor).await.unwrap_or(false) {
        return Ok(());
    }
    let action = match app
        .http
        .remove_guild_member(gid, bot.cast())
        .reason("Anti-nuke: only an Owner, Extra Owner or Trusted Admin may add apps")
        .await
    {
        // Gone already: the join gate's bot filter may have kicked it first.
        Ok(_) => "removed: only an Owner, Extra Owner or Trusted Admin may add apps".to_string(),
        Err(e) if crate::http_err::gone(&e) => {
            "removed: only an Owner, Extra Owner or Trusted Admin may add apps".to_string()
        }
        Err(e) => format!("could not remove it ({e}). Remove it in Server Settings > Integrations"),
    };
    undone_log(app, gid, actor, Some(bot.cast()), "Added an app", &action).await
}

/// Removes the app behind integration `id`; see [`brim_antinuke::app_removal`].
pub(super) async fn remove_app(app: &App, gid: Id<GuildMarker>, id: u64) -> Result<()> {
    let list = app.http.guild_integrations(gid).await?.models().await?;
    let list = list.into_iter().map(|i| {
        let bot = i.application.and_then(|a| a.bot).map(|b| b.id.get());
        (i.id.get(), bot)
    });
    match brim_antinuke::app_removal(id, list) {
        brim_antinuke::AppRemoval::Gone => Ok(()),
        // Never itself: an IntegrationCreate in the attack window may be Brim coming back.
        brim_antinuke::AppRemoval::KickBot(bot) if bot == app.me.get() => Ok(()),
        brim_antinuke::AppRemoval::KickBot(bot) => {
            match app
                .http
                .remove_guild_member(gid, Id::new(bot))
                .reason(REVERT_REASON)
                .await
            {
                Err(e) if !crate::http_err::gone(&e) => Err(e.into()),
                _ => Ok(()),
            }
        }
        brim_antinuke::AppRemoval::Manual => anyhow::bail!(
            "this app has no bot user, so only a person can remove it in Server Settings > Integrations"
        ),
    }
}
