//! Member verification: a button (or image captcha) in one channel hands out the main roles.
//! Web mode hands the member to the dashboard's /verify page, which queues a `verify_grant` job.

pub mod deleted;
pub mod given;
pub(crate) mod limit;
pub(crate) mod panel;

use crate::discord_health::counted;
use anyhow::Result;
use brim_automod::join::Action as Punish;
use brim_automod::join::{
    account_created_ms, effective_mode, must_verify, AltAction, FailAction, VerifyCfg, VerifyMode,
};
use brim_core::give_role::{For, Why};
use brim_core::jobs;
use brim_core::permits::{self, Level};
use brim_core::verify_pass::{self, QUARANTINED};
use std::collections::HashMap;

use brim_logging::{
    embed::{ALERT, DONE, GREEN, NO, YES},
    Log, LogKind,
};
use twilight_http::request::AuditLogReason;
use twilight_model::{
    application::interaction::{modal::ModalInteractionComponent, Interaction, InteractionData},
    channel::message::{
        component::{ActionRow, Button, ButtonStyle, Component, TextInput, TextInputStyle},
        Embed, MessageFlags,
    },
    http::{
        attachment::Attachment,
        interaction::{InteractionResponse, InteractionResponseData, InteractionResponseType},
    },
    id::{
        marker::{ChannelMarker, GuildMarker, RoleMarker, UserMarker},
        Id,
    },
    user::User,
};
use twilight_util::builder::embed::{EmbedBuilder, EmbedFooterBuilder, ImageSource};

use crate::{
    app::{now_secs, App},
    events::send_log,
};

pub use brim_core::sections::VerificationCfg;
use limit::{Next, Who, DEADLINE};

use brim_logging::embed::{
    verify_panel, VERIFY_ACCEPT as ACCEPT, VERIFY_HELP as HELP, VERIFY_START as START,
};
// The enter and code ids end in the guild id: a DM interaction has no guild of its own.
pub(crate) const ENTER: &str = "verify:enter:";
const CODE: &str = "verify:code:";

