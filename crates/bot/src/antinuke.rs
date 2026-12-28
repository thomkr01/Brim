//! Audit-log driven anti-nuke: count watched actions per executor, quarantine and revert on a breach,
//! and enforce the quarantine hold.

mod contain;
mod enforce;
mod guards;
mod hold;
mod permit_roles;
mod quarantine;
mod rank;
mod report;
mod revert;

pub(crate) use contain::{bot_contain_op, contain, contain_by_staff, Applied, Contained};
pub(crate) use enforce::{enforce_on_saved, enforce_permits, enforce_sweep, ENFORCE_SWEEP};
pub(crate) use guards::guard_lock;
pub(crate) use hold::held_staff;
pub(crate) use permit_roles::permit_fight_stopped;
pub(crate) use quarantine::{
    forget_saved_role, is_bot, quarantine_actor, quarantine_as, quarantine_kind, quarantined,
    requarantine_rejoin, role_list, role_move, role_saved, Kind, Rejoin, ROLE_MOVE,
};
pub(crate) use rank::{role_moved, seed_rank};
pub(crate) use report::{capped, report_log, NUKE_GAP};
pub(crate) use revert::{
    apply_inverse, nuke_running, reban_ok, resume_nuke, revert_actor, revert_breach, run_inverse,
    NukeRuns, RevertSummary,
};
#[cfg(test)]
pub(crate) use {contain::hide_channels, revert::revert_and_report};

use crate::{
    app::{now_secs, App, GuildCfg},
    backup,
    events::send_log,
};
use anyhow::Result;
use brim_antinuke::{Action, Inverse, Verdict};
use brim_automod::heat::{Breakdown, HeatCfg, HEAT_DECAY};
use brim_logging::{embed::NO, overlay::security_log, LogKind};
use guards::{guard_app_add, guard_perms, guard_rank};
use hold::{hold, hold_overwrite};
use permit_roles::{guard_permit_removal, guard_permit_roles};
use revert::quarantine_and_revert;
use serde_json::json;
use std::{
    collections::HashMap,
    time::{Duration, Instant},
};
use twilight_model::{
    guild::audit_log::{AuditLogChange, AuditLogChangeKey, AuditLogEntry, AuditLogEventType as A},
    id::{
        marker::{GuildMarker, UserMarker},
        Id,
    },
};

fn watched(e: &AuditLogEntry) -> Option<Action> {
    let changed = |f: fn(&AuditLogChange) -> bool| e.changes.iter().any(f);
    Some(match e.action_type {
        A::ChannelCreate => Action::ChannelCreate,
        A::ChannelDelete => Action::ChannelDelete,
        A::RoleCreate => Action::RoleCreate,
        A::RoleDelete => Action::RoleDelete,
        A::MemberBanAdd => Action::Ban,
        A::MemberKick => Action::Kick,
        A::WebhookCreate => Action::WebhookCreate,
        A::WebhookDelete => Action::WebhookDelete,
        A::MemberPrune => Action::Prune,
        A::BotAdd => Action::BotAdd,
        A::MemberUpdate
            if changed(|c| {
                matches!(
                    c,
                    AuditLogChange::CommunicationDisabledUntil { new: Some(_), .. }
                )
            }) =>
        {
            Action::Timeout
        }
        A::MemberRoleUpdate if changed(|c| matches!(c, AuditLogChange::RoleRemoved { .. })) => {
            Action::RoleRemove
        }
        A::ChannelUpdate => Action::ChannelUpdate,
        A::ThreadDelete => Action::ThreadDelete,
        A::RoleUpdate if changed(|c| matches!(c, AuditLogChange::Name { .. })) => {
            Action::RoleUpdate
        }
        A::EmojiDelete => Action::EmojiDelete,
        A::StickerDelete => Action::StickerDelete,
        A::AutoModerationRuleDelete => Action::AutoModRuleDelete,
        A::AutoModerationRuleUpdate => Action::AutoModRuleUpdate,
        A::MemberBanRemove => Action::Unban,
        A::IntegrationCreate => Action::IntegrationCreate,
        A::IntegrationDelete => Action::IntegrationDelete,
        A::EmojiCreate => Action::EmojiCreate,
        A::StickerCreate => Action::StickerCreate,
        A::GuildScheduledEventCreate => Action::ScheduledEventCreate,
        // Counted on the nearest existing card, so no new limit is needed. Neither comes back:
        // an invite gets a new code, and Discord keeps no copy of an event.
        A::InviteDelete => Action::ChannelUpdate,
        A::GuildScheduledEventDelete => Action::ScheduledEventCreate,
        A::GuildUpdate
            if changed(|c| {
                matches!(
                    c,
                    AuditLogChange::Name { .. } | AuditLogChange::IconHash { .. }
                )
            }) =>
        {
            Action::GuildUpdate
        }
        // SOUNDBOARD_SOUND_DELETE: twilight 0.18 has no variant. Matched by number, so a later
        // twilight that names it keeps matching.
        t if u16::from(t) == 132 => Action::SoundboardDelete,
        _ => return None,
    })
}

