//! The quarantine overwrite on channels (`misc.enforce_quarantine_perms`). Setting a server up is
//! the dashboard's job (Auto Setup and the setup wizard); the old `t!setup run` was removed
//! (owner decision 2026-11-16).
use anyhow::Result;
use twilight_model::{
    channel::Channel,
    guild::Permissions,
    http::permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
    id::{
        marker::{ChannelMarker, GuildMarker},
        Id,
    },
};

use twilight_http::request::AuditLogReason;

use crate::app::App;

use brim_core::sections::{verification_shape, QuarantineSpots, QCHAN_SLOWMODE};

/// `misc.enforce_quarantine_perms`: puts the quarantine role's overwrite back on a channel that
/// lacks it, by the one rule `QuarantineSpots`: the verification channel gets the shape the join
/// quarantine can read, the quarantine channel its plain text shape (read only while Brim protects)
/// and its slowmode, every other channel the full deny. `made`: the channel is new or a restore
/// remade it. With the switch off the server sets the overwrites by hand, but a channel made while
/// Brim protects (a raid, panic, a nuke) still gets the deny.
pub async fn enforce_quarantine(app: &App, c: &Channel, made: bool) -> Result<()> {
    let Some(gid) = c.guild_id else {
        return Ok(());
    };
    // A restore or recreate runs: it puts every overwrite back once at its end (O16), so each of its
    // channel events would only cost a call.
    if crate::backup::rewriting(gid) {
        return Ok(());
    }
    let cfg = app.cfg(gid.get()).await?;
    let Some(role) = cfg.antinuke.quarantine_role else {
        return Ok(());
    };
    let open = cfg.antinuke.quarantine_channel == Some(c.id);
    let protecting = match cfg.misc.enforce_quarantine_perms && !open {
        true => false,
        false => crate::protecting::now_or_doubt(app, gid).await.is_some(),
    };
    if !cfg.misc.enforce_quarantine_perms && !(made && protecting) {
        return Ok(());
    }
    let own = c
        .permission_overwrites
        .iter()
        .flatten()
        .rfind(|o| o.id == role.cast())
        .map(|o| (o.allow.bits(), o.deny.bits()));
    let shaped = own.is_some_and(|(a, d)| verification_shape(a, d));
    let verification = cfg.verification.channel == Some(c.id)
        || (shaped && new_verification_channel(app, gid, c.id).await?);
    let spots = QuarantineSpots {
        verification: verification.then_some(c.id.get()),
        open: cfg.antinuke.quarantine_channel.map(|c| c.get()),
    };
    // Out of a lock the quarantine channel sends again: its read only shape is put back.
    let (allow, deny) = spots.shape(c.id.get(), protecting);
    let fits = own.is_some_and(|(a, d)| match open && !verification && !protecting {
        true => a == allow && d & deny == deny,
        false => spots.fits(c.id.get(), a, d),
    });
    if !fits {
        let o = PermissionOverwrite {
            id: role.cast(),
            kind: PermissionOverwriteType::Role,
            allow: Some(Permissions::from_bits_truncate(allow)),
            deny: Some(Permissions::from_bits_truncate(deny)),
        };
        app.http
            .update_channel_permission(c.id, &o)
            .reason("Sanitizing the channel: quarantine permissions were missing")
            .await?;
    }
    if open && !verification && c.rate_limit_per_user.unwrap_or(0) < QCHAN_SLOWMODE {
        app.http
            .update_channel(c.id)
            .rate_limit_per_user(QCHAN_SLOWMODE)
            .reason("The quarantine channel keeps its slowmode")
            .await?;
    }
    Ok(())
}

/// A channel with the verification shape that is being set up as the verification channel: the
/// bot saves the one it made under `CHANNEL_LOCK` (its ChannelCreate can come in first), and the
/// dashboard's Setup Channel saves after making it, so while verification is on and no live
/// channel is saved, the shape marks it. Auto Setup saves at its end, so while it runs verification
/// may still be off.
async fn new_verification_channel(
    app: &App,
    gid: Id<GuildMarker>,
    c: Id<ChannelMarker>,
) -> Result<bool> {
    let _made = crate::verify::CHANNEL_LOCK.lock().await;
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    Ok(match v.channel {
        Some(saved) if saved == c => true,
        _ if !v.enabled => {
            sqlx::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM auto_setup_runs WHERE guild_id = $1
                   AND state IN ('running', 'waiting') AND updated_at > now() - interval '15 minutes')",
            )
            .bind(gid.get() as i64)
            .fetch_one(&app.pool)
            .await?
        }
        None => true,
        // A saved channel deleted in Discord counts as none.
        Some(saved) => match app.http.channel(saved).await {
            Ok(_) => false,
            Err(e) => crate::http_err::gone(&e),
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    use brim_core::sections::QUARANTINE_DENY;

    #[test]
    fn quarantine_denies_access_invites_and_threads() {
        let p = Permissions::VIEW_CHANNEL
            | Permissions::SEND_MESSAGES
            | Permissions::ADD_REACTIONS
            | Permissions::CONNECT
            | Permissions::CREATE_INVITE
            | Permissions::SEND_MESSAGES_IN_THREADS
            | Permissions::CREATE_PUBLIC_THREADS
            | Permissions::CREATE_PRIVATE_THREADS;
        assert_eq!(p.bits(), QUARANTINE_DENY);
        // A sanitized channel blocks at least invites, viewing, sending and every thread kind.
        let must = Permissions::CREATE_INVITE
            | Permissions::VIEW_CHANNEL
            | Permissions::SEND_MESSAGES
            | Permissions::CREATE_PUBLIC_THREADS
            | Permissions::CREATE_PRIVATE_THREADS
            | Permissions::SEND_MESSAGES_IN_THREADS;
        assert!(Permissions::from_bits_truncate(QUARANTINE_DENY).contains(must));
    }
}