#[derive(Debug, PartialEq, Eq)]
enum Step {
    /// Answers with the short reply entry of this key.
    Say(&'static str),
    Grant,
    Web,
    Captcha,
    Simple,
    Dm,
}

/// "I accept the rules" never starts a challenge and never passes one: when this member must solve
/// one (the captcha is on, a raid raised the mode, or the Join Gate finds them suspicious), it
/// sends them to the Verify button.
const ACCEPT_REFUSED: &str = "reply.verify.press_verify";

fn accept_step(step: Step) -> Step {
    match step {
        Step::Grant | Step::Say(_) => step,
        _ => Step::Say(ACCEPT_REFUSED),
    }
}

/// What a click on the verify button leads to.
fn decide(cfg: &VerificationCfg, raid_active: bool, suspicious: bool, has_role: bool) -> Step {
    if !cfg.enabled || cfg.roles.is_empty() {
        return Step::Say("reply.verify.not_set_up");
    }
    if has_role {
        return Step::Say("reply.verify.already_verified");
    }
    if !must_verify(&cfg.verify, suspicious, false) {
        return Step::Grant;
    }
    match effective_mode(&cfg.verify, raid_active) {
        VerifyMode::Button => Step::Grant,
        VerifyMode::Web => Step::Web,
        VerifyMode::SimpleCaptcha => Step::Simple,
        VerifyMode::Dm => Step::Dm,
        VerifyMode::Captcha => Step::Captcha,
    }
}

/// The step for a member Discord flags as a spammer, when that differs from a Grant; None when
/// the flag cannot change the step, so no lookup is needed.
fn flagged_step(
    cfg: &VerificationCfg,
    raid: bool,
    suspicious: bool,
    has_role: bool,
) -> Option<Step> {
    (!suspicious && decide(cfg, raid, false, has_role) == Step::Grant)
        .then(|| decide(cfg, raid, true, has_role))
        .filter(|s| *s != Step::Grant)
}

/// How long a spammer flag answer is reused, and how many are kept.
const FLAG_TTL_MS: i64 = 600_000;
const FLAG_KEEP: usize = 10_000;

/// Stores a challenge; past `FLAG_KEEP` entries, expired ones (never answered) are dropped first.
fn remember_code(
    codes: &mut HashMap<(u64, u64), crate::app::Pending>,
    key: (u64, u64),
    entry: crate::app::Pending,
    now: i64,
) {
    if codes.len() >= FLAG_KEEP {
        codes.retain(|_, e| e.1 > now);
        // All still live (a huge raid): the raided server's go, not every server's (a new Verify click).
        if codes.len() >= FLAG_KEEP {
            crate::caps::drop_biggest(codes, |k| k.0);
        }
    }
    codes.insert(key, entry);
}

/// The cached answer for `key` if it is still fresh.
fn cached_flag(map: &HashMap<(u64, u64), (bool, i64)>, key: (u64, u64), now: i64) -> Option<bool> {
    map.get(&key)
        .filter(|(_, at)| now - at < FLAG_TTL_MS)
        .map(|e| e.0)
}

fn remember_flag(
    map: &mut HashMap<(u64, u64), (bool, i64)>,
    key: (u64, u64),
    flagged: bool,
    now: i64,
) {
    if map.len() >= FLAG_KEEP {
        map.retain(|_, (_, at)| now - *at < FLAG_TTL_MS);
        if map.len() >= FLAG_KEEP {
            crate::caps::drop_biggest(map, |k| k.0);
        }
    }
    map.insert(key, (flagged, now));
}

/// Discord's spammer flag on `user`, cached 10 minutes so repeated clicks cost no request. The
/// interaction must be answered within 3 s: one try, 1.5 s at most, and a timeout, an error or a
/// 429 counts as flagged (a captcha, never a free pass).
async fn spammer(app: &App, gid: Id<GuildMarker>, user: Id<UserMarker>) -> bool {
    let (key, now) = ((gid.get(), user.get()), now_secs() * 1000);
    if let Some(f) = cached_flag(&app.spam_flags.lock().unwrap(), key, now) {
        return f;
    }
    let read = tokio::time::timeout(
        std::time::Duration::from_millis(1500),
        app.api.public_flags(user.get()),
    )
    .await;
    let flagged = !matches!(read, Ok(Ok(f)) if f & brim_automod::join::SPAMMER_FLAG == 0);
    if !matches!(read, Ok(Ok(_))) {
        tracing::warn!(%user, ?read, "spammer flag lookup failed, the member gets a challenge");
    }
    remember_flag(&mut app.spam_flags.lock().unwrap(), key, flagged, now);
    flagged
}

pub(crate) fn button(label: &str, id: &str) -> Component {
    brim_logging::embed::button(label, id, ButtonStyle::Primary)
}

pub(crate) fn row(c: Component) -> Component {
    Component::ActionRow(ActionRow {
        id: None,
        components: vec![c],
    })
}

/// Posts the verify button into the configured channel (staff command `verifysetup`).
pub async fn setup(app: &App, gid: Id<GuildMarker>) -> Result<crate::reply::Said> {
    let say = |key| crate::reply::say(app, gid, key, &[]);
    let cfg = app.cfg(gid.get()).await?;
    let Some(ch) = cfg.verification.channel else {
        return Ok(say("reply.verify.set_channel").await);
    };
    // A stored id from before the save-time checks may name another server's channel.
    if app.http.channel(ch).await?.model().await?.guild_id != Some(gid) {
        return Ok(say("reply.verify.wrong_channel").await);
    }
    panel::post(app, gid, ch).await?;
    let channel = format!("<#{ch}>");
    Ok(crate::reply::say(
        app,
        gid,
        "reply.verify.posted_button",
        &[("channel", &channel)],
    )
    .await)
}

/// The server's name, or "the server". At most 1.5 s: buttons call it before their answer, and an
/// interaction must be answered within 3 s.
pub(crate) async fn guild_name(app: &App, gid: Id<GuildMarker>) -> String {
    let name = async { anyhow::Ok(app.http.guild(gid).await?.model().await?.name) };
    tokio::time::timeout(std::time::Duration::from_millis(1500), name)
        .await
        .ok()
        .and_then(Result::ok)
        .unwrap_or_else(|| "the server".into())
}

/// "2 minutes" wording for the verification period.
fn period(ms: i64) -> String {
    let s = ms / 1000;
    match s {
        s if s % 60 == 0 && s >= 60 => {
            format!("{} minute{}", s / 60, if s == 60 { "" } else { "s" })
        }
        s => format!("{s} seconds"),
    }
}

/// What the Help button shows; also the dashboard preview.
pub(crate) fn help(
    cfg: &VerificationCfg,
    stored: Option<serde_json::Value>,
) -> InteractionResponse {
    let steps = help_steps(cfg);
    said_reply(crate::reply::said_from(
        "verify.help",
        stored,
        &[("steps", &steps)],
    ))
}

/// Steps shown by the Help button, adapted to the mode, the roles a pass gives and the time limit.
fn help_steps(cfg: &VerificationCfg) -> String {
    let v = &cfg.verify;
    let mut steps = vec!["Press the **Verify** button.".to_string()];
    steps.extend(match v.mode {
        VerifyMode::Button => vec!["You get access right away.".into()],
        VerifyMode::Web => {
            vec!["Open the link and finish the check on the website.".into()]
        }
        VerifyMode::SimpleCaptcha => vec![
            "Solve the question you are shown.".into(),
            "Press **Answer** and type the result.".into(),
        ],
        _ => vec![
            "Read the captcha image you are shown.".into(),
            "Press **Answer** and type the characters.".into(),
        ],
    });
    if !cfg.roles.is_empty() {
        let roles: Vec<_> = cfg.roles.iter().map(|r| format!("<@&{r}>")).collect();
        steps.push(format!("After you pass, you get: {}", roles.join(", ")));
    }
    if v.on_fail != FailAction::Nothing {
        steps.push(format!("Finish within {}.", period(v.time_limit_ms)));
    }
    let steps = steps
        .iter()
        .enumerate()
        .map(|(i, s)| format!("**{}.** {s}", i + 1))
        .collect::<Vec<_>>()
        .join("\n");
    // The picture captcha's tips (setting Notes).
    let picture = !matches!(
        v.mode,
        VerifyMode::Button | VerifyMode::Web | VerifyMode::SimpleCaptcha
    );
    match picture && v.show_notes {
        true => steps + NOTES,
        false => steps,
    }
}

/// Gives a fresh joiner until the time limit to verify; see [`limit`]. True when they must verify.
pub async fn on_join(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    suspicious: bool,
    is_bot: bool,
    timeout_until: Option<i64>,
    immune: Option<bool>,
) -> bool {
    let Ok(cfg) = app.cfg(gid.get()).await else {
        return false;
    };
    let v = &cfg.verification;
    if is_bot || !v.enabled || !must_verify(&v.verify, suspicious, false) {
        return false;
    }
    // Owner, EO and TA bypass verification; unread (None) keeps it (fails closed). The caller
    // read it from the join's own roles: no member fetch per join in a raid.
    if immune == Some(true) {
        return false;
    }
    if v.channel.is_none() {
        if let Err(e) = ensure_channel(app, gid, None).await {
            tracing::warn!(?e, "creating the verification channel failed");
        }
    }
    if let Err(e) = limit::waits(&app.pool, gid, user).await {
        tracing::warn!(?e, "noting a joiner who must verify failed");
    }
    if v.verify.quarantine_on_join {
        if let Err(e) = quarantine(app, gid, user).await {
            tracing::warn!(?e, "quarantining an unverified joiner failed");
            // Later it works, and until then they would see every channel.
            if crate::http_err::passing(&e) {
                quarantine_later(app, gid, user, &e).await;
            }
        }
    }
    count(
        app,
        gid,
        "verify_started",
        &format!("{:?}", v.verify.mode),
        1,
    );
    if v.verify.on_fail == FailAction::Nothing {
        return true;
    }
    let time = (now_secs(), v.verify.time_limit_ms / 1000);
    let g = gid.get() as i64;
    if let Err(e) = limit::start(&app.pool, g, user, time, timeout_until).await {
        tracing::warn!(?e, "scheduling the verification deadline failed");
    }
    true
}

async fn quarantine(app: &App, gid: Id<GuildMarker>, user: Id<UserMarker>) -> Result<()> {
    let kind = crate::antinuke::Kind::Join;
    let q = crate::antinuke::quarantine_as(app, gid, user, None, kind);
    crate::http_err::short_waits(q).await
}

/// The job that quarantines a new member whose quarantine on join met an outage or a long wait of
/// Discord ([`hold`]).
pub(crate) const HOLD: &str = "verify_hold";

async fn quarantine_later(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    e: &anyhow::Error,
) {
    let g = gid.get() as i64;
    let at = now_secs() + i64::from(crate::http_err::wait_secs(e).unwrap_or(10));
    let queued = async {
        hold_ended(app, gid, user).await?;
        let job = serde_json::json!({ "user": user.get(), "from": now_secs() });
        jobs::enqueue(&app.pool, g, HOLD, job, at).await
    };
    if let Err(e) = queued.await {
        tracing::error!(?e, %gid, %user, "queueing the quarantine on join failed");
    }
}

/// Staff released the member: no late quarantine takes them back.
pub(crate) async fn hold_ended(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
) -> Result<()> {
    let g = gid.get() as i64;
    jobs::cancel_user(&app.pool, g, &[HOLD], user.get(), None).await?;
    Ok(())
}

/// [`HOLD`]: nothing when they left (a rejoin has its own check), verified, may skip the verification or are quarantined by now,
/// or when the server does not want it any more.
pub(crate) async fn hold(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    from: i64,
) -> Result<()> {
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    if !v.enabled || !v.verify.quarantine_on_join {
        return Ok(());
    }
    let Some(m) = crate::http_err::member(&app.http, gid, user).await? else {
        return Ok(());
    };
    // A few seconds more: Discord's clock can differ from this one.
    let rejoined = m.joined_at.is_some_and(|j| j.as_secs() > from + 5);
    let owner = app.guild_info(gid).await?.owner;
    if rejoined
        || m.roles.iter().any(|r| v.roles.contains(r))
        || given::passed_lately(gid, user)
        || app.level(gid, owner, user).await?.immune()
        || crate::permit_sync::now_held(app, gid.get() as i64, user.get() as i64).await?
    {
        return Ok(());
    }
    quarantine(app, gid, user).await
}

/// A server's lock is held while the bot makes and saves its verification channel.
pub(crate) static CHANNEL_LOCKS: std::sync::LazyLock<brim_core::keyed::Keyed<u64>> =
    std::sync::LazyLock::new(Default::default);

/// First join after setup with no verification channel (`s 12`), or a saved one that is `gone`:
/// create one that unverified members can read but verified ones do not see, save it and post the
/// button. True when it made one.
async fn ensure_channel(
    app: &App,
    gid: Id<GuildMarker>,
    gone: Option<Id<ChannelMarker>>,
) -> Result<bool> {
    let lock = CHANNEL_LOCKS.of(gid.get());
    let _one_at_a_time = lock.lock().await;
    // The dashboard's setup makes one too, and holds this until it saved it. Not waited for: the
    // next joiner looks again.
    let mut held = app.pool.begin().await?;
    let free: bool =
        sqlx::query_scalar("SELECT pg_try_advisory_xact_lock(hashtextextended($1, 0))")
            .bind(brim_core::setup_run::verification_lock(gid.get()))
            .fetch_one(&mut *held)
            .await?;
    if !free {
        return Ok(false);
    }
    // One saved a moment ago is used.
    app.forget_cfg(gid.get());
    let cfg = app.cfg(gid.get()).await?;
    let now = now_secs();
    let refused = REFUSED.lock().unwrap().get(&gid.get()).copied();
    if cfg.verification.channel != gone || refused.is_some_and(|at| now - at < 600) {
        return Ok(false);
    }
    // A restore puts the channel back itself; and one deleted again and again stays away.
    if gone.is_some() && (crate::backup::rewriting(gid) || !deleted::may_remake(gid)) {
        return Ok(false);
    }
    let verified: Vec<u64> = cfg.verification.roles.iter().map(|r| r.get()).collect();
    let body = brim_core::shapes::verification_body(
        gid.get(),
        app.me.get(),
        &verified,
        cfg.antinuke.quarantine_role.map(|r| r.get()),
        None,
    );
    let ch = crate::make::send_channel(&app.http, gid, &body).await?;
    // Unsaved, the next joiner would make another one: delete it and wait 10 minutes.
    if let Err(e) = save_channel(app, gid, ch).await {
        REFUSED.lock().unwrap().insert(gid.get(), now);
        if let Err(d) = app.http.delete_channel(ch).await {
            tracing::warn!(?d, "deleting an unsaved verification channel failed");
        }
        let text = format!("Brim made a verification channel for a new member but could not save it, so it deleted it again and tries again in 10 minutes: {e}. Fix the verification settings on the dashboard.");
        let log = Log::new("Verification Channel Not Saved", ALERT)
            .text(&text)
            .var("error", &e.to_string());
        if let Err(l) = send_log(app, gid.get(), LogKind::Verification, log).await {
            tracing::warn!(?l, "verification channel log failed");
        }
        crate::reply::dm_owner(app, gid, "dm.owner_alert", &text).await;
        return Err(e);
    }
    held.commit().await?;
    setup(app, gid).await?;
    Ok(true)
}

/// When saving a new verification channel last failed, per guild ([`ensure_channel`]).
static REFUSED: std::sync::Mutex<std::collections::BTreeMap<u64, i64>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Saves `ch` as the verification channel and posts the button in it.
pub(super) async fn adopt(app: &App, gid: Id<GuildMarker>, ch: Id<ChannelMarker>) -> Result<()> {
    save_channel(app, gid, ch).await?;
    setup(app, gid).await.map(drop)
}

/// An error when the save failed or the settings refused it.
async fn save_channel(app: &App, gid: Id<GuildMarker>, ch: Id<ChannelMarker>) -> Result<()> {
    let saved = crate::settings::save(app, gid, app.me.get(), &["verification"], |doc| {
        doc["verification"]["channel"] = serde_json::json!(ch.to_string());
        Ok(())
    })
    .await?;
    saved
        .map(drop)
        .map_err(|e| anyhow::anyhow!("the verification settings refused the channel ({e})"))
}

/// The dashboard page passed Turnstile and sign-in: hand out the roles if the server still asks for web verification.
/// `net`, `browser` and `device`: members the alt account finder matched by network, by browser or
/// by device code (alt accounts, or a shared network or computer). Empty when the finder is off.
/// What happens on a match is the server's `alt_action` (`alt_ban_action` for a match with a
/// banned member). A device match alone is only logged: phones of one model share a code.
pub async fn web_grant(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    net: &[u64],
    browser: &[u64],
    device: &[u64],
) -> Result<()> {
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    if !v.enabled || v.verify.mode != VerifyMode::Web {
        return Ok(());
    }
    // A Discord error is retried by the job; only a member who left ends it.
    let Some(member) = crate::http_err::member(&app.http, gid, user).await? else {
        return Ok(());
    };
    if member.roles.iter().any(|r| v.roles.contains(r)) {
        return Ok(());
    }
    // A match with a member this server banned is the strongest sign: likely ban evasion. A failed
    // lookup counts as not banned, so the log still goes out.
    let mut banned = vec![];
    for id in net.iter().chain(browser).chain(device) {
        if banned.contains(id) {
            continue;
        }
        if let Ok(Some(_)) = crate::http_err::ban(&app.http, gid, Id::new(*id)).await {
            banned.push(*id);
        }
    }
    // A member who left while Brim was offline is no match: their hashes are marked as left now.
    // Bots are never acted on.
    let (mut gone, mut bots) = (vec![], vec![]);
    for id in net.iter().chain(browser).chain(device) {
        if banned.contains(id) || gone.contains(id) || bots.contains(id) {
            continue;
        }
        match crate::http_err::member(&app.http, gid, Id::new(*id)).await {
            Ok(None) => {
                on_leave(app, gid.get(), *id).await;
                gone.push(*id);
            }
            Ok(Some(m)) if m.user.bot => bots.push(*id),
            _ => {}
        }
    }
    let kept =
        |l: &[u64]| -> Vec<u64> { l.iter().filter(|i| !gone.contains(i)).copied().collect() };
    let (net, browser, device) = (kept(net), kept(browser), kept(device));
    let found = how(&net, &browser, &device);
    let evasion = !banned.is_empty();
    let strong = !net.is_empty() || !browser.is_empty();
    let action = match (strong, evasion) {
        (false, _) => AltAction::Log,
        (true, true) => v.verify.alt_ban_action.unwrap_or(v.verify.alt_action),
        (true, false) => v.verify.alt_action,
    };
    let punish = action.punish();
    if action == AltAction::Hold {
        limit::wait_for_staff(&app.pool, gid.get() as i64, user).await?;
    }
    if let Some(found) = &found {
        let log = alt_log(gid.get(), user.get(), found, evasion, action);
        if let Err(e) = send_log(app, gid.get(), LogKind::Verification, log).await {
            tracing::warn!(?e, "alt log failed");
        }
    }
    // Roles only for a member who stays: not on a hold (also one of an earlier login), a kick or a
    // ban. A real quarantine gets none either: no new try would change that.
    if !matches!(action, AltAction::Kick | AltAction::Ban)
        && !limit::waits_for_staff(&app.pool, gid.get() as i64, user.get() as i64).await?
        && crate::antinuke::quarantine_kind(app, gid, user).await? != Some(false)
    {
        self_grant(app, gid, user, v).await?;
    }
    // Kept once the grant is done: a retried job must not keep the same row again.
    if let Some(found) = &found {
        let mut all: Vec<u64> = net.iter().chain(&browser).chain(&device).copied().collect();
        all.sort_unstable();
        all.dedup();
        insert(app, gid, user.get(), "alt", found, &all).await;
    }
    if let Some(act) = punish {
        // The new account; with `alt_both`, also the members it matched, unless they are banned
        // already (a ban-evasion action is for the new account only). Owners, Extra Owners,
        // Trusted Admins and bots are never acted on.
        let mut who = vec![user.get()];
        if v.verify.alt_both && !evasion {
            who.extend(
                net.iter()
                    .chain(&browser)
                    .chain(&device)
                    .filter(|i| !bots.contains(i)),
            );
            who.sort_unstable();
            who.dedup();
        }
        let cfg = app.cfg(gid.get()).await?;
        for id in who {
            if app.is_immune(gid, Id::new(id)).await? {
                continue;
            }
            crate::joingate::punish_or_retry(
                app,
                &cfg,
                gid,
                id,
                act,
                "Possible alt account",
                Default::default(),
            )
            .await;
        }
    }
    Ok(())
}

/// The alt account finder keeps a member's hashes while they are in the server: a leave marks them,
/// and the hourly prune deletes them an hour later unless a ban came (`data_purge`). A "Not an
/// alt" pair and the mark of a member who still had to verify go at once.
pub(crate) async fn on_leave(app: &App, guild: u64, user: u64) {
    alt_rows(
        app,
        "update verify_ips set left_at = now() where guild_id = $1 and user_id = $2",
        guild,
        user,
    )
    .await;
    alt_rows(
        app,
        "delete from alt_allowed where guild_id = $1 and (user_id = $2 or other_id = $2)",
        guild,
        user,
    )
    .await;
    alt_rows(
        app,
        "delete from verify_waiting where guild_id = $1 and user_id = $2",
        guild,
        user,
    )
    .await;
}

/// A banned member's hashes stay while the ban stands, for the ban evasion mark.
pub(crate) async fn on_ban(app: &App, guild: u64, user: u64) {
    alt_rows(
        app,
        "update verify_ips set banned = true where guild_id = $1 and user_id = $2",
        guild,
        user,
    )
    .await;
}

/// A lifted ban: the hashes of a member who is not in the server go.
pub(crate) async fn on_unban(app: &App, guild: u64, user: u64) {
    alt_rows(
        app,
        "delete from verify_ips where guild_id = $1 and user_id = $2 and left_at is not null",
        guild,
        user,
    )
    .await;
    alt_rows(
        app,
        "update verify_ips set banned = false where guild_id = $1 and user_id = $2",
        guild,
        user,
    )
    .await;
}

async fn alt_rows(app: &App, sql: &'static str, guild: u64, user: u64) {
    if let Err(e) = sqlx::query(sql)
        .bind(guild as i64)
        .bind(user as i64)
        .execute(&app.pool)
        .await
    {
        tracing::warn!(?e, "updating the alt account finder's hashes failed");
    }
}

/// How the new member matched: "Same network", "Same browser and device" ...; None is no match.
pub(crate) fn how(net: &[u64], browser: &[u64], device: &[u64]) -> Option<String> {
    let parts: Vec<&str> = [(net, "network"), (browser, "browser"), (device, "device")]
        .iter()
        .filter(|(l, _)| !l.is_empty())
        .map(|(_, n)| *n)
        .collect();
    match parts.as_slice() {
        [] => None,
        [one] => Some(format!("Same {one}")),
        [rest @ .., last] => Some(format!("Same {} and {last}", rest.join(", "))),
    }
}

/// The Verification log line of a match. It names only the new member: the other may be a family
/// member on the same network, so staff see who it matched on the dashboard's Verification Log.
pub(crate) fn alt_log(guild: u64, user: u64, found: &str, evasion: bool, action: AltAction) -> Log {
    let found = if evasion {
        format!("{found} as a member this server banned (likely ban evasion)")
    } else {
        found.to_string()
    };
    let action = match action {
        AltAction::Log => "Logged only",
        AltAction::Hold => "Held: no roles until staff let them in with /verify",
        AltAction::Timeout => "Timed out",
        AltAction::Kick => "Kicked",
        AltAction::Ban => "Banned",
    };
    let base = std::env::var("DASHBOARD_URL").unwrap_or_default();
    let link = if base.is_empty() {
        "the dashboard's Verification Log".to_string()
    } else {
        format!("{}/#/{guild}/verification_log", base.trim_end_matches('/'))
    };
    Log::new("Possible Alt Account", ALERT)
        .user("Member", user)
        .line("Match", &found)
        .line("Action", action)
        .line("Who it matched", &link)
        .var("member", &brim_logging::embed::user(user))
        .var("match", &found)
        .var("action", action)
        .var("verification_log", &link)
}

/// The web page refused a member on a VPN, proxy or hosting network (logged at most every 10 minutes per
/// member). The IP is never in the log.
pub async fn web_blocked(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    list: &str,
) -> Result<()> {
    let why = match list {
        "Tor" => "Tor",
        "hosting network" => "Hosting network",
        _ => "VPN or proxy",
    };
    count(app, gid, "verify_failed", why, 1);
    keep(app, gid, user.get(), "blocked", why).await;
    let log = Log::new("Verification Blocked", ALERT)
        .user("Member", user.get())
        .line("Reason", why)
        .var("member", &brim_logging::embed::user(user.get()))
        .var("reason", why);
    send_log(app, gid.get(), LogKind::Verification, log).await
}

/// What waited for the member to verify: their sticky roles, and the roles of Discord's join
/// questions that Brim held.
pub(crate) async fn give_held_back(app: &App, gid: Id<GuildMarker>, user: Id<UserMarker>) {
    if let Err(e) = crate::sticky::restore_pending(app, gid, user).await {
        tracing::warn!(?e, "giving back sticky roles after verification failed");
    }
    if let Err(e) = crate::reaction_roles::give_back(app, gid, user).await {
        tracing::warn!(
            ?e,
            "giving back the join question roles after verification failed"
        );
    }
}

/// [`grant`] for a member verifying themselves, or a verify permit verifying them by hand.
/// Someone in a real quarantine (anti-nuke, a rate limit, staff, the Raider List) must not get out
/// by passing verification; only a join one lifts. Read again here, right before the grant.
pub(crate) async fn self_grant(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    v: &VerificationCfg,
) -> Result<()> {
    let on_join = crate::antinuke::quarantine_kind(app, gid, user).await?;
    anyhow::ensure!(on_join != Some(false), QUARANTINED);
    // Read before the grant: afterwards they hold the roles. A member in a join quarantine did not
    // pass yet, also when a hand gave them the role already.
    let first = first_pass(app, gid, user, v, on_join == Some(true)).await;
    if let Err(e) = grant(app, gid, user, v).await {
        // Not the member's fault, and it stops everyone: the time limits begin again.
        if e.to_string() == NO_ROLE || crate::http_err::forbidden_any(&e) {
            let time = Some(v.verify.time_limit_ms / 1000);
            let who = Who::Server(gid.get() as i64);
            if let Err(e) = limit::again(&app.pool, who, time).await {
                tracing::warn!(?e, %gid, "moving the verification time limits failed");
            }
        }
        return Err(e);
    }
    if let Some(u) = first {
        passed(app, gid, v, &u).await;
    }
    Ok(())
}

/// A member's first pass: counted in the stats and greeted. Never from the mass grant, which
/// calls [`grant`].
async fn passed(app: &App, gid: Id<GuildMarker>, v: &VerificationCfg, user: &User) {
    let mode = format!("{:?}", v.verify.mode);
    count(app, gid, "verify_passed", &mode, 1);
    crate::greetings::on_join(app, gid, user).await;
}

/// [`self_grant`] at the member's own press. One who waits for staff waits on, also when the server
/// changed the kind of verification since. Staff who verify them by hand do not come here.
async fn own_grant(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    v: &VerificationCfg,
) -> Result<()> {
    let waits = limit::waits_for_staff(&app.pool, gid.get() as i64, user.get() as i64).await?;
    anyhow::ensure!(!waits, ON_HOLD);
    self_grant(app, gid, user, v).await
}

/// The member, when this is their first pass: they are `held` for it, or lack a role verification
/// gives. A member greeted at the join (no verification needed), or verified again, holds them all
/// and is not greeted twice. Never a bot.
async fn first_pass(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    v: &VerificationCfg,
    held: bool,
) -> Option<User> {
    let (roles, _) = safe_roles(app, gid, v).await.ok()?;
    match async { anyhow::Ok(app.http.guild_member(gid, user).await?.model().await?) }.await {
        Ok(m) => (held || roles.iter().any(|r| !m.roles.contains(r)))
            .then_some(m.user)
            .filter(|u| !u.bot),
        Err(e) => {
            tracing::warn!(?e, %gid, "reading a verified member's roles failed");
            None
        }
    }
}

/// Counts a verification event in the stats; `how` is the way (`Captcha`) or the outcome (`Kick`).
fn count(app: &App, gid: Id<GuildMarker>, kind: &'static str, how: &str, n: i64) {
    let how = brim_core::stats::slug(how);
    brim_core::stats::spawn(&app.pool, gid.get() as i64, kind, how, n, None);
}

/// Keeps an outcome of the Verification log channel for the dashboard's Verification log
/// (migration `4300_verify_actions.sql`). A failed write only warns: the action is done.
async fn keep(app: &App, gid: Id<GuildMarker>, user: u64, outcome: &str, detail: &str) {
    insert(app, gid, user, outcome, detail, &[]).await;
}

/// A possible alt account: the matched members go in `same_network` (by network or by browser, as
/// `detail` says), so a data deletion finds them.
async fn insert(
    app: &App,
    gid: Id<GuildMarker>,
    user: u64,
    outcome: &str,
    detail: &str,
    same_network: &[u64],
) {
    let ids: Vec<i64> = same_network.iter().map(|&i| i as i64).collect();
    let r = sqlx::query(
        "INSERT INTO verify_actions (guild_id, user_id, outcome, detail, same_network)
         VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(gid.get() as i64)
    .bind(user as i64)
    .bind(outcome)
    .bind(detail)
    .bind(&ids)
    .execute(&app.pool)
    .await;
    if let Err(e) = r {
        tracing::warn!(?e, "keeping a verification record failed");
    }
}

/// The entry a member on hold reads. [`own_grant`] fails with it.
const ON_HOLD: &str = "reply.verify.on_hold";

/// [`grant`] has no verification role it may give. The member reads [`NO_ROLE`], staff read
/// [`NO_ROLE_WHY`] in the verification log.
const NO_ROLE: &str =
    "Verification cannot give you a role right now, so nothing was changed. Staff have been told.";
const NO_ROLE_WHY: &str = "No verification role Brim may give: each one holds a permit or dangerous permissions, or was deleted. Nothing was changed.";

/// The answer when [`own_grant`] fails.
async fn refused(app: &App, gid: Id<GuildMarker>, e: &anyhow::Error) -> (String, Vec<Embed>) {
    if e.to_string() == ON_HOLD {
        return crate::reply::whole(app, gid, ON_HOLD, &[]).await;
    }
    (grant_failed(e), vec![])
}

/// What the member reads when [`self_grant`] fails.
fn grant_failed(e: &anyhow::Error) -> String {
    if [QUARANTINED, NO_ROLE].contains(&e.to_string().as_str()) {
        return e.to_string();
    }
    tracing::warn!(?e, "verification grant failed");
    match e.downcast_ref::<twilight_http::Error>() {
        Some(_) => format!(
            "Verification failed: Discord refused to give the roles ({}). Tell the staff.",
            crate::http_err::why(e)
        ),
        None => "Verification failed because of an error in Brim. Try again in a minute, and tell the staff if it happens again.".into(),
    }
}

/// The audit reason of a verification timeout.
pub(crate) const AUDIT_REASON: &str = "Did not verify within the time limit";

/// The audit log reason at the time limit, when `audit_reason` is on.
fn audit_reason(v: &VerifyCfg) -> Option<&'static str> {
    v.audit_reason.then_some(AUDIT_REASON)
}

/// The first time verification is on in a server (owner decision 2026-11-17), every member already
/// there gets the roles it gives, so nobody loses the channels it locks: only later joiners must
/// verify. Roles added to verification later go to the members who verified already, with no new
/// time limit (owner decision 2026-12-09, Q41). Both run as the heavy job [`GRANT`], which saves
/// its place and waits while Brim protects the server.
pub async fn on_saved(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    if !v.enabled || v.roles.is_empty() {
        return Ok(());
    }
    let g = gid.get() as i64;
    let now = ids(&v.roles);
    let row: Option<(bool, Option<Vec<i64>>)> =
        sqlx::query_as("SELECT granted, roles FROM verify_started WHERE guild_id = $1")
            .bind(g)
            .fetch_optional(&app.pool)
            .await?;
    let due = match row {
        None | Some((false, _)) => true,
        Some((true, old)) => {
            let old = old.unwrap_or_default();
            let added = now.iter().any(|r| !old.contains(r));
            if !added && old != now {
                // Only roles taken out: nothing to give, the list is kept true.
                sqlx::query("UPDATE verify_started SET roles = $2 WHERE guild_id = $1")
                    .bind(g)
                    .bind(&now)
                    .execute(&app.pool)
                    .await?;
            }
            added
        }
    };
    match due {
        true if !loses_any(app, gid).await? => Ok(verify_pass::nobody(&app.pool, g, &now).await?),
        true => verify_pass::ask(&app.pool, g).await,
        false => Ok(()),
    }
}

/// Whether somebody here loses the channels without the verification role: a member who is not the
/// owner of the server, no bot and without Administrator. Nobody is given a role when not. On more
/// than one page of members there is always somebody.
async fn loses_any(app: &App, gid: Id<GuildMarker>) -> Result<bool> {
    let server = app.http.guild(gid).with_counts(true).await?.model().await?;
    if verify_pass::alone(server.approximate_member_count) {
        return Ok(false);
    }
    let page = crate::permit_sync::members_page(app, gid, None).await?;
    let info = app.guild_info(gid).await?;
    let perms = |r: &Id<RoleMarker>| info.role_perms.get(r).copied().unwrap_or(0);
    Ok(page.len() == crate::permit_sync::MEMBER_PAGE
        || page.iter().any(|m| {
            let may = m.roles.iter().fold(perms(&gid.cast()), |p, r| p | perms(r));
            verify_pass::loses(m.user.id == info.owner, m.user.bot, may)
        }))
}

/// The heavy job that gives the verification roles to the members already there (see [`on_saved`]).
pub(crate) const GRANT: &str = verify_pass::KIND;
/// How often the job notes how far it is, for the setup page, and looks if it may go on: a page is
/// 1,000 members, which takes minutes, and a raid or a lockdown cannot wait for its end.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(3);

fn ids(roles: &[Id<RoleMarker>]) -> Vec<i64> {
    let mut v: Vec<i64> = roles.iter().map(|r| r.get() as i64).collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// [`GRANT`]: pages the members from the saved place. The first grant gives the safe verification
/// roles to each human member without one who joined before verification was on, whom no quarantine
/// holds, who does not wait for staff, and whom no join raid caught in the last 30 days (as long as
/// the raid log keeps them: those verify by
/// themselves, and are counted). A later run gives the roles added since to the members who hold
/// one of the roles given before. No time limit starts. Every [`LOOK_EVERY`] it saves its place and
/// stops there for a protection, for other servers' work and for verification turned off.
///
/// A long wait of Discord gives the job back; it goes on from its place then.
pub(crate) async fn grant_all(
    app: &App,
    gid: Id<GuildMarker>,
    job: &brim_core::jobs::Job,
) -> Result<()> {
    crate::http_err::short_waits(grant_walk(app, gid, job)).await
}

async fn grant_walk(app: &App, gid: Id<GuildMarker>, job: &brim_core::jobs::Job) -> Result<()> {
    let g = gid.get() as i64;
    let walk = crate::scheduler::Walk::of(job);
    type Started = (
        bool,
        Option<Vec<i64>>,
        Option<sqlx::types::chrono::DateTime<sqlx::types::chrono::Utc>>,
    );
    let row: Option<Started> =
        sqlx::query_as("SELECT granted, roles, on_at FROM verify_started WHERE guild_id = $1")
            .bind(g)
            .fetch_optional(&app.pool)
            .await?;
    let Some((granted, before, on_at)) = row else {
        return Ok(());
    };
    // Before the first grant: who held none counts. After: who held a role given before.
    let before: Vec<i64> = if granted {
        before.unwrap_or_default()
    } else {
        vec![]
    };
    if walk.after().is_none() {
        let cfg = app.cfg(gid.get()).await?;
        let v = &cfg.verification;
        if v.enabled && !v.roles.is_empty() && !loses_any(app, gid).await? {
            return Ok(verify_pass::nobody(&app.pool, g, &ids(&v.roles)).await?);
        }
    }
    let since = on_at.map(|t| t.timestamp_micros());
    let raiders = raid_caught(app, gid).await?;
    // Kept in the job over its tries: members looked at, members Discord refused a role, members a
    // raid caught, and the roles given on every page so far.
    let (mut seen, mut missed) = (walk.count("seen"), walk.count("missed"));
    let mut caught = walk.count("caught");
    let mut given: Option<Vec<i64>> =
        serde_json::from_value(job.payload["given"].clone()).unwrap_or(None);
    let mut after = walk.after();
    // Who may have got only a part of the roles when the last try ended: the others are still theirs.
    let half = job.payload["half"].as_i64();
    // The roles Discord refused in this run because they stand above Brim's.
    let mut above: Vec<Id<RoleMarker>> = vec![];
    let mut looked = std::time::Instant::now();
    let no = 'pages: loop {
        // Read again for each page: turned off meanwhile ends it; a protection pauses it.
        let cfg = app.cfg(gid.get()).await?;
        let v = &cfg.verification;
        if !v.enabled || v.roles.is_empty() {
            return Ok(());
        }
        if crate::protecting::now(app, gid).await?.is_some() {
            return walk.wait(app).await;
        }
        let (roles, no, _) =
            crate::give_role::allowed(app, gid, &v.roles, For::Verification).await?;
        if roles.is_empty() {
            return stuck(app, gid, &not_given(&no, &above)).await;
        }
        let now = ids(&roles);
        match &mut given {
            Some(g) => g.retain(|r| now.contains(r)),
            None => given = Some(now.clone()),
        }
        // Everyone has them: an hourly look at a role that still cannot be given.
        if granted && now.iter().all(|r| before.contains(r)) {
            break no;
        }
        if after.is_none() {
            let server = app.http.guild(gid).with_counts(true).await?.model().await?;
            let total = Some(server.approximate_member_count.unwrap_or(0));
            verify_pass::note(&app.pool, g, seen, missed, total).await?;
        }
        let page = crate::permit_sync::members_page(app, gid, after).await?;
        for (i, m) in page.iter().enumerate() {
            if i > 0 && looked.elapsed() >= LOOK_EVERY {
                verify_pass::note(&app.pool, g, seen, missed, None).await?;
                after = Some(page[i - 1].user.id);
                let place = serde_json::json!({"after": after.map(|a| a.to_string()), "seen": seen,
                    "missed": missed, "caught": caught, "given": given});
                walk.keep(app, place).await?;
                looked = std::time::Instant::now();
                walk.turn(app).await?;
                let cfg = app.cfg(gid.get()).await?;
                let still = cfg.verification.enabled && cfg.verification.roles == v.roles;
                // The top of the loop reads all of it again and ends, waits or goes on.
                if !still || crate::protecting::now(app, gid).await?.is_some() {
                    continue 'pages;
                }
            }
            seen += 1;
            let id = m.user.id.get() as i64;
            let has = |r: &Id<RoleMarker>| m.roles.contains(r);
            let wants = if granted {
                m.roles.iter().any(|r| before.contains(&(r.get() as i64)))
            } else {
                !v.roles.iter().any(has)
                    && m.joined_at
                        .is_some_and(|j| since.is_none_or(|s| j.as_micros() < s))
            };
            if m.user.bot || !(wants || half == Some(id)) {
                continue;
            }
            if raiders.contains(&id) {
                caught += 1;
                continue;
            }
            // Read for each member: a quarantine that began since the page was read holds too.
            if crate::permit_sync::now_held(app, g, id).await?
                || limit::waits_for_staff(&app.pool, g, id).await?
            {
                continue;
            }
            given::note_verified(gid, m.user.id);
            let (mut refused, mut gave) = (false, vec![]);
            for role in &roles {
                if has(role) || above.contains(role) {
                    continue;
                }
                let add = app.http.add_guild_member_role(gid, m.user.id, *role);
                let Err(e) = add.reason(STARTED_REASON).await else {
                    gave.push(*role);
                    continue;
                };
                {
                    let e = anyhow::Error::from(e);
                    if !crate::http_err::refused(&e) {
                        // Discord may have given this one too, with the answer lost.
                        gave.push(*role);
                        crate::permit_sync::undo_if_held(app, gid, m.user.id, &gave).await?;
                        after = i.checked_sub(1).map(|p| page[p].user.id).or(after);
                        let place = serde_json::json!({"after": after.map(|a| a.to_string()),
                            "seen": seen - 1, "missed": missed, "caught": caught, "given": given,
                            "half": id});
                        walk.keep(app, place).await?;
                        return Err(e.context("giving a member the verified role"));
                    }
                    // Left meanwhile: nothing is missing.
                    if crate::http_err::gone_any(&e) {
                        continue;
                    }
                    tracing::warn!(?e, %gid, user = %m.user.id, "giving a member the verified role was refused");
                    // Brim's role is too low for this role, so every other member would be refused
                    // too: the rest of the run gives the other roles.
                    match crate::http_err::forbidden_any(&e) {
                        true => above.push(*role),
                        false => refused = true,
                    }
                }
            }
            if !gave.is_empty() {
                crate::permit_sync::undo_if_held(app, gid, m.user.id, &gave).await?;
            }
            // One member Discord refuses holds nobody else back: they are tried again by themselves.
            if refused {
                missed += 1;
                give_later(app, gid, m.user.id).await?;
            }
        }
        if roles.iter().all(|r| above.contains(r)) {
            return stuck(app, gid, &not_given(&no, &above)).await;
        }
        match page.last() {
            Some(m) if page.len() == crate::permit_sync::MEMBER_PAGE => {
                after = Some(m.user.id);
                let place = serde_json::json!({"after": m.user.id.to_string(), "seen": seen,
                    "missed": missed, "caught": caught, "given": given});
                walk.keep(app, place).await?;
                walk.turn(app).await?;
            }
            _ => {
                verify_pass::note(&app.pool, g, seen, missed, None).await?;
                verify_pass::note_raiders(&app.pool, g, caught).await?;
                break no;
            }
        }
    };
    // Verification began again meanwhile, for the members of a later time: the next job is theirs.
    let same: Option<bool> = sqlx::query_scalar(
        "SELECT on_at IS NOT DISTINCT FROM $2 FROM verify_started WHERE guild_id = $1",
    )
    .bind(g)
    .bind(on_at)
    .fetch_optional(&app.pool)
    .await?;
    if same != Some(true) {
        return Ok(());
    }
    // Only the roles that every page gave: one that Brim may give later, or that a save added
    // meanwhile, is still to be given. A deleted role has nobody to give it to.
    let mut given = given.unwrap_or_default();
    given.retain(|r| !above.iter().any(|a| a.get() as i64 == *r));
    given.extend(
        no.iter()
            .filter(|n| n.1 == Why::Gone)
            .map(|n| n.0.get() as i64),
    );
    // Everyone was looked at with these roles: the setup waits for no more than that.
    verify_pass::whole(&app.pool, g, &given).await?;
    let left = !above.is_empty() || no.iter().any(|n| n.1 != Why::Gone);
    sqlx::query(
        "UPDATE verify_started SET granted = true, roles = $2,
                refused = CASE WHEN $3 THEN refused END WHERE guild_id = $1",
    )
    .bind(g)
    .bind(&given)
    .bind(left)
    .execute(&app.pool)
    .await?;
    if left {
        return stuck(app, gid, &not_given(&no, &above)).await;
    }
    Ok(())
}

/// Members a join raid caught (`raid_log`, kept 30 days). A voice raid also logs members who were
/// here long before, so those do not count.
async fn raid_caught(app: &App, gid: Id<GuildMarker>) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT user_id FROM raid_log WHERE guild_id = $1 AND coalesce(code, '') NOT LIKE 'voice-%'",
    )
    .bind(gid.get() as i64)
    .fetch_all(&app.pool)
    .await?)
}

