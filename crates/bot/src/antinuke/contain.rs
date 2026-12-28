//! What stops an actor: the quarantine, a hidden member overwrite, or a bot kicked and its role emptied.
use super::{
    quarantine::{quarantine_as, Kind},
    report::capped,
};
use crate::{app::App, events::send_log, live::Of};
use anyhow::Result;
use brim_antinuke::Inverse;
use brim_logging::{
    embed::{user as mention, NO},
    overlay::security_log,
    LogKind,
};
use serde_json::json;
use std::future::Future;
use twilight_http::request::AuditLogReason;
use twilight_model::{
    guild::Permissions,
    http::permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
    id::{
        marker::{GuildMarker, RoleMarker, UserMarker},
        Id,
    },
};

/// Undoes a containment the bot made (its quarantine, a nuking bot's cleared role): never run by
/// a revert of the bot's actions, here or in the dashboard.
pub(crate) fn bot_contain_op(op: &Inverse) -> bool {
    matches!(op, Inverse::Unquarantine { .. } | Inverse::RolePerms { .. })
}

/// How a nuker was dealt with, for the report and the nuke case.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Applied {
    /// Auto quarantine is off.
    Off,
    /// The quarantine failed; the reason in words.
    Failed(&'static str),
    Quarantined,
    /// A bot that could not be quarantined.
    Kicked,
}

/// What [`contain`] did; `bot_role` is set for a bot with its own managed role: true when that
/// role's permissions were cleared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Contained {
    pub applied: Applied,
    pub bot_role: Option<bool>,
}

impl Contained {
    /// Quarantined or kicked: the nuker can do no more.
    pub(super) fn stopped(&self) -> bool {
        matches!(self.applied, Applied::Quarantined | Applied::Kicked)
    }
}

const BOT_ROLE_REASON: &str = "Anti-nuke: this bot nuked the server";

/// Quarantines a nuker. A bot first loses its managed role's permissions (the role cannot be
/// taken off it) and is kicked only when that or the quarantine fails.
pub(crate) async fn contain(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    reason: Option<&str>,
    kind: Kind,
) -> Result<Contained> {
    contain_with(app, gid, actor, reason, kind, (true, true)).await
}

/// [`contain`] for a staff member's quarantine command: a bot that cannot be contained is kicked
/// only when `may_kick` (the staff member has the kick permit); else the quarantine fails.
pub(crate) async fn contain_by_staff(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    may_kick: bool,
) -> Result<Contained> {
    contain_with(app, gid, user, None, Kind::Real, (true, may_kick)).await
}

/// [`contain`]; `hide` false leaves [`hide_channels`] to the caller, so a nuke's revert does not
/// wait for one overwrite write per channel (`revert_and_report` hides after the revert).
pub(super) async fn contain_with(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    reason: Option<&str>,
    kind: Kind,
    (hide, may_kick): (bool, bool),
) -> Result<Contained> {
    let member = app.http.guild_member(gid, actor).await?.model().await?;
    if !member.user.bot {
        quarantine_as(app, gid, actor, reason, kind).await?;
        if hide {
            hide_channels_best_effort(app, gid, actor, &member.roles, kind).await;
        }
        return Ok(Contained {
            applied: Applied::Quarantined,
            bot_role: None,
        });
    }
    let role = bot_role(app, gid, actor).await;
    let found = role.as_ref().ok().copied().flatten();
    let done = contain_bot(
        role,
        |(id, _)| async move {
            app.http
                .update_role(gid, id)
                .permissions(Permissions::empty())
                .reason(BOT_ROLE_REASON)
                .await
                .map(drop)
                .map_err(Into::into)
        },
        || quarantine_as(app, gid, actor, reason, kind),
        || async move {
            anyhow::ensure!(
                may_kick,
                "the bot could not be quarantined, and kicking it needs the kick permit"
            );
            app.http
                .remove_guild_member(gid, actor)
                .reason(BOT_ROLE_REASON)
                .await
                .map(drop)
                .map_err(Into::into)
        },
    )
    .await?;
    if hide && done.applied == Applied::Quarantined {
        hide_channels_best_effort(app, gid, actor, &member.roles, kind).await;
    }
    // Logged only once the bot stays: a kick deletes its managed role, leaving nothing to restore.
    if let (Applied::Quarantined, Some(true), Some((id, perms))) =
        (done.applied, done.bot_role, found)
    {
        // The bot is already contained; a missing revert row must not report it as free.
        if let Err(e) = record_bot_role(app, gid, id, perms).await {
            tracing::warn!(?e, "logging the cleared bot role failed");
        }
    }
    Ok(done)
}

