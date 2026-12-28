//! Bot-side actions for Discord's native AutoMod rules, with mention scopes.
use anyhow::Result;
use brim_automod::{
    discord_api::{self, BotAction},
    join::Action,
    lockdown::kind_from,
};
use brim_core::cases::{self, NewCase};
use brim_core::{permits::Level, sections::FilterAction};
use brim_logging::{embed::ORANGE, Log, LogKind};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use twilight_model::{
    gateway::payload::incoming::AutoModerationActionExecution,
    guild::{
        audit_log::{AuditLogEntry, AuditLogEventType},
        auto_moderation::{AutoModerationActionType, AutoModerationRule},
    },
    id::{
        marker::{GuildMarker, UserMarker},
        Id,
    },
};

use crate::{
    app::{now_secs, App, GuildCfg},
    automod::{filter_log, tell, warn_actions, Told},
    commands::timeout,
    events::send_log,
    reports,
};

/// Recent hits of rules with a mention scope, by (guild, rule, member or 0 for the server).
type ScopeHits = std::sync::Mutex<HashMap<(u64, u64, u64), Vec<i64>>>;
static MENTION_HITS: std::sync::LazyLock<ScopeHits> = std::sync::LazyLock::new(Default::default);

/// Forgets the counted hits of a server.
pub(crate) fn forget_hits(guild: u64) {
    MENTION_HITS.lock().unwrap().retain(|k, _| k.0 != guild);
}

/// Whether the rule was last created or edited by someone without a permit (see [`on_rule_audit`]).
async fn untrusted(app: &App, gid: Id<GuildMarker>, rule: u64) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM automod_rule_untrusted
                        WHERE guild_id = $1 AND rule_id = $2 AND NOT trusted)",
    )
    .bind(gid.get() as i64)
    .bind(rule as i64)
    .fetch_one(&app.pool)
    .await?)
}

/// Per (guild, rule): when Discord last sent a rule create or update, and whether its audit entry
/// was handled since. The gateway event and the audit entry come in their own tasks, so hits in
/// between are held: the rule may have just been changed by someone without a permit.
static CHANGED: std::sync::LazyLock<std::sync::Mutex<HashMap<(u64, u64), i64>>> =
    std::sync::LazyLock::new(Default::default);
/// How long a changed rule's hits wait for its audit entry.
const HOLD_MS: i64 = 30_000;

/// The gateway's rule create or update: hits wait for its audit entry (at most [`HOLD_MS`]).
pub(crate) fn rule_changed(guild: u64, rule: u64) {
    let mut m = CHANGED.lock().unwrap();
    let now = crate::automod::now_ms();
    m.retain(|_, t| now - *t < HOLD_MS);
    m.insert((guild, rule), now);
}

fn seen_audit(guild: u64, rule: u64) {
    CHANGED.lock().unwrap().remove(&(guild, rule));
}

fn held(guild: u64, rule: u64) -> bool {
    CHANGED
        .lock()
        .unwrap()
        .get(&(guild, rule))
        .is_some_and(|t| crate::automod::now_ms() - t < HOLD_MS)
}

/// Latest fingerprint of each rule by (guild, rule), from gateway events and fetches.
static RULES: std::sync::LazyLock<std::sync::Mutex<HashMap<(u64, u64), String>>> =
    std::sync::LazyLock::new(Default::default);
/// Guilds whose rules were fetched since start.
static FILLED: std::sync::LazyLock<std::sync::Mutex<HashSet<u64>>> =
    std::sync::LazyLock::new(Default::default);
/// (guild, rule, fingerprint) already logged as not approved.
static NOT_APPROVED: std::sync::LazyLock<std::sync::Mutex<HashSet<(u64, u64, String)>>> =
    std::sync::LazyLock::new(Default::default);
/// One fetch at a time, so the first-start approval runs once per guild.
static FILL: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn remember(guild: u64, rule: &Value) -> Option<String> {
    let id = rule["id"].as_str()?.parse().ok()?;
    let fp = discord_api::rule_fingerprint(rule);
    RULES.lock().unwrap().insert((guild, id), fp.clone());
    Some(fp)
}