/// The job that gives the roles to one member the grant could not give them to ([`give_one`]).
pub(crate) const GIVE: &str = "verify_give";

async fn give_later(app: &App, gid: Id<GuildMarker>, user: Id<UserMarker>) -> Result<()> {
    let g = gid.get() as i64;
    jobs::cancel_user(&app.pool, g, &[GIVE], user.get(), None).await?;
    let job = serde_json::json!({ "user": user.get() });
    jobs::enqueue(&app.pool, g, GIVE, job, now_secs() + 3600).await?;
    Ok(())
}

/// [`GIVE`]: a member who was here before verification and whom Discord refused a role, tried again
/// each hour. While this job waits the member gets no time limit ([`sweep`]).
pub(crate) async fn give_one(app: &App, gid: Id<GuildMarker>, user: Id<UserMarker>) -> Result<()> {
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    let Some(m) = crate::http_err::member(&app.http, gid, user).await? else {
        return Ok(());
    };
    let since: Option<Option<f64>> = sqlx::query_scalar(
        "SELECT extract(epoch FROM on_at)::float8 FROM verify_started WHERE guild_id = $1",
    )
    .bind(gid.get() as i64)
    .fetch_optional(&app.pool)
    .await?;
    // Left and came back since: they verify as any new member.
    let old = since
        .flatten()
        .is_none_or(|s| m.joined_at.is_some_and(|j| (j.as_secs() as f64) < s));
    if !v.enabled
        || !old
        || m.roles.iter().any(|r| v.roles.contains(r))
        || limit::waits_for_staff(&app.pool, gid.get() as i64, user.get() as i64).await?
    {
        return Ok(());
    }
    if crate::protecting::now(app, gid).await?.is_some()
        || crate::permit_sync::now_held(app, gid.get() as i64, user.get() as i64).await?
    {
        return give_later(app, gid, user).await;
    }
    let (roles, _) = safe_roles(app, gid, v).await?;
    given::note_verified(gid, user);
    let mut gave = vec![];
    for role in &roles {
        let add = app.http.add_guild_member_role(gid, user, *role);
        match add
            .reason(STARTED_REASON)
            .await
            .map_err(anyhow::Error::from)
        {
            Ok(_) => gave.push(*role),
            Err(e) if crate::http_err::refused(&e) => {}
            Err(e) => return Err(e.context("giving a member the verified role")),
        }
    }
    let held = crate::permit_sync::undo_if_held(app, gid, user, &gave).await?;
    match gave.is_empty() || held {
        true => give_later(app, gid, user).await,
        false => Ok(()),
    }
}