/// D14, kept apart from [`contain`]'s role steps: a real quarantine also takes the channel access
/// the member has through their own overwrites or a managed role's (booster, bot role), which the
/// quarantine role cannot override. A failure is only logged: the member is already quarantined.
pub(super) async fn hide_channels_best_effort(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    roles: &[Id<RoleMarker>],
    kind: Kind,
) {
    if matches!(kind, Kind::Join | Kind::Deadline | Kind::Again(true)) {
        return;
    }
    if let Err(e) = hide_channels(app, gid, user, roles).await {
        tracing::warn!(?e, "taking a quarantined member's channel access failed");
        let alert = format!("{NO} **Could not take all channel access from a quarantined member**");
        let log = security_log(
            "Anti Nuke",
            "log.anti_nuke.channel_access_not_taken",
            &[
                ("member", &mention(user.get())),
                ("alert", &alert),
                ("error", &format!("{e:#}")),
            ],
        );
        if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
            tracing::warn!(?e, "channel access failure log failed");
        }
    }
}

pub(crate) async fn hide_channels(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    roles: &[Id<RoleMarker>],
) -> Result<()> {
    let info = app.guild_info(gid).await?;
    let managed: Vec<u64> = roles
        .iter()
        .filter(|r| info.managed.contains(r))
        .map(|r| r.get())
        .collect();
    let mut failed = vec![];
    for c in crate::live::channels(app, gid, &[]).await? {
        let ows = c.permission_overwrites.unwrap_or_default();
        let Some((bits, own)) = channel_grant(&ows, user.get(), &managed) else {
            continue;
        };
        // One refused channel (deleted mid-nuke, hidden from the bot) must not leave the rest (M2).
        if let Err(e) = deny_member(app, gid, user, c.id, bits, own).await {
            tracing::warn!(
                ?e,
                channel = c.id.get(),
                "hiding a channel from a quarantined member failed"
            );
            failed.push(format!("<#{}>", c.id));
        }
    }
    if failed.is_empty() {
        return Ok(());
    }
    anyhow::bail!(
        "{} channels could not be hidden: {}",
        failed.len(),
        capped(failed.into_iter()).join(", ")
    )
}

/// Puts a member overwrite denying `bits` (and allowing nothing) over a quarantined member in
/// `channel`, after saving their own overwrite `own` for unquarantine. The first save wins: a
/// later call sees the deny an earlier one put there.
pub(super) async fn deny_member(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    channel: Id<twilight_model::id::marker::ChannelMarker>,
    bits: Permissions,
    own: Option<(Permissions, Permissions)>,
) -> Result<()> {
    let saved = sqlx::query(
        "INSERT INTO quarantine_overwrites (guild_id, user_id, channel_id, had, allow, deny)
         VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT DO NOTHING",
    )
    .bind(gid.get() as i64)
    .bind(user.get() as i64)
    .bind(channel.get() as i64)
    .bind(own.is_some())
    .bind(own.map_or(0, |o| o.0.bits()) as i64)
    .bind(own.map_or(0, |o| o.1.bits()) as i64)
    .execute(&app.pool)
    .await;
    // Containment comes first: the deny goes on even when the save failed.
    let o = PermissionOverwrite {
        id: user.cast(),
        kind: PermissionOverwriteType::Member,
        allow: Some(Permissions::empty()),
        deny: Some(own.map_or(Permissions::empty(), |o| o.1) | bits),
    };
    let put = crate::live::put_overwrite(app, gid, channel, &o, None).await;
    if let Err(e) = &saved {
        tracing::warn!(
            ?e,
            channel = channel.get(),
            "saving a quarantined member's overwrite failed"
        );
        let had = match own {
            Some((allow, deny)) => format!(
                "Their own overwrite here was allow `{allow:?}`, deny `{deny:?}`. Set it back by hand on release."
            ),
            None => "They had no own overwrite here. Delete the bot's deny for them by hand on release.".into(),
        };
        let alert = format!("{NO} **A quarantined member's channel overwrite was not saved**");
        let log = security_log(
            "Anti Nuke",
            "log.anti_nuke.overwrite_not_saved",
            &[
                ("member", &mention(user.get())),
                ("alert", &alert),
                ("channel", &format!("<#{channel}>")),
                (
                    "effect",
                    &format!("It will not come back on release. {had}"),
                ),
            ],
        );
        if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
            tracing::warn!(?e, "overwrite save failure log failed");
        }
    }
    put?;
    Ok(())
}