/// What undoes the entry. A server update that changed both name and icon gives two.
fn inverse(action: Action, e: &AuditLogEntry) -> Vec<Inverse> {
    if action == Action::GuildUpdate {
        return e
            .changes
            .iter()
            .filter_map(|c| match c {
                AuditLogChange::Name {
                    old: Some(name),
                    new,
                } => Some(Inverse::GuildName {
                    name: name.clone(),
                    from: new.clone(),
                }),
                AuditLogChange::IconHash { old, new } => Some(Inverse::GuildIcon {
                    hash: old.map(|h| h.to_string()),
                    from: Some(new.map(|h| h.to_string())),
                }),
                _ => None,
            })
            .collect();
    }
    let Some(id) = e.target_id.map(|t| t.get()) else {
        return vec![];
    };
    if matches!(
        e.action_type,
        A::InviteDelete | A::GuildScheduledEventDelete
    ) {
        return vec![];
    }
    match action {
        // A rename only; other channel changes are not undone.
        Action::RoleUpdate | Action::ChannelUpdate => {
            return e
                .changes
                .iter()
                .filter_map(|c| match c {
                    AuditLogChange::Name {
                        old: Some(name),
                        new: Some(from),
                    } => Some(Inverse::Rename {
                        id,
                        role: action == Action::RoleUpdate,
                        name: name.clone(),
                        from: from.clone(),
                    }),
                    _ => None,
                })
                .collect();
        }
        Action::Timeout => {
            return e
                .changes
                .iter()
                .filter_map(|c| match c {
                    AuditLogChange::CommunicationDisabledUntil { new: Some(t), .. } => {
                        Some(Inverse::EndTimeout {
                            user: id,
                            until: t.as_secs(),
                        })
                    }
                    _ => None,
                })
                .collect();
        }
        _ => {}
    }
    if action == Action::RoleRemove {
        let roles: Vec<u64> = e
            .changes
            .iter()
            .filter_map(|c| match c {
                AuditLogChange::RoleRemoved { new, .. } => Some(new),
                _ => None,
            })
            .flatten()
            .map(|r| r.id.get())
            .collect();
        return vec![Inverse::AddRoles { user: id, roles }];
    }
    vec![match action {
        Action::ChannelCreate => Inverse::DeleteChannel { id },
        Action::RoleCreate => Inverse::DeleteRole { id },
        Action::WebhookCreate => Inverse::DeleteWebhook { id },
        Action::Ban => Inverse::Unban { user: id },
        Action::Unban => Inverse::Ban {
            user: id,
            until: None,
        },
        Action::Kick => Inverse::Reinvite { user: id },
        Action::IntegrationCreate => Inverse::DeleteIntegration { id },
        Action::EmojiCreate => Inverse::DeleteEmoji { id },
        Action::StickerCreate => Inverse::DeleteSticker { id },
        Action::ScheduledEventCreate => Inverse::DeleteScheduledEvent { id },
        _ => return vec![],
    }]
}

/// A live audit entry: counted now, whatever the host clock says of its snowflake.
pub async fn on_audit(app: &App, e: &AuditLogEntry) -> Result<()> {
    on_audit_as(app, e, false).await
}