/// Why roles were not given, for staff: `no` by Brim's own rule, `above` refused by Discord.
fn not_given(no: &[(Id<RoleMarker>, Why)], above: &[Id<RoleMarker>]) -> String {
    let named = |l: Vec<Id<RoleMarker>>| {
        let l: Vec<String> = l.iter().map(|r| format!("<@&{r}>")).collect();
        l.join(" and ")
    };
    let high = no.iter().filter(|n| n.1 == Why::Above).map(|n| n.0);
    let high: Vec<_> = high.chain(above.iter().copied()).collect();
    let mut why: Vec<String> = no
        .iter()
        .filter(|n| !matches!(n.1, Why::Above | Why::Gone))
        .map(|(r, w)| format!("Brim does not give <@&{r}>: {}.", w.text()))
        .collect();
    if !high.is_empty() {
        why.push(format!("Discord does not let Brim give {}. In Discord, open Server Settings > Roles and drag Brim's role above it.", named(high)));
    }
    match why.is_empty() {
        true => NO_ROLE_WHY.into(),
        false => why.join(" "),
    }
}

/// The grant cannot go on until staff change something, so a retry would only fail again: `why`
/// goes to the verification log once, and the grant looks again in an hour, in silence. A save of
/// the settings looks at once ([`on_saved`]).
async fn stuck(app: &App, gid: Id<GuildMarker>, why: &str) -> Result<()> {
    let g = gid.get() as i64;
    let new: bool = sqlx::query_scalar(
        "UPDATE verify_started v SET refused = $2, refused_at = now()
         FROM (SELECT refused FROM verify_started WHERE guild_id = $1 FOR UPDATE) old
         WHERE v.guild_id = $1 RETURNING old.refused IS DISTINCT FROM $2",
    )
    .bind(g)
    .bind(why)
    .fetch_optional(&app.pool)
    .await?
    .unwrap_or(false);
    jobs::enqueue_once(&app.pool, g, GRANT, now_secs() + 3600).await?;
    // Told already, that new members cannot verify for the same reason ([`no_way_in`]).
    let known: bool = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM config_handled WHERE guild_id = $1 AND verify_closed = $2)",
    )
    .bind(g)
    .bind(why)
    .fetch_one(&app.pool)
    .await?;
    if new && !known {
        let text = format!("Members who were here before verification did not get the verification role. {why} Brim looks again every hour.");
        let log = Log::new("Verification Refused", ALERT)
            .line("Reason", &text)
            .var("reason", &text);
        if let Err(e) = send_log(app, gid.get(), LogKind::Verification, log).await {
            tracing::warn!(?e, "verification refused log failed");
        }
    }
    Ok(())
}

/// Whether the grant stands still until staff change something ([`stuck`]).
pub(crate) async fn stands(app: &App, guild: i64) -> bool {
    let stands = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM verify_started WHERE guild_id = $1 AND refused IS NOT NULL)",
    );
    stands
        .bind(guild)
        .fetch_one(&app.pool)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(?e, guild, "reading if the grant stands still failed");
            false
        })
}

/// A role or Brim's own place changed: a grant that stands still looks again now and not in an hour.
pub(crate) async fn grant_again(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    let g = gid.get() as i64;
    match stands(app, g).await {
        true => jobs::enqueue_once(&app.pool, g, GRANT, now_secs()).await,
        false => Ok(()),
    }
}

pub(crate) async fn quarantined(app: &App, gid: Id<GuildMarker>) -> Result<Vec<i64>> {
    Ok(
        sqlx::query_scalar("SELECT user_id FROM quarantines WHERE guild_id = $1")
            .bind(gid.get() as i64)
            .fetch_all(&app.pool)
            .await?,
    )
}

const STARTED_REASON: &str = "Verification turned on: members already here count as verified";

/// The sweep has something to do: verification is on, gives a role, acts on a fail and every
/// joiner must pass it.
fn sweeps(v: &VerificationCfg) -> bool {
    v.enabled
        && !v.roles.is_empty()
        && v.verify.on_fail != FailAction::Nothing
        && must_verify(&v.verify, false, false)
}

/// Starts the time limit for members who still lack the verified roles where verification was
/// on already (owner decision 2026-11-17: they lose access, get a DM and the time limit). Queued by the
/// dashboard after it makes channels Member-only. Runs only once the first-time grant is done
/// ([`on_saved`]); while one runs it waits. Skips bots, quarantined members, anyone with a
/// permit or Owner, Extra Owner or Trusted Admin, members who have a limit running, members the
/// grant left out (a join raid caught them, or Discord refused them the role: they were here before
/// verification and can verify at any time), and servers where only suspicious joiners must verify.
pub async fn sweep(app: &App, gid: Id<GuildMarker>, walk: &crate::scheduler::Walk) -> Result<()> {
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    if !sweeps(v) {
        return Ok(());
    }
    if walk.after().is_none() && !loses_any(app, gid).await? {
        // Marks the pass as done, when it is not.
        return on_saved(app, gid).await;
    }
    // The grant stands still until staff change something ([`stuck`]): no new look at it from here.
    // One that waits or runs is not asked again: a new ask would start it at the first member.
    let (stands, queued): (bool, bool) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM verify_started WHERE guild_id = $1 AND refused IS NOT NULL),
                EXISTS(SELECT 1 FROM scheduled_jobs WHERE guild_id = $1 AND kind = $2)",
    )
    .bind(gid.get() as i64)
    .bind(GRANT)
    .fetch_one(&app.pool)
    .await?;
    if stands {
        jobs::enqueue_once(&app.pool, gid.get() as i64, SWEEP, now_secs() + 3600).await?;
        return Ok(());
    }
    if !queued {
        on_saved(app, gid).await?;
    }
    // The grant first: who verified before must hold every role verification gives now.
    let state: Option<(bool, Option<Vec<i64>>)> =
        sqlx::query_as("SELECT granted, roles FROM verify_started WHERE guild_id = $1")
            .bind(gid.get() as i64)
            .fetch_optional(&app.pool)
            .await?;
    match state {
        Some((true, Some(r))) if ids(&v.roles).iter().all(|x| r.contains(x)) => {}
        Some(_) => {
            // The grant is still giving the roles: look again later.
            jobs::enqueue_once(&app.pool, gid.get() as i64, SWEEP, now_secs() + 600).await?;
            return Ok(());
        }
        None => return Ok(()),
    }
    let mut held = quarantined(app, gid).await?;
    held.extend(raid_caught(app, gid).await?);
    let running: Vec<i64> = sqlx::query_scalar(
        "SELECT (payload->>'user')::bigint FROM scheduled_jobs WHERE guild_id = $1 AND kind = ANY($2)",
    )
    .bind(gid.get() as i64)
    .bind(vec![DEADLINE, GIVE])
    .fetch_all(&app.pool)
    .await?;
    let owner = app.guild_info(gid).await?.owner;
    let now = now_secs();
    let mut sent = 0;
    let mut after = walk.after();
    loop {
        // Looked at again for each page: turned off meanwhile ends the sweep.
        let cfg = app.cfg(gid.get()).await?;
        let v = &cfg.verification;
        if !sweeps(v) {
            return Ok(());
        }
        // No time limits and reminders while Brim protects the server (owner decision
        // 2026-12-09, Q42): the sweep goes on from this page when it ends.
        if crate::protecting::now(app, gid).await?.is_some() {
            return walk.wait(app).await;
        }
        let page = crate::permit_sync::members_page(app, gid, after).await?;
        for m in &page {
            let id = m.user.id.get() as i64;
            if m.user.bot
                || held.contains(&id)
                || running.contains(&id)
                || m.roles.iter().any(|r| v.roles.contains(r))
            {
                continue;
            }
            let level =
                permits::resolve(&app.pool, gid.get() as i64, owner.get() as i64, id, false)
                    .await?;
            if level != Level::None {
                continue;
            }
            // One reminder per member, paced (Q42): the time limit starts at the reminder.
            let remind = now + sent / REMINDS_PER_SEC;
            sent += 1;
            let timeout = m.communication_disabled_until.map(|t| t.as_secs());
            let g = gid.get() as i64;
            let time = (remind, v.verify.time_limit_ms / 1000);
            limit::start(&app.pool, g, m.user.id, time, timeout).await?;
            let job = serde_json::json!({ "user": m.user.id.get() });
            jobs::enqueue(&app.pool, g, REMIND, job, remind).await?;
        }
        match page.last() {
            Some(m) if page.len() == crate::permit_sync::MEMBER_PAGE => {
                after = Some(m.user.id);
                walk.done_to(app, m.user.id).await?;
            }
            _ => return Ok(()),
        }
    }
}