/// The gateway's rule create or update: its state as Discord holds it now.
pub(crate) fn rule_seen(rule: &AutoModerationRule) {
    if let Ok(v) = serde_json::to_value(rule) {
        remember(rule.guild_id.get(), &v);
    }
}

pub(crate) async fn rule_deleted(app: &App, rule: &AutoModerationRule) -> Result<()> {
    let (g, r) = (rule.guild_id.get(), rule.id.get());
    RULES.lock().unwrap().remove(&(g, r));
    sqlx::query("DELETE FROM automod_rule_approved WHERE guild_id = $1 AND rule_id = $2")
        .bind(g as i64)
        .bind(r as i64)
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// The rule's current fingerprint: from memory, or fetched with all the guild's rules when
/// missing. `None` when Discord has no such rule.
async fn current(app: &App, gid: Id<GuildMarker>, rule: u64) -> Result<Option<String>> {
    let g = gid.get();
    let get = || {
        FILLED
            .lock()
            .unwrap()
            .contains(&g)
            .then(|| RULES.lock().unwrap().get(&(g, rule)).cloned())?
    };
    if let Some(fp) = get() {
        return Ok(Some(fp));
    }
    let _one = FILL.lock().await;
    if let Some(fp) = get() {
        return Ok(Some(fp));
    }
    fill(app, gid).await?;
    Ok(get())
}

/// Fetches the guild's rules into [`RULES`]. The caller holds [`FILL`].
async fn fill(app: &App, gid: Id<GuildMarker>) -> Result<Vec<Value>> {
    let rules = app.http.auto_moderation_rules(gid).await?.models().await?;
    let rules: Vec<Value> = rules
        .iter()
        .map(serde_json::to_value)
        .collect::<Result<_, _>>()?;
    for r in &rules {
        remember(gid.get(), r);
    }
    FILLED.lock().unwrap().insert(gid.get());
    Ok(rules)
}

/// GuildCreate: a new session may have missed rule events, so the guild's rules are read again at
/// the next hit. While the first-start approval is still to do, it runs now, not at a hit.
pub(crate) async fn on_guild_create(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    let g = gid.get();
    let _one = FILL.lock().await;
    FILLED.lock().unwrap().remove(&g);
    RULES.lock().unwrap().retain(|k, _| k.0 != g);
    let done: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM automod_rule_approved WHERE guild_id = $1 AND rule_id = 0)",
    )
    .bind(g as i64)
    .fetch_one(&app.pool)
    .await?;
    if done {
        return Ok(());
    }
    let rules = fill(app, gid).await?;
    first_start(app, gid, &rules).await
}