/// An entry the catch-up read after a gap: counted at its own time.
pub(crate) async fn on_replayed(app: &App, e: &AuditLogEntry) -> Result<()> {
    on_audit_as(app, e, true).await
}

/// A replayed entry anti-nuke watches that is past the hour window: logged, not counted.
pub(crate) fn too_old(e: &AuditLogEntry) -> bool {
    watched(e).is_some() && replay_age(e.id.get(), true) >= HOUR
}

const HOUR: Duration = Duration::from_secs(3600);

async fn on_audit_as(app: &App, e: &AuditLogEntry, replayed: bool) -> Result<()> {
    let (Some(gid), Some(actor)) = (e.guild_id, e.user_id) else {
        return Ok(());
    };
    if actor == app.me {
        return Ok(());
    }
    // A read error must not skip the guards and the count: the entry is marked handled after.
    let (cfg, cfg_err) = match app.cfg_or_last(gid.get()).await {
        Ok(c) => (c, None),
        Err((c, e)) => (c, Some(e)),
    };
    // Owner decision 2026-11-13 22:49 and 23:35: with anti-nuke off the guards below still undo what
    // only permits may do (Discord rights give no power), but nobody is punished or counted.
    let punish = cfg.antinuke.enabled;
    // Each check runs whatever an earlier one returned: an error in one (a REST or DB hiccup)
    // must not skip the lock set-back or the count, which would work as "exempt" (D79).
    // The first error is returned at the end.
    let mut failed = Ok(());
    let mut keep = |r: Result<()>| {
        if let (Err(e), true) = (r, failed.is_ok()) {
            failed = Err(e);
        }
    };
    if matches!(
        e.action_type,
        A::MemberRoleUpdate
            | A::RoleUpdate
            | A::ChannelOverwriteCreate
            | A::ChannelOverwriteUpdate
            | A::GuildUpdate
    ) {
        // Runs with Quarantine Hold off too: it then only keeps unverified joiners held.
        if e.action_type == A::MemberRoleUpdate {
            keep(hold(app, e, actor, punish).await);
        }
        // A role rename still counts below.
        keep(guard_perms(app, &cfg, e, actor, punish).await);
        if e.action_type == A::MemberRoleUpdate {
            keep(guard_permit_roles(app, e, actor, punish).await);
            keep(guard_permit_removal(app, e, actor).await);
        }
    }
    if matches!(
        e.action_type,
        A::ChannelOverwriteCreate | A::ChannelOverwriteUpdate | A::ChannelOverwriteDelete
    ) {
        keep(hold_overwrite(app, e, actor, punish).await);
    }
    if matches!(
        e.action_type,
        A::RoleUpdate | A::ChannelOverwriteUpdate | A::ChannelOverwriteDelete
    ) {
        keep(guard_lock(app, &cfg, e, actor, punish).await);
    }
    match e.action_type {
        A::MemberUpdate | A::MemberKick | A::MemberBanAdd if cfg.antinuke.quarantine_hold => {
            keep(hold(app, e, actor, punish).await)
        }
        A::RoleCreate | A::BotAdd | A::ChannelCreate => {
            keep(guard_perms(app, &cfg, e, actor, punish).await)
        }
        _ => {}
    }
    // A replay past 5 minutes: the bot may have been added again since by someone who may.
    if e.action_type == A::BotAdd && replay_age(e.id.get(), replayed) < Duration::from_secs(300) {
        keep(guard_app_add(app, e, actor).await);
    }
    // A replayed entry past 5 minutes: the victim may have rejoined or been unbanned since.
    if (matches!(e.action_type, A::MemberKick | A::MemberBanAdd)
        || matches!(watched(e), Some(Action::Timeout)))
        && replay_age(e.id.get(), replayed) < Duration::from_secs(300)
    {
        keep(guard_rank(app, &cfg, e, actor, punish).await);
    }
    // Edit in Discord: the starter's channel makes and edits are saved uncounted (deletes count).
    // Noted also with anti-nuke off: Save and Discard work on the list.
    let spare = edit_in_discord(app, gid, actor, e).await;
    if let Some(err) = cfg_err {
        // The defaults have anti-nuke off: the action is saved uncounted, so `/revert` and the
        // Revert Center can still undo it.
        log_uncounted(app, gid, actor, e, replayed).await;
        return failed.and(Err(err.context("the settings could not be read")));
    }
    if !punish {
        return failed;
    }
    let counted = count_audit(app, &cfg, gid, actor, e, replayed, spare).await;
    counted.and(failed)
}