const SWEEP: &str = "verify_sweep";

/// The sweep's reminder DM to one member ([`remind`]).
pub(crate) const REMIND: &str = "verify_remind";
/// Reminder DMs a sweep sends per second at most: a mass DM in one burst can get the bot flagged.
const REMINDS_PER_SEC: i64 = 2;

/// Sends the sweep's reminder DM to a member who still has to verify. During a raid none is sent:
/// the reminder and the member's time limit wait 5 minutes and try again.
pub(crate) async fn remind(
    app: &App,
    gid: Id<GuildMarker>,
    job: &brim_core::jobs::Job,
) -> Result<()> {
    use brim_core::protect::Why;
    let user = Id::new(crate::scheduler::need(&job.payload, "user")?);
    if crate::protecting::now(app, gid).await? == Some(Why::Raid) {
        limit::later(&app.pool, gid.get() as i64, user.get(), 300).await?;
        jobs::retry(&app.pool, job.id, 300, false).await?;
        return Err(crate::channel_push::Held.into());
    }
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    if !v.enabled {
        return Ok(());
    }
    // Gone, or verified since the sweep: no reminder.
    let Some(m) = crate::http_err::member(&app.http, gid, user).await? else {
        return Ok(());
    };
    if m.roles.iter().any(|r| v.roles.contains(r)) {
        return Ok(());
    }
    let server = guild_name(app, gid).await;
    let time = period(v.verify.time_limit_ms);
    let penalty = match v.verify.on_fail {
        FailAction::Quarantine => "quarantined",
        _ => "removed from the server",
    };
    let vars = [
        ("guild.name", server.as_str()),
        ("time", time.as_str()),
        ("penalty", penalty),
    ];
    crate::reply::dm_msg(app, Some(gid), user, "dm.verify_reminder", &vars, &[]).await;
    Ok(())
}

/// How long at least the time limits wait while nobody can verify, and when Brim looks again.
const CLOSED_WAIT: i64 = 600;
/// The job that looks again ([`no_way_in`]).
pub(crate) const LOOK: &str = "verify_look";

/// Whether members can verify now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Way {
    /// The button works for who sees it ([`panel::seen_by`]).
    Open,
    /// Nobody can, or only since a moment ago.
    Shut,
}

/// Whether members can verify now: a role that Brim may give, and the Verify button in the
/// verification channel. A button or channel that is gone is made again first. While they cannot,
/// or new members do not see the channel, staff are told why once, the Overview shows it, and
/// Brim looks again every 10 minutes. When they can again, every time limit starts again. Runs at a
/// time limit, at each start and save, and when the button, a role or the channel changed.
pub(crate) async fn no_way_in(app: &App, gid: Id<GuildMarker>) -> Result<Way> {
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    let g = gid.get() as i64;
    if !v.enabled {
        // Else the Overview says it again when verification is turned on.
        open_again(app, g).await?;
        let kinds = [GRANT, SWEEP, LOOK, given::CATCH_UP];
        crate::scheduler::solved(app, g, &kinds, &serde_json::Value::Null).await;
        limit::drop_all(&app.pool, g).await?;
        return Ok(Way::Open);
    }
    let limit = v.verify.time_limit_ms / 1000;
    let (roles, no, _) = crate::give_role::allowed(app, gid, &v.roles, For::Verification).await?;
    let mut way = Way::Shut;
    let why = match roles.is_empty() {
        true => Some(not_given(&no, &[])),
        false => match panel::look(app, gid).await {
            // Made again a moment ago after nobody could verify: it may be deleted again, so only a
            // later look that still finds it ends that.
            Ok(found) if is_closed(app, g).await? && (found == panel::Look::New || panel::made_lately(gid)) => {
                look_again(app, g, limit).await?;
                return Ok(Way::Shut);
            }
            Ok(panel::Look::There) => None,
            // Posting it moved the time limits.
            Ok(panel::Look::New) => return Ok(Way::Shut),
            Ok(panel::Look::Hidden) => {
                way = Way::Open;
                Some(hidden_why(app, gid).await?.into())
            }
            Ok(panel::Look::Not(why)) => Some(why.into()),
            Err(e) if crate::http_err::refused(&e) => Some(format!(
                "Discord refused the Verify button or its channel: {}. Give Brim's role Manage Channels, and View Channel, Send Messages, Embed Links and Read Message History in the verification channel.",
                crate::http_err::why(&e)
            )),
            Err(e) => return Err(e),
        },
    };
    let Some(why) = why else {
        if !open_again(app, g).await? {
            return Ok(Way::Open);
        }
        limit::again(&app.pool, Who::Server(g), Some(limit)).await?;
        return Ok(Way::Shut);
    };
    match way {
        // Some members may see it all the same: each limit asks for its own member.
        Way::Open => jobs::enqueue_once(&app.pool, g, LOOK, now_secs() + CLOSED_WAIT).await?,
        Way::Shut => look_again(app, g, limit).await?,
    }
    // Told once; not when the grant to the old members told the same ([`stuck`]).
    let new: Option<bool> = sqlx::query_scalar(
        "INSERT INTO config_handled AS c (guild_id, verify_closed) VALUES ($1, $2)
         ON CONFLICT (guild_id) DO UPDATE SET verify_closed = $2
         WHERE c.verify_closed IS DISTINCT FROM $2
         RETURNING NOT EXISTS (SELECT 1 FROM verify_started WHERE guild_id = $1 AND refused = $2)",
    )
    .bind(g)
    .bind(&why)
    .fetch_optional(&app.pool)
    .await?;
    if new == Some(true) && ![LOCKED, SETUP].contains(&why.as_str()) {
        let text = format!("New members cannot verify now. {why} Until then Brim removes nobody for not verifying in time.");
        let log = Log::new("Verification Refused", ALERT)
            .line("Reason", &text)
            .var("reason", &text);
        if let Err(e) = send_log(app, gid.get(), LogKind::Verification, log).await {
            tracing::warn!(?e, "verification refused log failed");
        }
    }
    Ok(way)
}

const HIDDEN: &str = "New members do not see the verification channel. Give @everyone View Channel and Read Message History there.";
// These two end by themselves, so staff get no log.
const LOCKED: &str = "The server is locked, and the lock hides the verification channel.";
const SETUP: &str =
    "Setup is working on this server, and new members do not see the verification channel yet.";

/// Why new members do not see the channel.
async fn hidden_why(app: &App, gid: Id<GuildMarker>) -> Result<&'static str> {
    let locks = brim_automod::store::locks(&app.pool, gid.get()).await?;
    if locks
        .iter()
        .any(|l| l.kind.as_ref().is_some_and(|k| k.covers().0))
    {
        return Ok(LOCKED);
    }
    match brim_core::setup_run::going(&app.pool, gid.get() as i64).await? {
        true => Ok(SETUP),
        false => Ok(HIDDEN),
    }
}

/// Nobody can verify: Brim looks again soon, though no time limit may run, and the limits start
/// again at each look until members can.
async fn look_again(app: &App, g: i64, limit: i64) -> Result<()> {
    jobs::enqueue_once(&app.pool, g, LOOK, now_secs() + CLOSED_WAIT).await?;
    let limit = Some(limit.max(CLOSED_WAIT));
    Ok(limit::again(&app.pool, Who::Server(g), limit).await?)
}

/// Whether Brim noted that nobody can verify.
async fn is_closed(app: &App, g: i64) -> Result<bool> {
    let closed = sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM config_handled WHERE guild_id = $1 AND verify_closed IS NOT NULL)",
    );
    Ok(closed.bind(g).fetch_one(&app.pool).await?)
}

/// True when nobody could verify until now.
async fn open_again(app: &App, g: i64) -> Result<bool> {
    let was = sqlx::query(
        "UPDATE config_handled SET verify_closed = NULL
         WHERE guild_id = $1 AND verify_closed IS NOT NULL",
    )
    .bind(g)
    .execute(&app.pool)
    .await?;
    Ok(was.rows_affected() > 0)
}

/// The time limit of a member ran out: applies the fail action when [`limit::judge`] lets it.
pub async fn deadline(app: &App, gid: Id<GuildMarker>, job: &jobs::Job) -> Result<()> {
    let user = Id::new(crate::scheduler::need(&job.payload, "user")?);
    // Nobody can press a button now. The limits move on when the connection is back.
    if crate::gap::lost(gid) {
        jobs::retry(&app.pool, job.id, 30, false).await?;
        return Err(crate::channel_push::Held.into());
    }
    let next = limit::judge(app, gid, job).await.unwrap_or_else(|e| {
        tracing::warn!(?e, %gid, %user, "judging a verification time limit failed, it starts again");
        Next::From(now_secs(), None)
    });
    let member = match next {
        Next::Done => return Ok(()),
        Next::Remove(m) => m,
        Next::From(from, paused) => {
            limit::put(app, gid, job, from, paused).await?;
            return Err(crate::channel_push::Held.into());
        }
        Next::Staff => {
            limit::put_staff(app, job).await?;
            return Err(crate::channel_push::Held.into());
        }
    };
    if crate::gap::lost(gid) || !limit::unmoved(app, job).await? {
        jobs::release(&app.pool, &[job.id]).await?;
        return Err(crate::channel_push::Held.into());
    }
    match remove(app, gid, user, &member).await {
        // Discord did not answer, so the button did not work either.
        Err(e) if crate::http_err::outage(&e) => {
            tracing::warn!(?e, %gid, %user, "removing a member who did not verify failed, the limit starts again");
            limit::put(app, gid, job, now_secs(), None).await?;
            Err(crate::channel_push::Held.into())
        }
        r => r,
    }
}

/// The fail action for a member who did not verify in time.
async fn remove(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    member: &twilight_model::guild::Member,
) -> Result<()> {
    let cfg = app.cfg(gid.get()).await?;
    let v = &cfg.verification;
    let reason = audit_reason(&v.verify);
    let (mut dm_failed, mut banned) = (false, false);
    match v.verify.on_fail {
        FailAction::Nothing => return Ok(()),
        FailAction::Kick => {
            // The third time out in a day bans for 7 days instead (owner decision 11-17).
            // Counted only once the removal worked, so a retried job does not count twice.
            let key = (gid.get(), user.get());
            let ban = recent(app, key, 86_400_000).await? + 1 >= BAN_AFTER;
            // A banned member gets the invite when the ban ends: Discord invites last 7 days at most.
            let link = if ban {
                None
            } else {
                retry_invite(app, gid, v).await
            };
            let server = guild_name(app, gid).await;
            let rows: Vec<Component> = link
                .into_iter()
                .map(|l| row(crate::welcome::link("Join again", l)))
                .collect();
            let (dm_key, vars) = timed_out_msg(&server, !rows.is_empty(), ban);
            let dm = crate::reply::dm_msg(app, Some(gid), user, dm_key, &vars, &rows);
            let act = async {
                if ban {
                    // Queued first, so a restart right after the ban cannot make it permanent.
                    let at = now_secs() + BAN_SECS;
                    let job = serde_json::json!({"user": user.get(), "verify_retry": true});
                    let job = jobs::enqueue(&app.pool, gid.get() as i64, "unban", job, at).await?;
                    let call = app.http.create_ban(gid, user).reason(BAN_REASON);
                    if let Err(e) = counted(app, gid.get(), Punish::Ban, call).await {
                        jobs::finish(&app.pool, job).await?;
                        return Err(e);
                    }
                    crate::scheduler::forget_jobs(
                        app,
                        gid,
                        user.get(),
                        crate::scheduler::BANNED,
                        Some(job),
                    )
                    .await;
                } else {
                    let kick = app.http.remove_guild_member(gid, user);
                    let call = async {
                        match reason {
                            Some(r) => kick.reason(r).await,
                            None => kick.await,
                        }
                    };
                    counted(app, gid.get(), Punish::Kick, call).await?;
                }
                anyhow::Ok(())
            };
            let (told, done) = crate::reply::dm_and_act(true, Some(dm), act).await;
            done?;
            // The removal is done: a failed write must not fail the job, which would remove again.
            if let Err(e) = record(app, key).await {
                tracing::warn!(?e, "recording a verification time out failed");
            }
            dm_failed = told == crate::reply::DmOutcome::Failed;
            banned = ban;
        }
        FailAction::Ban => {
            let server = guild_name(app, gid).await;
            let note = crate::appeals::note(&cfg.appeals, &cfg.misc.ban_appeal_message, gid);
            let note = note.as_deref().unwrap_or_default();
            let (dm_key, vars) = banned_msg(&server, note);
            // The appeal note goes out also with a server's own text that does not show it.
            let dm = crate::reply::dm_msg_with(app, Some(gid), user, dm_key, &vars, note, &[]);
            let ban = app.http.create_ban(gid, user);
            let call = async {
                match reason {
                    Some(r) => ban.reason(r).await,
                    None => ban.await,
                }
            };
            let act = counted(app, gid.get(), Punish::Ban, call);
            let (told, done) = crate::reply::dm_and_act(true, Some(dm), act).await;
            done?;
            crate::scheduler::forget_jobs(app, gid, user.get(), crate::scheduler::BANNED, None)
                .await;
            dm_failed = told == crate::reply::DmOutcome::Failed;
        }
        FailAction::Quarantine => {
            let kind = crate::antinuke::Kind::Deadline;
            crate::antinuke::quarantine_as(app, gid, user, reason, kind).await?
        }
    }
    let outcome = if banned {
        format!("Banned for 7 days ({BAN_REASON})")
    } else {
        format!("{:?}", v.verify.on_fail)
    };
    let done = if banned { "Ban" } else { &outcome };
    count(app, gid, "verify_timed_out", done, 1);
    let dm_note = if dm_failed {
        " (their DMs are closed, so the \"Timed out\" message did not arrive)"
    } else {
        ""
    };
    keep(
        app,
        gid,
        user.get(),
        "not_verified",
        &format!("{outcome}{dm_note}"),
    )
    .await;
    let log = not_verified_log(&member.user, &outcome, dm_note);
    // The punishment is done: a failed log must not fail the job, which would punish again.
    if let Err(e) = send_log(app, gid.get(), LogKind::Verification, log).await {
        tracing::warn!(?e, "verification deadline log failed");
    }
    Ok(())
}

