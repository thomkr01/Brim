//! Webhook rules: the whitelist check for webhook messages and the cleanup after a heat trigger.
use anyhow::Result;
use brim_antinuke::{webhook_whitelisted, webhooks_to_delete, Webhook};
use brim_logging::{Log, LogKind};
use std::collections::{hash_map::Entry, HashMap};
use twilight_model::id::{
    marker::{GuildMarker, WebhookMarker},
    Id,
};

use crate::{
    app::{now_secs, App},
    events::send_log,
};

/// Who made a webhook (user id and bot flag; none for an integration), read at most once a minute.
static HOOK_OWNERS: std::sync::Mutex<Option<HashMap<u64, (std::time::Instant, Maker)>>> =
    std::sync::Mutex::new(None);

type Maker = Option<(Id<twilight_model::id::marker::UserMarker>, bool)>;

fn hook_owner_kept(hook: Id<WebhookMarker>) -> Option<Maker> {
    let all = HOOK_OWNERS.lock().unwrap_or_else(|e| e.into_inner());
    let (at, o) = all.as_ref()?.get(&hook.get())?;
    (at.elapsed() < std::time::Duration::from_secs(60)).then_some(*o)
}

fn hook_owner_keep(hook: Id<WebhookMarker>, owner: Maker) {
    let mut all = HOOK_OWNERS.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_with(HashMap::new);
    if all.len() >= 5_000 {
        all.retain(|_, (at, _)| at.elapsed() < std::time::Duration::from_secs(60));
    }
    all.insert(hook.get(), (std::time::Instant::now(), owner));
}

/// A webhook is exempt if its owner is whitelisted (bot-made hooks only, user hooks have
/// an exposed token) or it is listed itself; when the webhook cannot be fetched only the list counts.
pub(crate) async fn webhook_exempt(
    app: &App,
    gid: Id<GuildMarker>,
    hook: Id<WebhookMarker>,
    listed: bool,
) -> bool {
    if listed {
        return true;
    }
    // A webhook's maker never changes, so one read serves the next tripped messages for a minute.
    let owner: Maker = match hook_owner_kept(hook) {
        Some(m) => m,
        None => match async { anyhow::Ok(app.http.webhook(hook).await?.model().await?) }.await {
            Ok(h) => {
                let m = h.user.map(|u| (u.id, u.bot));
                hook_owner_keep(hook, m);
                m
            }
            Err(_) => None,
        },
    };
    let cached = match owner {
        // Exempt from spam heat by the Automod Immunity permit, never by a Discord flag.
        Some((owner, bot)) => app
            .whitelisted(gid, owner, "automod")
            .await
            .ok()
            .map(|wl| (wl, !bot)),
        _ => None,
    };
    webhook_whitelisted(cached, listed)
}

/// Deletes webhooks made in the last 10 minutes unless their owner holds Automod Immunity (by
/// permit, never by a Discord flag such as verified bot).
pub(crate) async fn delete_new_webhooks(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    let mut hooks = vec![];
    let mut immune: HashMap<u64, bool> = HashMap::new();
    for h in app.http.guild_webhooks(gid).await?.models().await? {
        // Hooks without an owner (integrations, channel follows) count as owner 0, never immune.
        let owner = h.user.as_ref().map(|u| u.id);
        if let Some(owner) = owner {
            if let Entry::Vacant(e) = immune.entry(owner.get()) {
                // An unread level counts as not exempt: the cleanup goes on (contain first).
                e.insert(
                    app.whitelisted(gid, owner, "automod")
                        .await
                        .unwrap_or(false),
                );
            }
        }
        // Snowflake timestamp: ms since the Discord epoch in the top bits.
        let created_at = ((h.id.get() >> 22) + 1_420_070_400_000) / 1000;
        hooks.push(Webhook {
            id: h.id.get(),
            owner: owner.map_or(0, |o| o.get()),
            created_at: created_at as i64,
        });
    }
    let cfg = app.cfg(gid.get()).await?;
    // The Message Builder's own webhooks: their token never leaves Brim, so they cannot spam.
    // Unread: the cleanup still runs, protection comes first.
    let ours = crate::msghooks::ours(app, gid).await.unwrap_or_else(|e| {
        tracing::warn!(
            ?e,
            "webhook cleanup: reading Message Builder webhooks failed"
        );
        vec![]
    });
    let doomed = webhooks_to_delete(
        &hooks,
        now_secs() - 600,
        |o| immune.get(&o).copied().unwrap_or(false),
        |id| ours.contains(&id) || cfg.whitelist.spam.webhooks.iter().any(|w| w.get() == id),
    );
    let mut deleted = 0;
    for id in &doomed {
        let r = app.http.delete_webhook(Id::new(*id)).await;
        deleted += usize::from(crate::http_err::best_effort(r, "delete spam webhook").is_some());
    }
    // Every message of a flood lands here; only the one that deleted hooks is logged.
    if deleted == 0 {
        return Ok(());
    }
    let log = deleted_log(deleted);
    send_log(app, gid.get(), LogKind::AutoMod, log).await
}

/// The automod log after webhook spam: how many hooks Brim deleted.
pub(crate) fn deleted_log(count: usize) -> Log {
    brim_logging::overlay::security_log(
        "Webhooks Deleted",
        "log.auto_mod.webhooks_deleted",
        &[("count", &format!("`{count}`"))],
    )
}