/// A watched action seen while the server's settings could not be read: saved with `counted`
/// 0 (nobody is punished on unknown settings), and staff told at most once in 10 minutes.
async fn log_uncounted(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    e: &AuditLogEntry,
    replayed: bool,
) {
    let Some(action) = watched(e) else {
        return;
    };
    let ago = replay_age(e.id.get(), replayed);
    save_uncounted(app, gid, actor, action, e, ago).await;
    if !first_in(("cfg_unread", gid.get(), 0), Some(Duration::from_secs(600))) {
        return;
    }
    let alert = format!("{NO} **This server's settings could not be read**");
    let log = security_log(
        "Anti Nuke",
        "log.anti_nuke.settings_unread",
        &[("alert", &alert)],
    );
    if let Err(e) = send_log(app, gid.get(), LogKind::AntiNuke, log).await {
        tracing::warn!(?e, "settings failure log failed");
    }
}

/// Saves an entry with `counted` 0: `/revert` and the Revert Center can undo it.
async fn save_uncounted(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    action: Action,
    e: &AuditLogEntry,
    ago: Duration,
) {
    let target = e.target_id.map(|t| t.get());
    let inv = inverse(action, e);
    let id = Some(e.id.get());
    save_actions(app, gid, actor, action, target, &inv, (0, ago), id).await;
}

/// Edit in Discord: whether this channel entry is one the mode lets through uncounted
/// (`crate::discord_edit::spared`, which also notes the starter's channel in the mode's list).
async fn edit_in_discord(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    e: &AuditLogEntry,
) -> bool {
    use brim_core::discord_edit::Act;
    let act = match e.action_type {
        A::ChannelCreate => Act::Make,
        // Only the name and the place: a topic, slowmode or NSFW change still counts on a channel
        // the starter did not make. The parent has no key of its own (`Other`).
        A::ChannelUpdate => Act::Edit {
            moves_only: e.changes.iter().all(|c| {
                matches!(
                    c.key(),
                    None | Some(AuditLogChangeKey::Name | AuditLogChangeKey::Position)
                )
            }),
        },
        A::ChannelDelete
        | A::ChannelOverwriteCreate
        | A::ChannelOverwriteUpdate
        | A::ChannelOverwriteDelete => Act::Other,
        _ => return false,
    };
    let Some(channel) = e.target_id.map(|t| t.get()) else {
        return false;
    };
    // The entry's own time, from its id: an entry read after downtime is judged at its time.
    let at_ms = ((e.id.get() >> 22) + 1_420_070_400_000) as i64;
    crate::discord_edit::spared(app, gid, actor, channel, at_ms, act).await
}