pub(crate) fn ephemeral(
    kind: InteractionResponseType,
    content: Option<&str>,
) -> InteractionResponse {
    InteractionResponse {
        kind,
        data: Some(InteractionResponseData {
            content: content.map(Into::into),
            flags: Some(MessageFlags::EPHEMERAL),
            ..Default::default()
        }),
    }
}

/// Time outs in one day that make the next removal a 7-day ban instead of a kick.
const BAN_AFTER: usize = 3;
const BAN_SECS: i64 = 7 * 86_400;
const BAN_REASON: &str = "Timed out of verification 3 times in 24 hours";

/// Retry invites one server creates per hour at most, so a wave of joiners that never verify
/// cannot fill the server's invite cap.
const INVITES_PER_HOUR: usize = 20;
/// The `verify_timeouts` user of a server's retry invites (user ids are never 0).
const INVITES: u64 = 0;

/// The `verify_timeouts` rows of `key` younger than `window` ms. Stored, so a restart keeps them.
async fn recent(app: &App, key: (u64, u64), window: i64) -> Result<usize> {
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM verify_timeouts
         WHERE guild_id = $1 AND user_id = $2 AND at > now() - make_interval(secs => $3)",
    )
    .bind(key.0 as i64)
    .bind(key.1 as i64)
    .bind(window as f64 / 1000.0)
    .fetch_one(&app.pool)
    .await?;
    Ok(n as usize)
}

/// Records one time out (or, for user [`INVITES`], one retry invite) and drops the server's rows
/// older than a day.
async fn record(app: &App, key: (u64, u64)) -> Result<()> {
    let g = key.0 as i64;
    sqlx::query(
        "DELETE FROM verify_timeouts WHERE guild_id = $1 AND at < now() - interval '1 day'",
    )
    .bind(g)
    .execute(&app.pool)
    .await?;
    sqlx::query("INSERT INTO verify_timeouts (guild_id, user_id) VALUES ($1, $2)")
        .bind(g)
        .bind(key.1 as i64)
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// A single-use invite to the verification channel, valid one day, for a member removed for not
/// verifying in time. None during a lock or a join raid, with no verification channel, or when
/// Discord refuses.
async fn retry_invite(app: &App, gid: Id<GuildMarker>, v: &VerificationCfg) -> Option<String> {
    // A failed read counts as a lock: no invite.
    let held = crate::protecting::now_or_doubt(app, gid).await.is_some();
    let ch = v.channel.filter(|_| !held && v.enabled)?;
    // A stored id from before the save-time checks may name another server's channel.
    if !app.guild_info(gid).await.ok()?.channels.contains(&ch) {
        tracing::warn!(%gid, %ch, "verification channel is not in this server, no retry invite");
        return None;
    }
    // A failed read counts as full: no invite.
    if recent(app, (gid.get(), INVITES), 3_600_000)
        .await
        .unwrap_or(INVITES_PER_HOUR)
        >= INVITES_PER_HOUR
    {
        return None;
    }
    let made = app
        .http
        .create_invite(ch)
        .unique(true)
        .temporary(false)
        .max_age(86_400)
        .max_uses(1)
        .reason("Verification timed out: invite to try again")
        .await;
    let code = crate::http_err::best_effort(made, "verification retry invite")?
        .model()
        .await
        .ok()?
        .code;
    if let Err(e) = record(app, (gid.get(), INVITES)).await {
        tracing::warn!(?e, "recording a verification retry invite failed");
    }
    Some(format!("https://discord.gg/{code}"))
}

/// Whether the ban on `user` is still the verification time-out ban. A ban staff put on top in
/// Discord (another reason) must not be lifted by the time-out unban.
pub async fn still_timeout_ban(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
) -> Result<bool> {
    match app.http.ban(gid, user).await {
        Ok(b) => Ok(b.model().await?.reason.as_deref() == Some(BAN_REASON)),
        Err(e) if crate::http_err::gone(&e) => Ok(false),
        Err(e) => Err(e.into()),
    }
}

/// The unban after a verification time-out ban: DMs a fresh invite, valid 24 hours from now.
pub async fn retry_after_ban(app: &App, gid: Id<GuildMarker>, user: Id<UserMarker>) {
    let Ok(cfg) = app.cfg(gid.get()).await else {
        return;
    };
    let Some(link) = retry_invite(app, gid, &cfg.verification).await else {
        return;
    };
    let server = guild_name(app, gid).await;
    let rows = [row(crate::welcome::link("Join again", link))];
    let vars = [("guild.name", server.as_str())];
    crate::reply::dm_msg(app, Some(gid), user, "verify.ban_ended", &vars, &rows).await;
}

/// The key and variables of the DM a member gets before the removal for not verifying in time.
/// `ban`: the 7-day ban of the third time.
pub(crate) fn timed_out_msg(
    server: &str,
    link: bool,
    ban: bool,
) -> (&'static str, [(&str, &str); 3]) {
    if ban {
        let length = " 3 times in 24 hours, so you were banned for 7 days";
        let next = "When the ban ends, Brim sends you a new invite here, valid for 24 hours.";
        let vars = [("guild.name", server), ("ban", length), ("next", next)];
        return ("verify.banned", vars);
    }
    let again = if link {
        "Use the button below to join again and verify. The invite works once, for 24 hours."
    } else {
        "Ask the server for a new invite to try again."
    };
    let vars = [("guild.name", server), ("again", again), ("", "")];
    ("verify.kicked", vars)
}

/// [`timed_out_msg`] for the fail action Ban, which has no end. `appeal`: the appeal note or "".
fn banned_msg<'a>(
    server: &'a str,
    appeal: &'a str,
) -> (&'static str, [(&'static str, &'a str); 3]) {
    let vars = [
        ("guild.name", server),
        ("ban", ", so you were banned"),
        ("next", appeal),
    ];
    ("verify.banned", vars)
}

/// The default pass message (dashboard preview).
pub(crate) fn passed_embed(server: &str) -> Embed {
    crate::reply::bot_embed("verify.passed", None, &[("guild.name", server)])
}

/// An ephemeral answer with the text and embeds of a short reply.
fn said_reply(s: crate::reply::Said) -> InteractionResponse {
    let mut r = ephemeral(
        InteractionResponseType::ChannelMessageWithSource,
        Some(&s.text).filter(|t| !t.is_empty()).map(String::as_str),
    );
    if let Some(d) = r.data.as_mut() {
        d.embeds = Some(s.embeds);
    }
    r
}

pub(crate) fn embed_reply(embed: Embed) -> InteractionResponse {
    InteractionResponse {
        kind: InteractionResponseType::ChannelMessageWithSource,
        data: Some(InteractionResponseData {
            embeds: Some(vec![embed]),
            flags: Some(MessageFlags::EPHEMERAL),
            ..Default::default()
        }),
    }
}

pub(crate) fn web_link(gid: Id<GuildMarker>) -> InteractionResponse {
    let base = std::env::var("DASHBOARD_URL").unwrap_or_default();
    let mut r = ephemeral(
        InteractionResponseType::ChannelMessageWithSource,
        Some("The dashboard URL is not configured, ask the server staff."),
    );
    if let (Some(d), false) = (r.data.as_mut(), base.is_empty()) {
        d.content = Some("Open the page to verify.".into());
        d.components = Some(vec![row(Component::Button(Button {
            id: None,
            custom_id: None,
            disabled: false,
            emoji: None,
            label: Some("Verify on the website".into()),
            style: ButtonStyle::Link,
            url: Some(format!("{}/verify/{gid}", base.trim_end_matches('/'))),
            sku_id: None,
        }))]);
    }
    r
}

/// The verification roles Brim may hand out (`give_role`). Verifying is open to anyone, so it
/// never hands out a permit role or one with kick/ban/admin-like rights, whoever put that role in
/// the config.
async fn safe_roles(
    app: &App,
    gid: Id<GuildMarker>,
    v: &VerificationCfg,
) -> Result<(
    Vec<Id<RoleMarker>>,
    std::sync::Arc<crate::hierarchy::GuildInfo>,
)> {
    let (ok, _, info) = crate::give_role::allowed(app, gid, &v.roles, For::Verification).await?;
    Ok((ok, info))
}

/// True when verification has a role Brim may give ([`grant`] refuses otherwise).
pub(crate) async fn has_safe_role(
    app: &App,
    gid: Id<GuildMarker>,
    v: &VerificationCfg,
) -> Result<bool> {
    Ok(!safe_roles(app, gid, v).await?.0.is_empty())
}

/// Hands out the verification roles; a member quarantined on join leaves quarantine.
pub(crate) async fn grant(
    app: &App,
    gid: Id<GuildMarker>,
    user: Id<UserMarker>,
    v: &VerificationCfg,
) -> Result<()> {
    let (roles, info) = safe_roles(app, gid, v).await?;
    // Nothing safe to give: refused before any change, or "replace roles" and a join quarantine
    // would take every role and give none back.
    if roles.is_empty() {
        keep(app, gid, user.get(), "refused", NO_ROLE_WHY).await;
        let log = Log::new("Verification Refused", ALERT)
            .user("Member", user.get())
            .line("Reason", NO_ROLE_WHY)
            .var("member", &brim_logging::embed::user(user.get()))
            .var("reason", NO_ROLE_WHY);
        if let Err(e) = send_log(app, gid.get(), LogKind::Verification, log).await {
            tracing::warn!(?e, "verification refused log failed");
        }
        anyhow::bail!(NO_ROLE);
    }
    let roles_given = roles.clone();
    // Before the roles land: the other-bot check must not take back what Brim gives.
    given::note_verified(gid, user);
    // A join quarantine ends whatever "quarantine on join" says now: it may have been switched
    // off since they joined.
    let join = crate::antinuke::quarantine_kind(app, gid, user).await? == Some(true);
    if v.verify.replace_roles || join {
        let member = app.http.guild_member(gid, user).await?.model().await?;
        let roles = crate::antinuke::role_list(roles, &member.roles, |r| info.managed.contains(r));
        app.http
            .update_guild_member(gid, user)
            .roles(&roles)
            .await?;
    } else {
        for r in &roles {
            app.http.add_guild_member_role(gid, user, *r).await?;
        }
    }
    // A quarantine that is not verification's and began while the roles were given: they go again.
    if crate::antinuke::quarantine_kind(app, gid, user).await? == Some(false) {
        let took = crate::permit_sync::undo_if_held(app, gid, user, &roles_given);
        took.await?;
        anyhow::bail!(QUARANTINED);
    }
    if join {
        sqlx::query("DELETE FROM quarantines WHERE guild_id = $1 AND user_id = $2 AND on_join")
            .bind(gid.get() as i64)
            .bind(user.get() as i64)
            .execute(&app.pool)
            .await?;
    }
    if let Err(e) = limit::waits_no_more(&app.pool, gid, user).await {
        tracing::warn!(?e, "ending the wait of a member who passed failed");
    }
    // After the roles are set and the join quarantine is gone, so neither wipes the restored roles.
    give_held_back(app, gid, user).await;
    keep(app, gid, user.get(), "passed", "").await;
    if let Ok(u) = async { anyhow::Ok(app.http.user(user).await?.model().await?) }.await {
        let log = passed_log(&u);
        if let Err(e) = send_log(app, gid.get(), LogKind::Verification, log).await {
            tracing::warn!(?e, "verification log failed");
        }
    }
    Ok(())
}

/// "name's Verification Result:" log.
fn result_log(u: &User, color: u32, status: &str) -> Log {
    let created = format!("<t:{}:F>", account_created_ms(u.id.get()) / 1000);
    Log::new(&format!("{}'s Verification Result:", u.name), color)
        .thumbnail(u)
        .user("Member", u.id.get())
        .line("Creation", &created)
        .field("Status:", status)
        .var("member.username", &u.name)
        .var("member.id", &u.id.to_string())
        .var("member.created_at", &created)
}