/// What a channel grants `user` through their own overwrite or one of `managed` roles' (None:
/// nothing), and their own overwrite's (allow, deny).
pub(super) fn channel_grant(
    ows: &[twilight_model::channel::permission_overwrite::PermissionOverwrite],
    user: u64,
    managed: &[u64],
) -> Option<(Permissions, Option<(Permissions, Permissions)>)> {
    use twilight_model::channel::permission_overwrite::PermissionOverwriteType as K;
    let own = ows
        .iter()
        .find(|o| o.kind == K::Member && o.id.get() == user)
        .map(|o| (o.allow, o.deny));
    let bits = ows
        .iter()
        .filter(|o| o.kind == K::Role && managed.contains(&o.id.get()))
        .fold(own.map_or(Permissions::empty(), |o| o.0), |b, o| {
            b | o.allow
        });
    (!bits.is_empty()).then_some((bits, own))
}

/// Puts back the channel overwrites [`hide_channels`] replaced, on unquarantine. A failed one is
/// kept for the next release.
pub(super) async fn unhide_channels(app: &App, gid: Id<GuildMarker>, user: u64) -> Result<()> {
    let rows: Vec<(i64, bool, i64, i64)> = sqlx::query_as(
        "SELECT channel_id, had, allow, deny FROM quarantine_overwrites WHERE guild_id = $1 AND user_id = $2",
    )
    .bind(gid.get() as i64)
    .bind(user as i64)
    .fetch_all(&app.pool)
    .await?;
    for (channel, had, allow, deny) in rows {
        let ch = Id::new(channel as u64);
        let put = if had {
            let o = PermissionOverwrite {
                id: Id::new(user),
                kind: PermissionOverwriteType::Member,
                allow: Some(Permissions::from_bits_retain(allow as u64)),
                deny: Some(Permissions::from_bits_retain(deny as u64)),
            };
            crate::live::put_overwrite(app, gid, ch, &o, None).await
        } else {
            crate::live::drop_overwrite(app, gid, ch, Of::Member(Id::new(user)), None).await
        };
        if let Err(e) = put.map_err(anyhow::Error::from) {
            if !crate::http_err::gone_any(&e) {
                tracing::warn!(
                    ?e,
                    channel,
                    "restoring a quarantined member's overwrite failed"
                );
                continue;
            }
        }
        sqlx::query(
            "DELETE FROM quarantine_overwrites WHERE guild_id = $1 AND user_id = $2 AND channel_id = $3",
        )
        .bind(gid.get() as i64)
        .bind(user as i64)
        .bind(channel)
        .execute(&app.pool)
        .await?;
    }
    Ok(())
}

/// A bot loses its managed role's permissions, then is quarantined. A failed step, or a failed
/// lookup of its role, ends in a kick.
pub(super) async fn contain_bot<R, C, Q, K>(
    role: Result<Option<R>>,
    clear: impl FnOnce(R) -> C,
    quarantine: impl FnOnce() -> Q,
    kick: impl FnOnce() -> K,
) -> Result<Contained>
where
    C: Future<Output = Result<()>>,
    Q: Future<Output = Result<()>>,
    K: Future<Output = Result<()>>,
{
    let mut bot_role = None;
    let steps: Result<()> = async {
        if let Some(r) = role? {
            bot_role = Some(false);
            clear(r).await?;
            bot_role = Some(true);
        }
        quarantine().await
    }
    .await;
    let applied = match steps {
        Ok(()) => Applied::Quarantined,
        Err(e) => {
            tracing::warn!(?e, "containing a bot failed, kicking it");
            kick().await?;
            Applied::Kicked
        }
    };
    Ok(Contained { applied, bot_role })
}

/// The bot's own managed role (Discord tags it with the bot's id) and its permissions.
pub(super) async fn bot_role(
    app: &App,
    gid: Id<GuildMarker>,
    bot: Id<UserMarker>,
) -> Result<Option<(Id<RoleMarker>, u64)>> {
    let roles = app.http.roles(gid).await?.models().await?;
    Ok(roles
        .into_iter()
        .find(|r| r.tags.as_ref().and_then(|t| t.bot_id) == Some(bot))
        .map(|r| (r.id, r.permissions.bits())))
}

/// Logs the bot role's old permissions, so the revert center can put them back.
async fn record_bot_role(
    app: &App,
    gid: Id<GuildMarker>,
    role: Id<RoleMarker>,
    perms: u64,
) -> Result<()> {
    sqlx::query("INSERT INTO action_log (guild_id, actor_id, action, target_id, inverse) VALUES ($1,$2,$3,$4,$5)")
        .bind(gid.get() as i64)
        .bind(app.me.get() as i64)
        .bind("bot_role_cleared")
        .bind(role.get() as i64)
        .bind(json!(Inverse::RolePerms { id: role.get(), perms }))
        .execute(&app.pool)
        .await?;
    Ok(())
}