/// The counting half of `on_audit`: voice, then the watched cards. `spare`: an Edit in Discord
/// entry, saved with `counted` 0 so `/revert` and the Revert Center can still undo it.
async fn count_audit(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    e: &AuditLogEntry,
    replayed: bool,
    spare: bool,
) -> Result<()> {
    if matches!(e.action_type, A::MemberDisconnect | A::MemberMove) {
        return crate::voice_nuke::note(app, cfg, gid, e, replayed).await;
    }
    let Some(action) = watched(e) else {
        return Ok(());
    };
    if cfg.antinuke.limit(action).is_none() {
        return Ok(());
    }
    // An entry read after downtime counts at its own time; past the hour window it cannot trip,
    // but is still logged (counted 0) for /revert and the Revert Center.
    let ago = replay_age(e.id.get(), replayed);
    if spare {
        save_uncounted(app, gid, actor, action, e, ago).await;
        return Ok(());
    }
    // Ticket bots open and close channels all day; the gateway event names the category first.
    // Only a bot is exempt, and not for a channel just moved in: a nuker moves channels into the
    // category and deletes them. Panic's Whitelisted Categories are panic-only.
    let tickets = &cfg.antinuke.ticket_categories;
    if let (Action::ChannelCreate | Action::ChannelDelete, Some(t)) = (action, e.target_id) {
        if tickets.is_empty() {
            app.channel_parents.lock().unwrap().remove(&t.get());
        } else if (if ago.is_zero() {
            parent_of(app, t.get()).await
        } else {
            replayed_parent(app, gid, t.get()).await
        })
        .is_some_and(|p| tickets.iter().any(|c| c.get() == p))
            && !app.moved_in(t.get(), tickets)
            && is_bot(app, actor).await
        {
            return Ok(());
        }
    }
    // A webhook on the webhook whitelist is exempt whatever its creator may do. A failed lookup
    // counts the action, so a Discord error cannot hide a nuke.
    let listed = app.whitelisted(gid, actor, action.whitelist_flag()).await;
    let exempt = listed.unwrap_or_else(|e| {
        tracing::warn!(?e, "whitelist lookup failed, counting the action");
        false
    }) || (action == Action::WebhookCreate
        && e.target_id.is_some_and(|t| {
            cfg.whitelist
                .spam
                .webhooks
                .iter()
                .any(|w| w.get() == t.get())
        }));
    let inv = inverse(action, e);
    if let (true, Some(t), Action::ChannelCreate | Action::RoleCreate) =
        (exempt, e.target_id, action)
    {
        backup::track_created(app, gid, action, t.get(), actor).await?;
    }
    count_at(
        app,
        cfg,
        gid,
        actor,
        action,
        e.target_id.map(|t| t.get()),
        &inv,
        exempt,
        1,
        ago,
        Some(e.id.get()),
    )
    .await
}

/// The `action_log` rows of one action: one per inverse (a name and icon change are two),
/// `counted` on the first only, which puts the window back after a restart (`seed_windows`).
#[allow(clippy::too_many_arguments)]
async fn save_actions(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    action: Action,
    target: Option<u64>,
    inv: &[Inverse],
    (counted, ago): (i32, Duration),
    audit: Option<u64>,
) {
    let rows: Vec<Option<&Inverse>> = if inv.is_empty() {
        vec![None]
    } else {
        inv.iter().map(Some).collect()
    };
    for (k, i) in rows.into_iter().enumerate() {
        let logged = sqlx::query("INSERT INTO action_log (guild_id, actor_id, action, target_id, inverse, counted, created_at, audit_id) VALUES ($1,$2,$3,$4,$5,$6, now() - make_interval(secs => $7), $8)")
            .bind(gid.get() as i64)
            .bind(actor.get() as i64)
            .bind(format!("{action:?}"))
            .bind(target.map(|t| t as i64))
            .bind(i.map(|i| json!(i)))
            .bind(if k == 0 { counted } else { 0 })
            .bind(ago.as_secs_f64())
            .bind(audit.map(|a| a as i64))
            .execute(&app.pool)
            .await;
        // A slow database must not let the action go uncounted: only its revert row (and its
        // count after a restart) is lost.
        if let Err(e) = logged {
            tracing::warn!(?e, %gid, %actor, ?action, "saving an anti-nuke action failed");
        }
    }
}

/// How long ago a replayed audit entry was made, by its snowflake. A live one is zero:
/// a host clock that runs fast must never make live entries look old.
pub(crate) fn replay_age(id: u64, replayed: bool) -> Duration {
    let ms = crate::automod::now_ms() - crate::voice_nuke::created_ms(id);
    if replayed {
        Duration::from_millis(ms.max(0) as u64)
    } else {
        Duration::ZERO
    }
}

/// The category of a channel made or deleted while the bot was down: no gateway event noted it.
/// A channel that still exists says so itself; a deleted one is looked up in the latest backup.
/// Not found (a ticket made and closed in the gap) counts the action.
async fn replayed_parent(app: &App, gid: Id<GuildMarker>, channel: u64) -> Option<u64> {
    if let Ok(r) = app.http.channel(Id::new(channel)).await {
        if let Ok(c) = r.model().await {
            return c.parent_id.map(|p| p.get());
        }
    }
    let image = backup::latest(app, gid).await.ok().flatten()?;
    image.channels.into_iter().find(|c| c.id == channel)?.parent
}