/// The result log of a member who passed.
pub(crate) fn passed_log(u: &User) -> Log {
    let status = format!("{YES} <@{}> has passed verification successfully.", u.id);
    result_log(u, DONE, &status).entry("log.verification.passed")
}

/// The result log of a member who did not verify in time.
pub(crate) fn not_verified_log(u: &User, outcome: &str, dm_note: &str) -> Log {
    let status = format!(
        "{NO} <@{}> did not verify in time: **{outcome}**{dm_note}",
        u.id
    );
    result_log(u, ALERT, &status)
        .entry("log.verification.not_verified")
        .var("outcome", outcome)
        .var("dm_note", dm_note)
}

pub(crate) use brim_automod::captcha::new_captcha;

/// [`new_captcha`] off the async threads, as the dashboard draws its images: a drawing takes some
/// milliseconds of CPU, and a raid brings hundreds of Verify clicks at once.
pub(crate) async fn draw_captcha(c: &brim_automod::join::CaptchaCfg) -> (String, Vec<u8>) {
    let c = c.clone();
    tokio::task::spawn_blocking(move || new_captcha(&c))
        .await
        .expect("drawing a captcha panicked")
}

/// Wrong answers one captcha takes before it is dropped.
const MAX_TRIES: u8 = 3;

/// A sum a member types; no image, so screen readers and slow connections cope. Returns (question, answer).
pub(crate) fn new_sum() -> (String, String) {
    use std::hash::{BuildHasher, Hasher};
    let r = std::collections::hash_map::RandomState::new()
        .build_hasher()
        .finish();
    let (a, b) = (r % 9 + 1, (r >> 8) % 9 + 1);
    (format!("What is {a} + {b}?"), (a + b).to_string())
}

/// Which guild a verify interaction belongs to; DM ones carry it in the custom id.
fn guild_of(i: &Interaction, id: &str) -> Option<Id<GuildMarker>> {
    i.guild_id.or_else(|| {
        id.rsplit(':')
            .next()?
            .parse()
            .ok()
            .and_then(Id::new_checked)
    })
}

pub(crate) const PROMPT: &str = "Please type the captcha below to be able to access this server!";
/// Tips for reading the captcha picture: in the Help answer, so the challenge stays short.
const NOTES: &str = "\n\n**Additional Notes:**\n› Type out the traced colored characters from left to right.\n› Ignore the decoy characters spread-around.\n› You don't have to respect characters cases (upper/lower case)!";

pub(crate) fn challenge_embed(body: &str, png: bool, limit_ms: i64) -> Embed {
    let mut e = EmbedBuilder::new()
        .color(GREEN)
        .title(format!(
            "{} Hello! Are you human? Let's find out!",
            brim_logging::emoji::CAPTCHA
        ))
        .description(format!("```\n{body}\n```"))
        .footer(EmbedFooterBuilder::new(format!(
            "Verification Period: {}",
            period(limit_ms)
        )));
    if let (true, Ok(img)) = (png, ImageSource::attachment("captcha.png")) {
        e = e.image(img);
    }
    e.build()
}

/// Swaps the captcha image in the member's ephemeral message every `every` ms until it is
/// solved, expires or the interaction token runs out (15 minutes).
async fn regenerate(
    app: &App,
    client: &twilight_http::client::InteractionClient<'_>,
    token: &str,
    key: (u64, u64),
    expires: i64,
    every: i64,
    v: &VerifyCfg,
) {
    let stop = expires.min(now_secs() * 1000 + 14 * 60_000);
    loop {
        tokio::time::sleep(std::time::Duration::from_millis(every as u64)).await;
        let (code, png) = draw_captcha(&v.captcha).await;
        let live = {
            let mut codes = app.captchas.lock().unwrap();
            // A newer Verify click replaces the entry (new expiry): this message is then stale.
            let live = now_secs() * 1000 < stop && codes.get(&key).is_some_and(|e| e.1 == expires);
            if live {
                codes.get_mut(&key).unwrap().0 = code;
            }
            live
        };
        let embeds = [challenge_embed(PROMPT, true, v.time_limit_ms)];
        let file = [Attachment::from_bytes("captcha.png".into(), png, 1)];
        let enter = [row(button("Answer", &format!("{ENTER}{}", key.0)))];
        if !live
            || client
                .update_response(token)
                .embeds(Some(&embeds))
                .attachments(&file)
                .components(Some(&enter))
                .await
                .is_err()
        {
            return;
        }
    }
}

/// The text a member typed, wherever the modal nests the input.
pub(crate) fn typed_text(c: &ModalInteractionComponent) -> Option<String> {
    match c {
        ModalInteractionComponent::TextInput(t) => Some(t.value.clone()),
        ModalInteractionComponent::ActionRow(r) => r.components.iter().find_map(typed_text),
        ModalInteractionComponent::Label(l) => typed_text(&l.component),
        _ => None,
    }
}

/// Handles the verify button, the "enter code" button and the code modal. Returns false for other interactions.
pub async fn handle(app: &App, i: &Interaction) -> Result<bool> {
    let id = match &i.data {
        Some(InteractionData::MessageComponent(c)) => c.custom_id.as_str(),
        Some(InteractionData::ModalSubmit(m)) => m.custom_id.as_str(),
        _ => return Ok(false),
    };
    if !id.starts_with("verify:") {
        return Ok(false);
    }
    let (Some(gid), Some(u)) = (guild_of(i, id), i.author()) else {
        return Ok(false);
    };
    let user = u.id;
    let client = app.http.interaction(Id::new(app.me.get()));
    let reply = |text: &'static str| {
        ephemeral(
            InteractionResponseType::ChannelMessageWithSource,
            Some(text),
        )
    };
    match &i.data {
        Some(InteractionData::MessageComponent(c)) if c.custom_id == HELP => {
            let cfg = app.cfg(gid.get()).await?;
            let stored = crate::reply::stored_msg(app, gid, "verify.help").await;
            let help = help(&cfg.verification, stored);
            client.create_response(i.id, &i.token, &help).await?;
            Ok(true)
        }
        Some(InteractionData::MessageComponent(c))
            if c.custom_id == START || c.custom_id == ACCEPT =>
        {
            let cfg = app.cfg(gid.get()).await?;
            let member = i.member.as_ref();
            let has_role =
                member.is_some_and(|m| m.roles.iter().any(|r| cfg.verification.roles.contains(r)));
            // Same cured names as Join Gate, or a member it found suspicious skips the captcha here.
            let name = crate::joingate::names(&[Some(&u.name), u.global_name.as_ref()]);
            let joiner = brim_automod::join::Joiner {
                id: u.id.get(),
                name: &name,
                has_avatar: u.avatar.is_some(),
                ..Default::default()
            };
            let now = now_secs() * 1000;
            let min_age = cfg.joingate.min_age_ms();
            let suspicious =
                brim_automod::join::is_suspicious(&joiner, &cfg.joingate, min_age, now);
            let raid = app
                .raids
                .lock()
                .unwrap()
                .get(&gid.get())
                .is_some_and(|r| r.active(now));
            // Owners are immune and never need to verify.
            if matches!(cfg.verification.verify.mode, VerifyMode::Web) {
                let owner = app.guild_info(gid).await?.owner;
                if matches!(
                    app.level(gid, owner, user).await?,
                    brim_core::permits::Level::Owner | brim_core::permits::Level::ExtraOwner
                ) {
                    // Made EO while held in a join quarantine: release them.
                    if crate::antinuke::quarantine_kind(app, gid, user).await? == Some(true) {
                        let defer = InteractionResponseType::DeferredChannelMessageWithSource;
                        client
                            .create_response(i.id, &i.token, &ephemeral(defer, None))
                            .await?;
                        let t = match grant(app, gid, user, &cfg.verification).await {
                            Ok(()) => "The server owner and extra owners do not verify: Brim ended your join quarantine.".to_string(),
                            Err(e) => grant_failed(&e),
                        };
                        client.update_response(&i.token).content(Some(&t)).await?;
                        return Ok(true);
                    }
                    let t = "The server owner and extra owners do not verify; nothing is needed from you.";
                    client.create_response(i.id, &i.token, &reply(t)).await?;
                    return Ok(true);
                }
            }
            let mut step = decide(&cfg.verification, raid, suspicious, has_role);
            // The interaction user has no spammer bit (twilight drops it): ask Discord, only when
            // the answer would turn a Grant into a challenge.
            if let Some(flagged) = flagged_step(&cfg.verification, raid, suspicious, has_role) {
                if spammer(app, gid, user).await {
                    step = flagged;
                }
            }
            // No new challenge for who is on hold: passing it would not let them in.
            let waits = limit::waits_for_staff(&app.pool, gid.get() as i64, user.get() as i64);
            if !matches!(step, Step::Say(_)) && waits.await? {
                step = Step::Say(ON_HOLD);
            }
            if c.custom_id == ACCEPT {
                step = accept_step(step);
            }
            match step {
                Step::Say(key) => {
                    let said = crate::reply::say(app, gid, key, &[]).await;
                    client
                        .create_response(i.id, &i.token, &said_reply(said))
                        .await?;
                }
                Step::Web => {
                    client
                        .create_response(i.id, &i.token, &web_link(gid))
                        .await?;
                }
                Step::Grant => {
                    // Deferred: the grant can take longer than Discord's 3 s to answer.
                    let defer = InteractionResponseType::DeferredChannelMessageWithSource;
                    client
                        .create_response(i.id, &i.token, &ephemeral(defer, None))
                        .await?;
                    let answer = client.update_response(&i.token);
                    match own_grant(app, gid, user, &cfg.verification).await {
                        Ok(()) => {
                            let server = guild_name(app, gid).await;
                            let vars = [("guild.name", server.as_str())];
                            let (text, embeds) =
                                crate::reply::whole(app, gid, "verify.passed", &vars).await;
                            let text = Some(text.as_str()).filter(|t| !t.is_empty());
                            answer.content(text).embeds(Some(&embeds)).await?;
                        }
                        Err(e) => {
                            let (text, embeds) = refused(app, gid, &e).await;
                            let text = Some(text.as_str()).filter(|t| !t.is_empty());
                            answer.content(text).embeds(Some(&embeds)).await?;
                        }
                    }
                }
                step => {
                    let v = &cfg.verification.verify;
                    let (code, png, body) = match step {
                        Step::Simple => {
                            let (q, a) = new_sum();
                            (a, None, q)
                        }
                        _ => {
                            let (code, png) = draw_captcha(&v.captcha).await;
                            (code, Some(png), PROMPT.to_string())
                        }
                    };
                    let png_shown = png.is_some();
                    let embed = challenge_embed(&body, png.is_some(), v.time_limit_ms);
                    let key = (gid.get(), user.get());
                    let expires = now_secs() * 1000 + v.time_limit_ms;
                    let now = now_secs() * 1000;
                    remember_code(
                        &mut app.captchas.lock().unwrap(),
                        key,
                        (code, expires, 0),
                        now,
                    );
                    let enter = [row(button("Answer", &format!("{ENTER}{gid}")))];
                    let embeds = [embed];
                    let file = png.map(|p| [Attachment::from_bytes("captcha.png".into(), p, 1)]);
                    if step == Step::Dm {
                        // Deferred: a DM has no time limit of its own.
                        let defer = InteractionResponseType::DeferredChannelMessageWithSource;
                        client
                            .create_response(i.id, &i.token, &ephemeral(defer, None))
                            .await?;
                        let send = async {
                            let ch = app.http.create_private_channel(user).await?.model().await?;
                            let mut m = app.http.create_message(ch.id).embeds(&embeds);
                            if let Some(f) = &file {
                                m = m.attachments(f);
                            }
                            m.components(&enter).await?;
                            anyhow::Ok(())
                        };
                        let sent = matches!(
                            tokio::time::timeout(crate::reply::DM_WAIT, send).await,
                            Ok(Ok(()))
                        );
                        let t = if sent {
                            "Check your DMs for the challenge."
                        } else {
                            "I could not DM you. Open your DMs for this server and press Verify again."
                        };
                        client.update_response(&i.token).content(Some(t)).await?;
                    } else {
                        let defer = InteractionResponseType::DeferredChannelMessageWithSource;
                        client
                            .create_response(i.id, &i.token, &ephemeral(defer, None))
                            .await?;
                        let mut u = client.update_response(&i.token).embeds(Some(&embeds));
                        if let Some(f) = &file {
                            u = u.attachments(f);
                        }
                        u.components(Some(&enter)).await?;
                        if let (Some(every), true) = (v.regen_ms, png_shown) {
                            regenerate(app, &client, &i.token, key, expires, every.max(5_000), v)
                                .await;
                        }
                    }
                }
            }
            Ok(true)
        }
        Some(InteractionData::MessageComponent(c)) if c.custom_id.starts_with(ENTER) => {
            #[allow(deprecated)]
            // Discord moved labels to the Label component; a plain row still works.
            let input = Component::TextInput(TextInput {
                id: None,
                custom_id: "code".into(),
                label: Some("Your answer".into()),
                max_length: Some(10),
                min_length: Some(1),
                placeholder: None,
                required: Some(true),
                style: TextInputStyle::Short,
                value: None,
            });
            client
                .create_response(
                    i.id,
                    &i.token,
                    &InteractionResponse {
                        kind: InteractionResponseType::Modal,
                        data: Some(InteractionResponseData {
                            custom_id: Some(format!("{CODE}{gid}")),
                            title: Some("Verify".into()),
                            components: Some(vec![row(input)]),
                            ..Default::default()
                        }),
                    },
                )
                .await?;
            Ok(true)
        }
        Some(InteractionData::ModalSubmit(m)) if m.custom_id.starts_with(CODE) => {
            let typed = m.components.iter().find_map(typed_text).unwrap_or_default();
            // (solved, the code is gone): a code dies after MAX_TRIES wrong answers, so a script
            // cannot guess on one image; Verify gives a new one.
            let (solved, spent) = {
                let mut codes = app.captchas.lock().unwrap();
                let key = (gid.get(), user.get());
                let live = codes.get_mut(&key).filter(|e| e.1 > now_secs() * 1000);
                let (ok, spent) = match live {
                    Some(e) if e.0.eq_ignore_ascii_case(typed.trim()) => (true, true),
                    Some(e) => {
                        e.2 += 1;
                        (false, e.2 >= MAX_TRIES)
                    }
                    None => (false, false),
                };
                if spent {
                    codes.remove(&key);
                }
                (ok, spent)
            };
            if solved {
                let cfg = app.cfg(gid.get()).await?;
                // Deferred: the grant can take longer than Discord's 3 s to answer.
                let edit = i.message.is_some();
                let kind = if edit {
                    InteractionResponseType::DeferredUpdateMessage
                } else {
                    InteractionResponseType::DeferredChannelMessageWithSource
                };
                client
                    .create_response(i.id, &i.token, &ephemeral(kind, None))
                    .await?;
                let granted = own_grant(app, gid, user, &cfg.verification).await;
                let (text, embeds) = match &granted {
                    Ok(()) => ("Verification done.".to_string(), vec![]),
                    Err(e) => refused(app, gid, e).await,
                };
                let text = Some(text.as_str()).filter(|t| !t.is_empty());
                let mut answer = client
                    .update_response(&i.token)
                    .content(text)
                    .embeds(Some(&embeds));
                if edit {
                    // The challenge is spent either way.
                    answer = answer.components(Some(&[])).keep_attachment_ids(&[]);
                }
                answer.await?;
                if granted.is_err() {
                    return Ok(true);
                }
                let server = guild_name(app, gid).await;
                let vars = [("guild.name", server.as_str())];
                let (text, embeds) = crate::reply::whole(app, gid, "verify.passed", &vars).await;
                client
                    .create_followup(&i.token)
                    .content(&text)
                    .embeds(&embeds)
                    .flags(MessageFlags::EPHEMERAL)
                    .await?;
            } else {
                count(app, gid, "verify_failed", "captcha", 1);
                let key = if spent {
                    "verify.spent"
                } else {
                    "verify.wrong"
                };
                let fail = said_reply(crate::reply::say(app, gid, key, &[]).await);
                client.create_response(i.id, &i.token, &fail).await?;
            }
            Ok(true)
        }
        _ => Ok(false),
    }
}

