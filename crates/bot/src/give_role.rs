//! The bot's side of the one rule "may Brim give this role" (`brim_core::give_role::refusal`):
//! verification, forms, giveaways and reaction roles ask [`allowed`] at each give.
use anyhow::Result;
use brim_core::give_role::{self as rule, For, Tied, Why};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};
use twilight_model::id::{
    marker::{GuildMarker, RoleMarker},
    Id,
};

use crate::{app::App, hierarchy::GuildInfo};

/// The roles of `list` Brim may give now for `user`, the ones it may not with why, and the server
/// as the check read it. Role permissions are read as before a lock stripped them.
pub(crate) async fn allowed(
    app: &App,
    gid: Id<GuildMarker>,
    list: &[Id<RoleMarker>],
    user: For,
) -> Result<(
    Vec<Id<RoleMarker>>,
    Vec<(Id<RoleMarker>, Why)>,
    Arc<GuildInfo>,
)> {
    let info = crate::lockdown::unlocked_info(app, gid).await?;
    if list.is_empty() {
        return Ok((vec![], vec![], info));
    }
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    // The parsed roles already fall back to the main roles.
    let own: Vec<i64> = v.roles.iter().map(|r| r.get() as i64).collect();
    let mut listed: Vec<(i64, Why)> = rule::verification_roles(v.enabled, &own, &[])
        .into_iter()
        .map(|r| (r, Why::Verification))
        .collect();
    let warned = cfg.panic.warned_roles.iter().copied().chain(
        cfg.joinraid
            .as_ref()
            .map(crate::joingate::warned_roles)
            .unwrap_or_default(),
    );
    listed.extend(
        cfg.antinuke
            .quarantine_role
            .into_iter()
            .chain(warned)
            .map(|r| (r.get() as i64, Why::Quarantine)),
    );
    let tied = Tied::with(&app.pool, gid.get() as i64, listed).await?;
    let danger = overwrite_danger(app, gid).await?;
    let (mut ok, mut no) = (vec![], vec![]);
    for r in list {
        let facts = info.role_perms.get(r).map(|p| rule::Facts {
            managed: info.managed.contains(r),
            rank: info.roles.get(r).copied().unwrap_or(0),
            perms: *p,
            channel: danger.contains(&r.get()),
        });
        match rule::refusal(
            gid.get(),
            r.get(),
            facts.as_ref(),
            info.bot_top,
            &tied,
            brim_antinuke::DANGEROUS_PERMS,
            user,
        ) {
            None => ok.push(*r),
            Some(why) => {
                tracing::warn!(
                    guild = gid.get(),
                    role = r.get(),
                    ?user,
                    ?why,
                    "role not given"
                );
                no.push((*r, why))
            }
        }
    }
    Ok((ok, no, info))
}

/// Roles that a channel overwrite gives a dangerous permission (Manage Channel, Mention Everyone,
/// ...), judged on the overwrites as before a lock (a lock takes Mention Everyone off and gives it
/// back at the unlock). Read at most once a minute for each server, and never kept while a lock
/// is on. A failed read uses the last set read, so a busy Discord does not stop verification.
async fn overwrite_danger(app: &App, gid: Id<GuildMarker>) -> Result<HashSet<u64>> {
    type Seen = (Instant, HashSet<u64>);
    static SEEN: LazyLock<Mutex<HashMap<u64, Seen>>> = LazyLock::new(Default::default);
    let locked = !crate::lockdown::active_locks(app, gid.get())
        .await?
        .is_empty();
    if let Some((at, set)) = SEEN.lock().unwrap().get(&gid.get()) {
        if !locked && at.elapsed() < Duration::from_secs(60) {
            return Ok(set.clone());
        }
    }
    let read = async {
        let mut channels = app.http.guild_channels(gid).await?.models().await?;
        crate::lockdown::unlocked_channels(app, gid, &mut channels).await?;
        anyhow::Ok(channels)
    };
    let channels = match read.await {
        Ok(c) => c,
        Err(e) => {
            let last = SEEN.lock().unwrap().get(&gid.get()).map(|s| s.1.clone());
            return match last {
                Some(set) => {
                    tracing::warn!(
                        ?e,
                        guild = gid.get(),
                        "channel read failed, using the last one"
                    );
                    Ok(set)
                }
                None => Err(e),
            };
        }
    };
    let mut set = HashSet::new();
    for c in channels {
        for o in c.permission_overwrites.iter().flatten() {
            if o.kind
                == twilight_model::channel::permission_overwrite::PermissionOverwriteType::Role
                && o.allow.bits() & rule::CHANNEL_DANGER != 0
            {
                set.insert(o.id.get());
            }
        }
    }
    let mut seen = SEEN.lock().unwrap();
    // One entry per server that gave a role lately; old ones go first.
    if seen.len() > 10_000 {
        seen.retain(|_, (at, _)| at.elapsed() < Duration::from_secs(60));
    }
    // Kept also while locked, but only as the fallback of a failed read (see above).
    seen.insert(gid.get(), (Instant::now(), set.clone()));
    Ok(set)
}
