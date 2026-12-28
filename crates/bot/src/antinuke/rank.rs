//! The watch on roles that rank above Brim.
use super::report::capped;
use crate::{app::App, events::send_log};
use brim_logging::{embed::NO, overlay::security_log, LogKind};
use std::{collections::HashMap, time::Duration};
use twilight_model::id::{
    marker::{GuildMarker, RoleMarker},
    Id,
};

/// Per server: the roles ranked above Brim's top role when last seen, and whether a check waits.
type Above = HashMap<u64, (Option<Vec<u64>>, bool)>;
pub(super) static ABOVE: std::sync::LazyLock<std::sync::Mutex<Above>> =
    std::sync::LazyLock::new(Default::default);

/// The roles ranked above Brim's top role, highest first.
fn above_bot(info: &crate::hierarchy::GuildInfo) -> Vec<u64> {
    above(&info.roles, info.bot_top)
}

fn above(roles: &HashMap<Id<RoleMarker>, i64>, top: i64) -> Vec<u64> {
    let mut up: Vec<_> = roles
        .iter()
        .filter(|(_, p)| **p > top)
        .map(|(r, p)| (*p, r.get()))
        .collect();
    up.sort_unstable_by(|a, b| b.cmp(a));
    up.into_iter().map(|(_, r)| r).collect()
}

/// The roles that rank above Brim now and did not before; empty when nothing was known before.
pub(super) fn newly_above(before: Option<&[u64]>, now: &[u64]) -> Vec<u64> {
    before.map_or_else(Vec::new, |b| {
        now.iter().filter(|r| !b.contains(r)).copied().collect()
    })
}

/// The roles above Brim when the server comes in (start or reconnect), so the first move after a
/// restart is compared with something. `me`: Brim's own roles, when the payload holds them.
pub fn seed_rank(
    gid: Id<GuildMarker>,
    roles: &[twilight_model::guild::Role],
    me: Option<&[Id<RoleMarker>]>,
) {
    let Some(me) = me else { return };
    let all = crate::hierarchy::ranked(gid, roles.to_vec());
    let ranks: HashMap<_, _> = all.iter().map(|r| (r.id, r.position)).collect();
    let top = crate::hierarchy::top_position(&ranks, me);
    let now = above(&ranks, top);
    ABOVE.lock().unwrap().entry(gid.get()).or_default().0 = Some(now);
}

/// A role moved. Keep what ranked above Brim before (`was`); 5 seconds after the
/// first move of a burst (the later ones wait for that check), staff and the owner learn of each
/// role that now ranks above Brim, because Brim can no longer protect, take or give it.
pub(crate) fn role_moved(
    app: &std::sync::Arc<App>,
    gid: Id<GuildMarker>,
    was: Option<std::sync::Arc<crate::hierarchy::GuildInfo>>,
) {
    let cached = was.map(|i| above_bot(&i));
    {
        let mut above = ABOVE.lock().unwrap();
        let e = above.entry(gid.get()).or_default();
        if e.0.is_none() {
            e.0 = cached;
        }
        if std::mem::replace(&mut e.1, true) {
            return;
        }
    }
    let app = app.clone();
    crate::events::spawn_waited(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        ABOVE.lock().unwrap().entry(gid.get()).or_default().1 = false;
        let now = match app.guild_info(gid).await {
            Ok(i) => above_bot(&i),
            Err(e) => return tracing::warn!(?e, "role rank check failed"),
        };
        let new = {
            let mut above = ABOVE.lock().unwrap();
            let e = above.entry(gid.get()).or_default();
            let before = e.0.replace(now.clone());
            newly_above(before.as_deref(), &now)
        };
        if new.is_empty() {
            return;
        }
        let roles = capped(new.iter().map(|r| format!("<@&{r}>"))).join(", ");
        let alert = format!("{NO} **Roles now rank above Brim**");
        let log = security_log(
            "Anti Nuke",
            "log.anti_nuke.bot_role_lowered",
            &[("alert", &alert), ("roles", &roles)],
        );
        if let Err(e) = send_log(&app, gid.get(), LogKind::AntiNuke, log).await {
            tracing::warn!(?e, "role rank log failed");
        }
        let name = crate::reply::md(&crate::verify::guild_name(&app, gid).await);
        let what = format!("**{name}**: {roles} now rank above Brim's role. Brim cannot protect, take or give these roles. Move Brim's role back to the top.");
        crate::reply::dm_owner(&app, gid, "dm.security", &what).await;
    });
}