/// Owner decision 2026-11-13 23:33 "Godkjenn dem en gang ved start": rules that exist at the first fetch
/// after the update to permit-checked rules are approved once, unless an audit entry showed a
/// change without a permit. The row with rule id 0 marks the guild as done. A guild that adds the
/// bot later, or comes back after the purge deleted its marker, gets its rules approved once at
/// that GuildCreate too (owner decision 11-14).
async fn first_start(app: &App, gid: Id<GuildMarker>, rules: &[Value]) -> Result<()> {
    let g = gid.get() as i64;
    for r in rules {
        let Some(id) = r["id"].as_str().and_then(|i| i.parse::<i64>().ok()) else {
            continue;
        };
        let added = sqlx::query(
            "INSERT INTO automod_rule_approved (guild_id, rule_id, fingerprint, approved_by)
             SELECT $1, $2, $3, 0
             WHERE NOT EXISTS (SELECT 1 FROM automod_rule_untrusted
                               WHERE guild_id = $1 AND rule_id = $2 AND NOT trusted)
             ON CONFLICT (guild_id, rule_id) DO NOTHING",
        )
        .bind(g)
        .bind(id)
        .bind(discord_api::rule_fingerprint(r))
        .execute(&app.pool)
        .await?
        .rows_affected()
            == 1;
        if added {
            let rule = format!("{} (`{id}`)", r["name"].as_str().unwrap_or_default());
            let log = Log::new("Discord AutoMod Rule Approved", ORANGE)
                .line("Rule", &rule)
                .line(
                    "Why",
                    "Approved at the update to permit-checked rules. Brim acts on its hits while it stays as it is now",
                )
                .var("rule", &rule);
            // A log failure must not keep the guild from its done marker.
            if let Err(e) = send_log(app, gid.get(), LogKind::AutoMod, log).await {
                tracing::warn!(?e, %gid, "AutoMod rule approval log failed");
            }
        }
    }
    sqlx::query(
        "INSERT INTO automod_rule_approved (guild_id, rule_id, fingerprint, approved_by)
         VALUES ($1, 0, '', 0) ON CONFLICT DO NOTHING",
    )
    .bind(g)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// Whether the rule is now as a trusted person approved it. A failed fetch counts as not.
async fn approved(app: &App, gid: Id<GuildMarker>, rule: u64) -> Result<bool> {
    let fp = match current(app, gid, rule).await {
        Ok(Some(fp)) => fp,
        Ok(None) => return Ok(false),
        Err(err) => {
            tracing::warn!(?err, "fetching the Discord AutoMod rules failed");
            return Ok(false);
        }
    };
    let ok: Option<String> = sqlx::query_scalar(
        "SELECT fingerprint FROM automod_rule_approved WHERE guild_id = $1 AND rule_id = $2",
    )
    .bind(gid.get() as i64)
    .bind(rule as i64)
    .fetch_optional(&app.pool)
    .await?;
    if ok.as_deref() == Some(fp.as_str()) {
        return Ok(true);
    }
    let first = {
        let mut m = NOT_APPROVED.lock().unwrap();
        if m.len() > 10_000 {
            m.clear();
        }
        m.insert((gid.get(), rule, fp))
    };
    if first {
        let log = not_approved_log(rule);
        if let Err(e) = send_log(app, gid.get(), LogKind::AutoMod, log).await {
            tracing::warn!(?e, %gid, "AutoMod rule not approved log failed");
        }
    }
    Ok(false)
}

pub(crate) fn not_approved_log(rule: u64) -> Log {
    Log::new("Discord AutoMod Rule Not Approved", ORANGE)
        .line("Rule", &format!("`{rule}`"))
        .line(
            "Action",
            "Brim takes no action on this rule's hits: it is not as a person with a permit approved it. An Owner, Extra Owner, Trusted Admin or a permit with dashboard edit must save it in the dashboard or change it in Discord",
        )
        .var("rule", &format!("`{rule}`"))
}

/// Who may change what a native rule triggers: Owner, EO, TA or a dashboard-edit permit, the same
/// people who set its Brim actions.
fn trusted(level: &Level) -> bool {
    level.immune() || level.has("dashboard_edit")
}

/// A rule created or edited by someone who is not [`trusted`] triggers no Brim action until a
/// trusted edit (owner decision 2026-11-13 22:49: Discord's Manage Server gives no more power than a
/// member has). Runs once per audit entry, live or replayed, with anti-nuke on or off; the newest
/// entry per rule wins, so a late older one cannot clear a newer verdict.
pub(crate) async fn on_rule_audit(app: &App, e: &AuditLogEntry) -> Result<()> {
    use AuditLogEventType as A;
    let (Some(gid), Some(actor), Some(rule)) = (e.guild_id, e.user_id, e.target_id) else {
        return Ok(());
    };
    let (g, r) = (gid.get() as i64, rule.get() as i64);
    match e.action_type {
        A::AutoModerationRuleDelete => {
            sqlx::query("DELETE FROM automod_rule_untrusted WHERE guild_id = $1 AND rule_id = $2")
                .bind(g)
                .bind(r)
                .execute(&app.pool)
                .await?;
        }
        A::AutoModerationRuleCreate | A::AutoModerationRuleUpdate => {
            if actor == app.me {
                // The bot's keyword sync rewrites only part of a rule, and a dashboard edit is
                // trusted by the dashboard itself, so the bot's own entry keeps the verdict.
                sqlx::query(
                    "INSERT INTO automod_rule_untrusted (guild_id, rule_id, audit_id, actor, trusted)
                     VALUES ($1, $2, $3, $4, true)
                     ON CONFLICT (guild_id, rule_id) DO UPDATE
                       SET audit_id = greatest(automod_rule_untrusted.audit_id, $3)",
                )
                .bind(g)
                .bind(r)
                .bind(e.id.get() as i64)
                .bind(actor.get() as i64)
                .execute(&app.pool)
                .await?;
                seen_audit(gid.get(), rule.get());
                return Ok(());
            }
            // A failed lookup counts as untrusted: a trusted edit clears it later.
            let ok = match app.guild_info(gid).await {
                Ok(info) => match app.level(gid, info.owner, actor).await {
                    Ok(level) => trusted(&level),
                    Err(err) => {
                        tracing::warn!(?err, "permit lookup for an AutoMod rule edit failed");
                        false
                    }
                },
                Err(err) => {
                    tracing::warn!(?err, "owner lookup for an AutoMod rule edit failed");
                    false
                }
            };
            let won = sqlx::query(
                "INSERT INTO automod_rule_untrusted (guild_id, rule_id, audit_id, actor, trusted)
                 VALUES ($1, $2, $3, $4, $5)
                 ON CONFLICT (guild_id, rule_id) DO UPDATE
                   SET audit_id = $3, actor = $4, trusted = $5, at = now()
                   WHERE automod_rule_untrusted.audit_id < $3",
            )
            .bind(g)
            .bind(r)
            .bind(e.id.get() as i64)
            .bind(actor.get() as i64)
            .bind(ok)
            .execute(&app.pool)
            .await?
            .rows_affected()
                == 1;
            // Approved before `seen_audit`, so the hold covers the fetch.
            if won && ok && !changed_after(gid.get(), rule.get(), e.id.get()) {
                approve_fetched(app, gid, rule.get(), actor.get()).await?;
            }
            seen_audit(gid.get(), rule.get());
            if won && !ok {
                let log = no_permit_log(actor.get(), rule.get());
                send_log(app, gid.get(), LogKind::AutoMod, log).await?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub(crate) fn no_permit_log(actor: u64, rule: u64) -> Log {
    Log::new("Discord AutoMod Rule Changed Without A Permit", ORANGE)
        .user("Responsible", actor)
        .line("Rule", &format!("`{rule}`"))
        .line(
            "Action",
            "Brim takes no action on this rule's hits until an Owner, Extra Owner, Trusted Admin or a permit with dashboard edit changes it",
        )
        .var("by", &brim_logging::embed::user(actor))
        .var("rule", &format!("`{rule}`"))
}

/// A gateway rule update this long after an entry's time is a later change. The entry's own
/// update comes sooner; the margin covers gateway delay and clock skew.
const LATER_MS: i64 = 5_000;

/// Whether a gateway update of the rule came after audit entry `entry` (its snowflake time). The
/// fetched state is then that later change's, left for its own entry.
fn changed_after(guild: u64, rule: u64, entry: u64) -> bool {
    let at = ((entry >> 22) + 1_420_070_400_000) as i64;
    CHANGED
        .lock()
        .unwrap()
        .get(&(guild, rule))
        .is_some_and(|t| *t > at + LATER_MS)
}

/// Approves the rule as Discord holds it now. A failed fetch leaves it unapproved and is logged.
async fn approve_fetched(app: &App, gid: Id<GuildMarker>, rule: u64, actor: u64) -> Result<()> {
    let fetched = async {
        let now = app
            .http
            .auto_moderation_rule(gid, Id::new(rule))
            .await?
            .model()
            .await?;
        anyhow::Ok(serde_json::to_value(&now)?)
    };
    match fetched.await {
        Ok(now) => {
            remember(gid.get(), &now);
            discord_api::approve_rule(&app.pool, gid.get() as i64, &now, actor as i64).await?;
        }
        Err(err) => {
            tracing::warn!(?err, "fetching a changed Discord AutoMod rule failed");
            let log = not_read_log(actor, rule);
            if let Err(e) = send_log(app, gid.get(), LogKind::AutoMod, log).await {
                tracing::warn!(?e, %gid, "AutoMod rule fetch failure log failed");
            }
        }
    }
    Ok(())
}

/// Bot-side actions for a native rule; the rule's block-message event fires once per hit.
pub async fn on_native_hit(app: &App, e: &AutoModerationActionExecution) -> Result<()> {
    if e.action.kind != AutoModerationActionType::BlockMessage {
        return Ok(());
    }
    let gid = e.guild_id;
    let cfg = app.cfg(gid.get()).await?;
    let Some(actions) = cfg.discord_automod.actions.get(&e.rule_id.to_string()) else {
        return Ok(());
    };
    if held(gid.get(), e.rule_id.get())
        || untrusted(app, gid, e.rule_id.get()).await?
        || !approved(app, gid, e.rule_id.get()).await?
    {
        return Ok(());
    }
    crate::automod::note_test_mode(app, gid, cfg.automod.test_mode);
    // Before counting: a whitelisted member's hits must not fill a scope for the next member.
    if app.whitelisted(gid, e.user_id, "automod").await? {
        return Ok(());
    }
    if let Some(sc) = cfg.discord_automod.scopes.get(&e.rule_id.to_string()) {
        // Server scope counts everyone together, user scope each member apart.
        let who = if sc.scope == "server" {
            0
        } else {
            e.user_id.get()
        };
        let key = (gid.get(), e.rule_id.get(), who);
        let tripped = {
            let mut hits = MENTION_HITS.lock().unwrap();
            let now = now_secs();
            // A scope's window is at most an hour (dashboard clamp): older members are stale.
            if hits.len() > 1000 {
                hits.retain(|_, v| v.last().is_some_and(|t| now - t < 3600));
            }
            let tripped = discord_api::scope_tripped(hits.entry(key).or_default(), now, sc);
            if tripped {
                hits.remove(&key);
            }
            tripped
        };
        if !tripped {
            return Ok(());
        }
    }
    // Discord blocked the message itself. Test mode keeps only Brim's report to staff.
    let test = cfg.automod.test_mode;
    let held: Vec<String> = actions
        .iter()
        .filter(|a| test && **a != BotAction::Report)
        .map(|a| format!("{a:?}").to_lowercase())
        .collect();
    if !held.is_empty() {
        let w = crate::automod::Would {
            user: e.user_id.get(),
            what: &format!("Run the rule's actions: {}", held.join(", ")),
            reason: "Discord AutoMod rule",
            channel: e.channel_id.map_or(0, |c| c.get()),
            content: &e.content,
        };
        crate::automod::would(app, gid, w).await;
    }
    for &a in actions.iter().filter(|a| !test || **a == BotAction::Report) {
        if let Err(err) = native_action(app, &cfg, e, a).await {
            crate::automod::action_failed(app, gid, e.user_id.get(), &format!("{a:?}"), &err).await;
        }
    }
    Ok(())
}

pub(crate) fn not_read_log(actor: u64, rule: u64) -> Log {
    Log::new("Discord AutoMod Rule Not Approved", ORANGE)
        .entry("log.auto_mod.rule_not_read")
        .user("Changed by", actor)
        .line("Rule", &format!("`{rule}`"))
        .line(
            "Action",
            "Brim could not read the rule from Discord, so it is not approved and its hits get no Brim action. Save it in the dashboard or change it in Discord again",
        )
        .var("by", &brim_logging::embed::user(actor))
        .var("rule", &format!("`{rule}`"))
}

pub(crate) fn report_log(uid: u64, rule: u64, content: &str) -> Log {
    let block = Log::new("", 0).diff(Some(content), None).lines_text();
    Log::new("Discord AutoMod Report", ORANGE)
        .user("Member", uid)
        .line("Rule", &format!("`{rule}`"))
        .text(&brim_logging::embed::label_head("Content"))
        .text(&block)
        .var("member", &brim_logging::embed::user(uid))
        .var("rule", &format!("`{rule}`"))
        .var("content", &block)
}

/// What Discord AutoMod blocked (or flagged): the verified proof of the case it leads to.
fn copy(e: &AutoModerationActionExecution) -> cases::MessageCopy<'_> {
    cases::MessageCopy {
        channel_id: e.channel_id.map_or(0, |c| c.get() as i64),
        message_id: e.message_id.map(|m| m.get() as i64),
        text: &e.content,
        files: vec![],
    }
}

/// Whether Brim timed the member out for at least `secs` within the last minute and that timeout
/// still runs. The member's timeout alone does not show it: the Discord rule's own "Timeout User"
/// action sets one too. An unread member counts as not.
async fn timed_out_just_now(
    app: &App,
    gid: Id<GuildMarker>,
    uid: Id<UserMarker>,
    secs: i64,
) -> bool {
    if !crate::commands::brim_timed_out(gid, uid, secs) {
        return false;
    }
    let member = crate::http_err::member(&app.http, gid, uid).await;
    let until = member
        .ok()
        .flatten()
        .and_then(|m| m.communication_disabled_until);
    let new = now_secs() + secs.min(crate::commands::MAX_TIMEOUT_S);
    until.is_some_and(|t| t.as_secs() >= new - 60 && t.as_secs() > now_secs())
}

/// Kicks or bans the member for a native rule. False when another part of Brim or staff removed
/// them already: that has its own case and log.
async fn remove(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    uid: Id<UserMarker>,
    action: BotAction,
) -> Result<bool> {
    let ban = action == BotAction::Ban;
    let needs = if ban { Action::Ban } else { Action::Kick };
    if crate::discord_health::refusing(gid.get(), needs) {
        return Err(crate::discord_health::Refusing.into());
    }
    if !ban {
        tell(app, cfg, gid, uid, Told::Kick, TOLD_WHY).await;
        let kick = app.http.remove_guild_member(gid, uid);
        return match crate::discord_health::counted(app, gid.get(), needs, kick).await {
            Err(e) if crate::http_err::code(&e) == Some(10007) => Ok(false),
            r => r.map(|_| true),
        };
    }
    if crate::http_err::ban(&app.http, gid, uid).await?.is_some() {
        return Ok(false);
    }
    tell(app, cfg, gid, uid, Told::Ban, TOLD_WHY).await;
    crate::bans::ban(app, gid, uid, WHY).await?;
    crate::scheduler::forget_jobs(app, gid, uid.get(), crate::scheduler::BANNED, None).await;
    Ok(true)
}

/// The Auto Mod log of what Brim did for a hit.
async fn log_hit(app: &App, e: &AutoModerationActionExecution, done: FilterAction) -> Result<()> {
    let uid = e.user_id;
    let name = match app.http.user(uid).await {
        Ok(r) => r.model().await.map_or(uid.to_string(), |u| u.name),
        Err(_) => uid.to_string(),
    };
    let hit = (e.channel_id.map_or(0, |c| c.get()), e.content.as_str());
    let log = filter_log(&name, done, "Discord AutoMod rule", hit, uid.get());
    send_log(app, e.guild_id.get(), LogKind::AutoMod, log).await
}

/// The reason of a native rule's cases and bans.
const WHY: &str = "discord automod rule";
/// The reason the member reads.
const TOLD_WHY: &str = "Message blocked by a Discord AutoMod rule";

async fn native_action(
    app: &App,
    cfg: &GuildCfg,
    e: &AutoModerationActionExecution,
    action: BotAction,
) -> Result<()> {
    let (gid, uid) = (e.guild_id, e.user_id);
    match action {
        BotAction::Report => {
            if reports::file_native(app, gid, e.channel_id, uid, &e.content, e.rule_id).await? {
                return Ok(());
            }
            let log = report_log(uid.get(), e.rule_id.get(), &e.content);
            send_log(app, gid.get(), LogKind::AutoMod, log).await?;
        }
        BotAction::Warn => {
            // One warn at a time per member, so two hits at once cannot skip or double a warn
            // action step.
            let lock = crate::automod::WARNS.of((gid.get(), uid.get()));
            let _turn = lock.lock().await;
            let case_no = cases::create(
                &app.pool,
                NewCase {
                    guild_id: gid.get() as i64,
                    kind: "warn",
                    user_id: uid.get() as i64,
                    mod_id: app.me.get() as i64,
                    reason: Some(WHY),
                    points: cfg.misc.warn_base_points,
                    duration_s: None,
                    proof: None,
                    inverse: None,
                    feature: "discord_automod",
                },
            )
            .await?;
            crate::proof::verified(app, gid, case_no, &copy(e)).await;
            // Before the warn points: they can kick or ban the member.
            tell(app, cfg, gid, uid, Told::Warn, TOLD_WHY).await;
            let acted = warn_actions(app, cfg, gid, uid).await;
            log_hit(app, e, FilterAction::Warn).await?;
            acted?;
        }
        BotAction::Timeout | BotAction::Kick | BotAction::Ban => {
            // A punishment from a native hit is one like any other: case and log. One at a time per
            // member, so two hits at once give one case.
            let lock = crate::automod::WARNS.of((gid.get(), uid.get()));
            let _turn = lock.lock().await;
            let secs = cfg.misc.timeout_secs() as i64;
            let (kind, done, timed) = match action {
                BotAction::Timeout => ("timeout", FilterAction::Timeout, Some(secs)),
                BotAction::Kick => ("kick", FilterAction::Kick, None),
                _ => ("ban", FilterAction::Ban, None),
            };
            if action == BotAction::Timeout {
                // Several blocked messages of one burst: the first timeout is the punishment.
                if timed_out_just_now(app, gid, uid, secs).await {
                    return Ok(());
                }
                let call = timeout(app, gid, uid, secs, "Automod");
                crate::discord_health::counted(app, gid.get(), Action::Timeout(0), call).await?;
            } else if !remove(app, cfg, gid, uid, action).await? {
                return Ok(());
            }
            let case =
                crate::automod::auto_case(app, gid, uid, kind, WHY, timed, "discord_automod").await;
            if let Ok(case_no) = &case {
                crate::proof::verified(app, gid, *case_no, &copy(e)).await;
            }
            let told = async {
                if action == BotAction::Timeout {
                    tell(app, cfg, gid, uid, Told::Timeout(secs), TOLD_WHY).await;
                }
            };
            // A failed case must not cost the member the DM or staff the log.
            let (logged, ()) = tokio::join!(log_hit(app, e, done), told);
            case.and(logged)?;
        }
        BotAction::Lock => {
            let sub = cfg
                .discord_automod
                .locks
                .get(&e.rule_id.to_string())
                .map_or("", String::as_str);
            if sub == "invites" {
                let now = now_secs() * 1000;
                let until = now + discord_api::MAX_INVITE_PAUSE_MS;
                app.api.pause_invites(gid.get(), Some((now, until))).await?;
            } else if let Some(kind) = match sub {
                "" => Some(cfg.lockdown_prefs.kind()),
                _ => kind_from(sub, e.channel_id.map(|c| c.get())),
            } {
                let cause = "discord_automod".into();
                let lock = crate::automod::AutoLock {
                    kind,
                    cause,
                    why: None,
                };
                crate::automod::auto_lock(app, gid, lock).await;
            }
        }
    }
    Ok(())
}