/// Logs, heats and counts `n` actions of one audit entry, and contains the actor at the limit.
/// The voice path counts how much a merged entry grew (`voice_nuke`).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn count(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    action: Action,
    target: Option<u64>,
    inv: &[Inverse],
    exempt: bool,
    n: u32,
) -> Result<()> {
    count_at(
        app,
        cfg,
        gid,
        actor,
        action,
        target,
        inv,
        exempt,
        n,
        Duration::ZERO,
        None,
    )
    .await
}

/// As `count`, for actions made `ago` (an audit entry read after downtime): logged and
/// windowed at their own time, and no heat, which would have decayed by now.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn count_at(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    action: Action,
    target: Option<u64>,
    inv: &[Inverse],
    exempt: bool,
    n: u32,
    ago: Duration,
    audit: Option<u64>,
) -> Result<()> {
    let Some((_, heat)) = cfg.antinuke.limit(action) else {
        return Ok(());
    };
    let mut hot = false;
    if !exempt {
        let counted = if ago < HOUR { n as i32 } else { 0 };
        save_actions(app, gid, actor, action, target, inv, (counted, ago), audit).await;
        hot = heat > 0
            && ago.is_zero()
            && cfg.panic.heat_algorithm
            && add_heat(
                app,
                gid,
                actor,
                heat.saturating_mul(n),
                cfg.panic.heat_decay,
            );
        // A failed whitelist lookup counts the action, but an immune actor must not start
        // heat panic; an unread level still counts.
        if hot && matches!(app.is_immune(gid, actor).await, Ok(true)) {
            hot = false;
        }
        if hot {
            crate::panic::note_heat(app, gid, actor).await;
        }
    }
    let verdict = {
        let mut an = app.antinuke.lock().unwrap();
        an.limits = cfg.antinuke.watched();
        an.on_actions_at(
            gid.get(),
            actor.get(),
            action,
            exempt,
            Instant::now(),
            ago,
            n,
        )
    };
    if let Some(why) = breach(&verdict, hot, action) {
        quarantine_and_revert(app, gid, actor, &why).await?;
    }
    Ok(())
}

/// Why the actor is contained: a reached limit, or 100% anti-nuke heat spread over several
/// cards that each stayed under their limit.
fn breach(verdict: &Verdict, hot: bool, action: Action) -> Option<String> {
    match verdict {
        Verdict::Quarantine(c) => Some(format!(
            "{action:?} limit reached ({}/min, {}/hour){}",
            c.minute,
            c.hour,
            if action.cannot_undo() {
                "; cannot be undone in Discord"
            } else {
                ""
            }
        )),
        _ if hot => Some("anti-nuke heat reached 100%".into()),
        _ => None,
    }
}