#[cfg(test)]
mod limit_tests;
#[cfg(test)]
mod way_in_tests;

#[cfg(test)]
mod tests {
    /// The answer that kills a captcha is a failed answer too.
    #[tokio::test]
    async fn the_last_wrong_captcha_answer_is_counted() {
        let Some(t) = crate::test_support::T::new(45).await else {
            return;
        };
        t.server_config(0, t.owner(), serde_json::json!({})).await;
        let gid = t.g(0);
        let user = t.base + 5;
        t.exec("DELETE FROM stat_daily WHERE guild_id = $1").await;
        let later = (crate::app::now_secs() + 600) * 1000;
        t.app.captchas.lock().unwrap().insert(
            (gid.get(), user),
            ("right".into(), later, super::MAX_TRIES - 1),
        );
        let form = serde_json::from_value(serde_json::json!({
            "id": "5", "application_id": "1", "type": 5, "token": "tok", "version": 1,
            "guild_id": gid.to_string(), "channel_id": "1",
            "data": {"custom_id": format!("{}{gid}", super::CODE), "components": []},
            "member": {"user": {"id": user.to_string(), "username": "u", "discriminator": "0", "avatar": null},
                "roles": [], "joined_at": "2020-01-01T00:00:00.000000+00:00",
                "deaf": false, "mute": false, "flags": 0, "permissions": "0"},
            "entitlements": [], "authorizing_integration_owners": {}, "attachment_size_limit": 8388608
        }))
        .unwrap();
        assert!(super::handle(&t.app, &form).await.unwrap());
        let mut n = 0;
        for _ in 0..100 {
            n = t
                .count("SELECT coalesce(sum(n), 0)::bigint FROM stat_daily WHERE guild_id = $1 AND kind = 'verify_failed'")
                .await;
            if n > 0 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert_eq!(n, 1);
        t.exec("DELETE FROM stat_daily WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    #[test]
    fn a_match_says_how_it_matched() {
        let how = |n: &[u64], b: &[u64], d: &[u64]| super::how(n, b, d);
        assert_eq!(how(&[3], &[], &[]).as_deref(), Some("Same network"));
        assert_eq!(how(&[], &[2], &[]).as_deref(), Some("Same browser"));
        assert_eq!(
            how(&[3], &[2], &[]).as_deref(),
            Some("Same network and browser")
        );
        assert_eq!(
            how(&[], &[2], &[4]).as_deref(),
            Some("Same browser and device")
        );
        assert_eq!(
            how(&[3], &[2], &[4]).as_deref(),
            Some("Same network, browser and device")
        );
        assert_eq!(how(&[], &[], &[]), None);
    }

    use super::*;
    use brim_automod::join::{CaptchaCfg, VerifyTarget};

    fn cfg(mode: VerifyMode, target: VerifyTarget) -> VerificationCfg {
        VerificationCfg {
            enabled: true,
            roles: vec![Id::new(1)],
            verify: VerifyCfg {
                mode,
                target,
                ..Default::default()
            },
            ..Default::default()
        }
    }

    #[test]
    fn help_names_the_roles_and_the_time_limit() {
        let mut c = cfg(VerifyMode::Captcha, VerifyTarget::Everyone);
        c.verify.on_fail = FailAction::Kick;
        let steps = help_steps(&c);
        assert!(
            steps.contains("**4.** After you pass, you get: <@&1>"),
            "{steps}"
        );
        assert!(
            steps.contains("**5.** Finish within 2 minutes.") && steps.ends_with(NOTES),
            "{steps}"
        );
        c.verify.show_notes = false;
        assert!(help_steps(&c).ends_with("**5.** Finish within 2 minutes."));
        c.verify.show_notes = true;
        c.roles = vec![Id::new(1), Id::new(2)];
        assert!(help_steps(&c).contains("you get: <@&1>, <@&2>"));
        // No roles: no role line; no fail action: no time limit line.
        c.roles.clear();
        c.verify.on_fail = FailAction::Nothing;
        let steps = help_steps(&c);
        assert!(
            !steps.contains("you get") && !steps.contains("Finish within"),
            "{steps}"
        );
        assert!(steps.contains("**3.** Press **Answer** and type the characters."));
    }

    #[test]
    fn audit_reason_is_on_unless_switched_off() {
        let saved: VerificationCfg = serde_json::from_value(serde_json::json!({})).unwrap();
        assert!(saved.verify.audit_reason);
        let off: VerificationCfg =
            serde_json::from_value(serde_json::json!({"audit_reason": false})).unwrap();
        assert!(!off.verify.audit_reason);
        assert_eq!(
            audit_reason(&saved.verify),
            Some("Did not verify within the time limit")
        );
        assert_eq!(audit_reason(&off.verify), None);
    }

    #[test]
    fn every_charset_draws_only_its_characters() {
        for name in brim_automod::join::Charset::NAMES {
            let charset = serde_json::from_value(serde_json::json!(name)).unwrap();
            let (code, png) = new_captcha(&CaptchaCfg {
                charset,
                ..Default::default()
            });
            assert!(!png.is_empty() && code.len() == 6, "{name}");
            assert!(code.chars().all(|c| charset.allows(c)), "{name}: {code}");
        }
    }

    #[test]
    fn accept_rules_never_skips_a_challenge() {
        use super::{accept_step, ACCEPT_REFUSED};
        for (mode, want) in [
            (VerifyMode::Button, Step::Grant),
            (VerifyMode::Captcha, Step::Say(ACCEPT_REFUSED)),
            (VerifyMode::SimpleCaptcha, Step::Say(ACCEPT_REFUSED)),
            (VerifyMode::Dm, Step::Say(ACCEPT_REFUSED)),
            (VerifyMode::Web, Step::Say(ACCEPT_REFUSED)),
        ] {
            let c = cfg(mode, VerifyTarget::Everyone);
            assert_eq!(
                accept_step(decide(&c, false, false, false)),
                want,
                "{mode:?}"
            );
        }
        // A raid raises Button to a challenge, and a suspicious member gets one too.
        let button = cfg(VerifyMode::Button, VerifyTarget::Everyone);
        assert_eq!(
            accept_step(decide(&button, true, false, false)),
            Step::Say(ACCEPT_REFUSED)
        );
        let captcha = cfg(VerifyMode::Captcha, VerifyTarget::SuspiciousOnly);
        assert_eq!(
            accept_step(decide(&captcha, false, true, false)),
            Step::Say(ACCEPT_REFUSED)
        );
        // Off, or already verified: the same answers as the Verify button.
        assert!(matches!(
            accept_step(decide(&captcha, false, false, true)),
            Step::Say(_)
        ));
    }

    #[test]
    fn click_outcomes() {
        let c = cfg(VerifyMode::Button, VerifyTarget::Everyone);
        assert_eq!(decide(&c, false, false, false), Step::Grant);
        assert_eq!(decide(&c, true, false, false), Step::Captcha);
        assert!(matches!(decide(&c, false, false, true), Step::Say(_)));
        let c = cfg(VerifyMode::Captcha, VerifyTarget::SuspiciousOnly);
        assert_eq!(decide(&c, false, false, false), Step::Grant);
        assert_eq!(decide(&c, false, true, false), Step::Captcha);
        for (mode, step) in [
            (VerifyMode::SimpleCaptcha, Step::Simple),
            (VerifyMode::Dm, Step::Dm),
            (VerifyMode::Captcha, Step::Captcha),
        ] {
            assert_eq!(
                decide(&cfg(mode, VerifyTarget::Everyone), false, false, false),
                step
            );
        }
        assert!(matches!(
            decide(&VerificationCfg::default(), false, true, false),
            Step::Say(_)
        ));
        assert_eq!(
            decide(
                &cfg(VerifyMode::Web, VerifyTarget::Everyone),
                false,
                true,
                false
            ),
            Step::Web
        );
    }

    #[test]
    fn spammer_flag_is_read_only_when_it_changes_the_step() {
        let c = cfg(VerifyMode::Captcha, VerifyTarget::SuspiciousOnly);
        assert_eq!(flagged_step(&c, false, false, false), Some(Step::Captcha));
        // Already suspicious or already verified: no lookup.
        assert_eq!(flagged_step(&c, false, true, false), None);
        assert_eq!(flagged_step(&c, false, false, true), None);
        let every = cfg(VerifyMode::Captcha, VerifyTarget::Everyone);
        assert_eq!(flagged_step(&every, false, false, false), None);
        // Button mode grants either way.
        let button = cfg(VerifyMode::Button, VerifyTarget::SuspiciousOnly);
        assert_eq!(flagged_step(&button, false, false, false), None);
        // ...except in a raid, where a suspicious member gets a captcha.
        assert_eq!(
            flagged_step(&button, true, false, false),
            Some(Step::Captcha)
        );
        assert_eq!(
            flagged_step(&VerificationCfg::default(), false, false, false),
            None
        );
    }

    #[test]
    fn unanswered_challenges_are_dropped_once_many_pile_up() {
        let mut m = HashMap::new();
        for u in 0..FLAG_KEEP as u64 {
            remember_code(&mut m, (9, u), ("a".into(), 10, 0), 0);
        }
        remember_code(&mut m, (1, 1), ("b".into(), 100, 0), 50);
        remember_code(&mut m, (1, 2), ("c".into(), 100, 0), 50);
        assert_eq!(m.len(), 2);
        for u in 0..FLAG_KEEP as u64 {
            remember_code(&mut m, (8, u), ("d".into(), 1_000, 0), 60);
        }
        // Full of live challenges: the flooding server's go; the other server's stay.
        assert!(m.len() < FLAG_KEEP);
        assert!(m.contains_key(&(1, 1)) && m.contains_key(&(1, 2)));
    }

    #[test]
    fn spammer_flag_cache_expires_and_stays_bounded() {
        let mut m = HashMap::new();
        remember_flag(&mut m, (1, 2), true, 1_000);
        assert_eq!(cached_flag(&m, (1, 2), 1_000 + FLAG_TTL_MS - 1), Some(true));
        assert_eq!(cached_flag(&m, (1, 2), 1_000 + FLAG_TTL_MS), None);
        assert_eq!(cached_flag(&m, (1, 3), 1_000), None);
        let mut m = HashMap::new();
        for u in 0..FLAG_KEEP as u64 {
            remember_flag(&mut m, (9, u), false, 0);
        }
        // Full of old answers: they are pruned before the next one goes in.
        remember_flag(&mut m, (1, 4), false, FLAG_TTL_MS);
        assert_eq!(m.len(), 1);
        assert_eq!(cached_flag(&m, (1, 4), FLAG_TTL_MS), Some(false));
    }

    #[test]
    fn sum_answer_matches_question() {
        for _ in 0..20 {
            let (q, a) = new_sum();
            let n: Vec<u32> = q
                .split(|c: char| !c.is_ascii_digit())
                .filter_map(|x| x.parse().ok())
                .collect();
            assert_eq!(n.iter().sum::<u32>().to_string(), a);
        }
    }

    #[test]
    fn config_accepts_flattened_verify_fields_and_defaults() {
        let c: VerificationCfg = serde_json::from_value(
            serde_json::json!({"enabled": true, "channel": "5", "roles": ["7"], "mode": "Web"}),
        )
        .unwrap();
        assert!(c.enabled && c.verify.mode == VerifyMode::Web && c.roles.len() == 1);
        assert!(!VerificationCfg::default().enabled);
    }
}