/// Startup: the anti-nuke windows, permit command limits, the panic counts and heat panic from
/// before a restart (N3, B6), read from `action_log`, `command_uses`, `panic_hits` and
/// `heat_panic`. Runs before the gateway.
pub(crate) async fn seed_windows(app: &App) -> Result<()> {
    type Row = (i64, i64, String, i32, f64);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT guild_id, actor_id, action, counted, EXTRACT(EPOCH FROM now() - created_at)::float8
         FROM action_log WHERE created_at > now() - interval '1 hour' AND counted > 0
         ORDER BY created_at, id",
    )
    .fetch_all(&app.pool)
    .await?;
    let now = Instant::now();
    {
        let mut an = app.antinuke.lock().unwrap();
        // Only rows `count` wrote name an action; cases and the bot's own rows do not parse.
        for (g, a, action, n, ago) in rows {
            if let Ok(action) = serde_json::from_value::<Action>(json!(action)) {
                let ago = Duration::from_secs_f64(ago.max(0.0));
                an.seed((g as u64, a as u64, action), ago, n as u32, now);
            }
        }
    }
    // Rows from before 4005 have no guild: skipped, as the server they count in is unknown.
    let uses: Vec<(i64, i64, String, f64)> = sqlx::query_as(
        "SELECT guild_id, actor_id, action, EXTRACT(EPOCH FROM now() - at)::float8 FROM command_uses
         WHERE at > now() - interval '1 hour' AND guild_id IS NOT NULL ORDER BY at",
    )
    .fetch_all(&app.pool)
    .await?;
    {
        let mut rl = app.rate_limiter.lock().unwrap();
        for (guild, actor, action, ago) in uses {
            if let Some(at) = now.checked_sub(Duration::from_secs_f64(ago.max(0.0))) {
                rl.seed(guild, actor, &action, at);
            }
        }
    }
    // The accounts that count towards panic mode (B6), each at its own time.
    let hits: Vec<(i64, i64, bool, f64)> = sqlx::query_as(
        "SELECT guild_id, user_id, heat, EXTRACT(EPOCH FROM now() - at)::float8 FROM panic_hits
         WHERE at > now() - interval '1 day' ORDER BY at",
    )
    .fetch_all(&app.pool)
    .await?;
    for (g, u, heat, ago) in hits {
        let tracker = if heat { &app.panic_heat } else { &app.panic };
        if let Some(at) = now.checked_sub(Duration::from_secs_f64(ago.max(0.0))) {
            tracker.lock().unwrap().seed(g as u64, u as u64, at);
        }
    }
    let heat: Vec<(i64, Vec<i64>, i64)> =
        sqlx::query_as("SELECT guild_id, raiders, until FROM heat_panic WHERE until > $1")
            .bind(now_secs())
            .fetch_all(&app.pool)
            .await?;
    let mut m = app.heat_raiders.lock().unwrap();
    for (g, raiders, until) in heat {
        m.insert(
            g as u64,
            (raiders.into_iter().map(|r| r as u64).collect(), until),
        );
    }
    Ok(())
}

/// The category of a created or deleted channel, as its gateway event noted it. Both events run
/// as their own tasks, so the audit entry can come first: a miss waits up to 0.5 s for the other.
async fn parent_of(app: &App, channel: u64) -> Option<u64> {
    for _ in 0..5 {
        if let Some(p) = app.channel_parents.lock().unwrap().remove(&channel) {
            return p;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    None
}

/// Adds a staff action's heat %; true when the member just reached 100.
fn add_heat(app: &App, gid: Id<GuildMarker>, actor: Id<UserMarker>, heat: u32, decay: f64) -> bool {
    let cfg = HeatCfg {
        decay_per_sec: decay.clamp(HEAT_DECAY.0, HEAT_DECAY.1),
        ..Default::default()
    };
    let b = Breakdown {
        parts: vec![("nuke", f64::from(heat))],
    };
    let mut map = app.nuke_heat.lock().unwrap();
    let now = now_secs() * 1000;
    if map.len() > 10_000 {
        map.retain(|_, s| s.decayed(now, &cfg) >= 1.0); // under 1% heat is spent
        if map.len() > 10_000 {
            crate::caps::drop_biggest(&mut map, |k| k.0);
        }
    }
    let s = map.entry((gid.get(), actor.get())).or_default();
    let hot = s.apply(&b, now, &cfg);
    if hot {
        s.value = 0.0;
    }
    hot
}

/// True the first time `key` comes up, then again only once `every` has passed (never with None).
fn first_in(key: (&'static str, u64, u64), every: Option<Duration>) -> bool {
    type Seen = std::sync::Mutex<HashMap<(&'static str, u64, u64), Instant>>;
    static SEEN: std::sync::LazyLock<Seen> = std::sync::LazyLock::new(Default::default);
    let mut seen = SEEN.lock().unwrap_or_else(|p| p.into_inner());
    let now = Instant::now();
    // shortcut: past the cap, keys older than an hour go (a once-only log may repeat), fine
    // while no window is longer than an hour.
    if seen.len() > 10_000 {
        seen.retain(|_, at| now.duration_since(*at) < HOUR);
    }
    match seen.get(&key) {
        Some(at) if every.is_none_or(|e| now.duration_since(*at) < e) => false,
        _ => {
            seen.insert(key, now);
            true
        }
    }
}

#[cfg(test)]
mod tests;
