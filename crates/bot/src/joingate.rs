//! Join gate, join raid detection and the punishments they share with native AutoMod.
use anyhow::Result;
use brim_automod::{
    filters,
    join::{
        gate, harshest, is_suspicious, Action, Filter, GateCfg, Joiner, RaidCfg, RaidDetector,
        RaidOutcome,
    },
    lockdown::JoinLock,
};
use brim_core::{
    cases::{self, NewCase},
    giveaways::TEST_MODE,
    invites::How,
    jobs,
    permits::Level,
};
use brim_logging::{
    embed::{duration, ALERT, ARROW, DONE, NO, ORANGE, RED, YES},
    Log, LogKind,
};
use twilight_model::{
    gateway::payload::incoming::{MemberAdd, MemberUpdate},
    id::{
        marker::{GuildMarker, RoleMarker},
        Id,
    },
    user::UserFlags,
};

use crate::{
    antinuke::Rejoin,
    app::{now_secs, App, GuildCfg},
    commands::timeout,
    events::{send_log, send_log_pinging},
    lockdown, reply, verify,
};

use crate::automod::{now_ms, warn_actions};

/// A member joined. `at`: the join time of a join Brim missed while it was offline ([`missed_joins`]),
/// so the raid count and the account age read the time the join happened; None for a live join.
pub async fn on_join(
    app: &std::sync::Arc<App>,
    m: &MemberAdd,
    spammer: bool,
    at: Option<i64>,
) -> Result<()> {
    // First, so every early return drops it.
    let invite = crate::invites::take_result(app, m.guild_id.get(), m.user.id.get());
    if spammer {
        // Discord does not document the flag: one line per process shows it really arrives.
        static SEEN: std::sync::Once = std::sync::Once::new();
        SEEN.call_once(|| {
            tracing::info!(
                user = m.user.id.get(),
                "first join with Discord's spammer flag"
            )
        });
    }
    let (gid, user) = (m.guild_id, &m.member.user);
    let now = at.unwrap_or_else(now_ms);
    // First, before the settings read, so a failed read or join gate step cannot let a
    // quarantined member back in. A failed check counts as quarantined, so sticky roles never
    // gives roles to a held member. `held`: still in the server but quarantined; `gone`: kicked or
    // banned.
    let rejoin = crate::antinuke::requarantine_rejoin(app, gid, user.id)
        .await
        .unwrap_or_else(|e| {
            tracing::warn!(?e, "quarantining a rejoined member failed");
            Rejoin::Held
        });
    // A failed read uses the last settings loaded, so a slow database in a raid skips no check.
    let cfg = app.cfg_or_last(gid.get()).await.unwrap_or_else(|(c, e)| {
        tracing::warn!(?e, "join: settings unread, using the defaults");
        c
    });
    let held = rejoin == Rejoin::Held;
    // Owner, EO and TA bypass every join step that punishes. None: unread, so nothing punishes
    // now and a kick, ban or timeout waits for the retry job, which reads it again.
    let immune = match joiner_immune(app, m).await {
        Ok(i) => Some(i),
        Err(e) => {
            tracing::warn!(
                ?e,
                "joiner's immunity unread: punishments wait for the retry job"
            );
            None
        }
    };
    // An unread lock skips only the lock's kick or ban: raid counting, verification and the
    // Join Gate below still run (never return early before a step that contains).
    let lock = lockdown::join_lock(app, gid, at).await.unwrap_or_else(|e| {
        tracing::warn!(
            ?e,
            "join lock unread: its kick or ban is skipped for this joiner"
        );
        None
    });
    if let Some(lock) = lock.filter(|_| immune != Some(true)) {
        let action = match lock {
            JoinLock::Kick => Action::Kick,
            JoinLock::Ban => Action::Ban,
        };
        match immune {
            // An outage retries, so the joiner cannot stay through the lock. Not removed (a
            // refusal, or the retry is due later): the rest of the join still counts and holds them.
            Some(_) => {
                let d = Detail::default();
                if punish_or_retry(app, &cfg, gid, user.id.get(), action, "join lock", d).await {
                    return Ok(());
                }
            }
            // Unread: the retry waits, and the rest of the join (verification) still holds them.
            None => hold_back(app, gid, user.id.get(), action, "join lock").await,
        }
    }
    let listed = crate::raiders::on_join(app, &cfg, gid, user.id).await;
    let name = names(&[Some(&user.name), user.global_name.as_ref()]);
    let mut j = Joiner {
        id: user.id.get(),
        name: &name,
        has_avatar: user.avatar.is_some(),
        is_bot: user.bot,
        bot_verified: user
            .public_flags
            .is_some_and(|f| f.contains(UserFlags::VERIFIED_BOT)),
        added_by_authorized: true,
        spammer,
        ..Joiner::default()
    };
    let suspicious = is_suspicious(&j, &cfg.joingate, cfg.joingate.min_age_ms(), now);
    // Raid detection comes before this join's REST calls (bot adder, verification),
    // so a raid is caught as it starts. A Raider List hit counts but is not punished again.
    // A raid hit that keeps the member holds their sticky roles back, but keeps them saved.
    // `raid_removed`: the raid's kick or ban of this joiner went through.
    let (mut raided, mut gone, mut raid_removed) = (false, false, None);
    let raid = cfg.joinraid.as_ref().filter(|r| r.enabled);
    if let Some(raid) = raid {
        let level = (listed, immune);
        let missed = at.is_some();
        match join_raid(app, &cfg, gid, raid, &j, suspicious, (now, missed), level).await {
            Ok((hit, removed)) => {
                raided = hit;
                if removed {
                    (gone, raid_removed) = (true, Some(raid.action));
                }
            }
            Err(e) => tracing::warn!(?e, "join raid check failed"),
        }
    }
    if listed {
        return Ok(());
    }
    // The tracker answers later; nothing below waits for it.
    let log = cfg.logging.target(LogKind::Member, None).is_some();
    if let Some(rx) = invite.filter(|_| raid.is_some() || log) {
        let (app, uid, noted) = (app.clone(), j.id, raid.is_some());
        // The raid this join belongs to, named now: a new raid may start before the tracker answers.
        let raid_code = app
            .raids
            .lock()
            .unwrap()
            .get(&gid.get())
            .map(|d| d.code.clone());
        crate::events::spawn_waited(async move {
            let Ok(Ok(r)) = tokio::time::timeout(std::time::Duration::from_secs(10), rx).await
            else {
                return;
            };
            let (Some(code), Some(inviter)) = (&r.code, r.inviter) else {
                return;
            };
            if !matches!(r.how, How::Single | How::Group) {
                return;
            }
            if noted {
                note_invite(&app, gid, uid, code, raid_code.as_deref()).await;
            }
            if log {
                let group = (r.how == How::Group).then_some(r.group);
                let entry = invite_log(uid, code, inviter, group);
                if let Err(e) = send_log(&app, gid.get(), LogKind::Member, entry).await {
                    tracing::warn!(?e, "invite log failed");
                }
            }
        });
    }
    // A bot whose adder cannot be read, after one retry, is blocked; so is one whose adder's
    // level cannot be read.
    let found = if user.bot {
        Some(crate::welcome::bot_adder_retry(app, gid, user.id).await)
    } else {
        None
    };
    // None: unread, so the bot is blocked but its adder is not punished now.
    let adder_immune = match &found {
        Some(Ok(a)) => app.is_immune(gid, *a).await.map_or_else(
            |e| {
                tracing::warn!(?e, "checking who added a bot failed, blocking it");
                None
            },
            Some,
        ),
        _ => None,
    };
    j.added_by_authorized = match &found {
        Some(Ok(_)) => adder_immune == Some(true),
        Some(Err(e)) => {
            tracing::warn!(?e, "no adder for a joining bot, blocking it");
            false
        }
        None => true,
    };
    let adder = found.and_then(Result::ok);
    // Only asked when the exception is on: no audit entry, or a failed lookup, means no exception.
    j.added_by_owner = match adder {
        Some(a) if cfg.joingate.exclude_trusted_bots => match app.guild_info(gid).await {
            Ok(info) => app
                .level(gid, info.owner, a)
                .await
                .is_ok_and(|l| vouches(&l)),
            Err(_) => false,
        },
        _ => false,
    };
    let timeout = m.member.communication_disabled_until.map(|t| t.as_secs());
    // Back in a join quarantine: their sticky roles wait for verification, as a new joiner's do.
    // A raider the raid already removed is not quarantined for verification.
    let verifying = (!gone
        && verify::on_join(app, gid, user.id, suspicious, user.bot, timeout, immune).await)
        || rejoin == Rejoin::Verifying;
    let hits = gate(&j, &cfg.joingate, now);
    let mut renamed = false;
    if let Some(action) = harshest(&hits) {
        // Log, Warn, Rename and Timeout keep the member; a timeout holds the main roles itself.
        let test = cfg.joingate.test_mode;
        renamed = action == Action::Rename && !test;
        let why = if hits.iter().any(|h| h.0 == Filter::AccountAge) {
            let min = duration(cfg.joingate.min_age_ms() / 1000);
            format!("join gate: accounts must be at least {min} old")
        } else {
            "join gate".into()
        };
        let filters: Vec<&str> = hits.iter().map(|h| h.0.name()).collect();
        let detail = Detail {
            filters: &filters,
            is_bot: user.bot,
            adder: adder.map(|a| a.get()),
        };
        // Already removed by the raid: not punished twice, unless the gate bans and the raid
        // only kicked. A refused punishment is only logged.
        let again = raid_removed.is_none_or(|r| r == Action::Kick && action == Action::Ban);
        match immune {
            // An outage retries, so the joiner cannot stay through the gate.
            Some(false) if again => {
                gone = gate_punish(app, &cfg, gid, j.id, action, &why, detail).await
                    && removes(action);
            }
            None if again && !test => hold_back(app, gid, j.id, action, &why).await,
            _ => {}
        }
        // The bot filter also punishes whoever added it.
        let bot_hit = hits.iter().find(|h| h.0 == Filter::UnauthorizedBot);
        if let (Some(adder), Some(hit)) = (adder, bot_hit) {
            // The adder gets the bot filter's own action, not the harshest of the bot's filters.
            let adder_action = hit.1;
            let why = ADDER_WHY;
            match adder_immune {
                Some(false) => {
                    let d = Detail::default();
                    gate_punish(app, &cfg, gid, adder.get(), adder_action, why, d).await;
                }
                None if test => {}
                None => hold_back(app, gid, adder.get(), adder_action, why).await,
                Some(true) => {}
            }
        }
    }
    // Gone: the row keeps the old membership's roles for their next join.
    if gone {
        return Ok(());
    }
    // A live join that stays and needs no verification is greeted now; a verifying one when it
    // passes (`verify::self_grant`).
    if !held && !raided && !verifying && at.is_none() && !user.bot {
        crate::greetings::on_join(app, gid, user).await;
    }
    let restored = crate::sticky::on_join(app, m, (held, raided), verifying).await;
    // After a gate rename the join-time name is stale: dehoisting it would undo the rename.
    if !held && !raided && !renamed {
        crate::dehoist::on_join(app, gid, &m.member).await;
    }
    restored
}

/// The heavy job that checks the joins Brim missed while it was offline (B9).
pub(crate) const MISSED_JOINS: &str = "missed_joins";

/// Queues [`MISSED_JOINS`] at the first GuildCreate of this process and of each new session: members
/// who joined between the last minute Brim was seen up, or the last sign of the old connection, and
/// this GuildCreate (`until`) got no `MemberAdd`. Nobody who joined before Brim itself did
/// (`joined`): those were never Brim's to judge.
pub(crate) async fn queue_missed_joins(
    app: &App,
    gid: Id<GuildMarker>,
    joined: Option<i64>,
    until: i64,
) {
    use std::sync::atomic::Ordering::Relaxed;
    static DONE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<u64>>> =
        std::sync::LazyLock::new(Default::default);
    let first = DONE.lock().unwrap().insert(gid.get());
    let up = crate::metrics::LAST_UP.load(Relaxed);
    let up = (first && up > 0).then_some(up);
    let since = up.into_iter().chain(crate::gap::joins_since(gid)).min();
    // The second after: members of the same second may have come before Brim.
    let since = since.map(|s| joined.map_or(s, |j| s.max(j + 1)));
    let Some(since) = since.filter(|s| until > *s) else {
        app.missed_raids.lock().unwrap().remove(&gid.get());
        return;
    };
    gap_raid(app, gid, since * 1000);
    let job = serde_json::json!({ "since": since, "until": until });
    if let Err(e) = jobs::enqueue(&app.pool, gid.get() as i64, MISSED_JOINS, job, now_secs()).await
    {
        tracing::warn!(
            ?e,
            "queueing the check of joins while Brim was offline failed"
        );
    }
}

/// The raid count of a gap that began at `since` (ms), beside the live one it starts from
/// ([`brim_automod::join::RaidDetector::for_gap`]). It is made as soon as the gap is known, as each live join
/// drops older ones from the live window, and [`missed_joins`] takes it away.
pub(crate) fn gap_raid(app: &App, gid: Id<GuildMarker>, since: i64) {
    let raids = app.raids.lock().unwrap();
    let mut missed = app.missed_raids.lock().unwrap();
    missed
        .entry(gid.get())
        .or_insert_with(|| match raids.get(&gid.get()) {
            Some(live) => live.for_gap(since),
            None => Default::default(),
        });
}

/// In the gateway loop, at a new session of `shard` and before its events run: the raid counts of
/// its servers as they were at the gap.
pub(crate) fn note_gap(app: &App, shard: Option<twilight_gateway::ShardId>) {
    let known: Vec<u64> = app.raids.lock().unwrap().keys().copied().collect();
    let mine = known
        .into_iter()
        .filter(|g| crate::welcome::on_shard(*g, shard));
    for gid in mine.filter_map(Id::new_checked) {
        gap_raid(app, gid, now_ms());
    }
}

/// Runs every join step for the members who joined while Brim was offline, oldest first, with
/// their own join time: the Join Gate, the join lock, the raid count and verification. It reads
/// the member list each try (its own rate limit bucket) and goes on after the last join done
/// (`done`, ms). It does not wait for the end of a raid: who joined in the gap may be part of it
/// ([`gap_raid`]). Members with a quarantine row are left to [`requarantine_missed`].
pub(crate) async fn missed_joins(
    app: &std::sync::Arc<App>,
    gid: Id<GuildMarker>,
    job: &jobs::Job,
) -> Result<()> {
    use anyhow::Context;
    let p = &job.payload;
    let since = p["since"].as_i64().context("job payload has no since")? * 1000;
    let until = p["until"].as_i64().context("job payload has no until")? * 1000;
    let done = p["done"].as_i64().unwrap_or(0);
    let cfg = app.cfg(gid.get()).await?;
    let raid = cfg.joinraid.as_ref().is_some_and(|r| r.enabled);
    let lock = lockdown::join_lock(app, gid, None).await?.is_some();
    if !(cfg.joingate.enabled || raid || cfg.verification.enabled || lock) {
        app.missed_raids.lock().unwrap().remove(&gid.get());
        return Ok(());
    }
    // After a restart the queued job has none yet.
    gap_raid(app, gid, since.max(done));
    // Left out: quarantined members (`requarantine_missed`), and joins the old process handled in
    // its last minute (Brim is seen up once a minute): a Join Gate record or a raid hit since then.
    // A changed name that test mode only logged is no handled join.
    let held: Vec<i64> = sqlx::query_scalar(
        "SELECT user_id FROM quarantines WHERE guild_id = $1
         UNION SELECT user_id FROM joingate_actions WHERE guild_id = $1 AND created_at >= to_timestamp($2 / 1000.0)
           AND NOT (action LIKE $3 || '%' AND reason = $4)
         UNION SELECT user_id FROM raid_log WHERE guild_id = $1 AND created_at >= to_timestamp($2 / 1000.0)",
    )
    .bind(gid.get() as i64)
    .bind(since as f64)
    .bind(TEST_MODE)
    .bind(NAME_WHY)
    .fetch_all(&app.pool)
    .await?;
    // A member who holds a verification role verified already (or was let in by staff).
    let verified = |m: &twilight_model::guild::Member| {
        cfg.verification.enabled && cfg.verification.roles.iter().any(|r| m.roles.contains(r))
    };
    let ms = |m: &twilight_model::guild::Member| m.joined_at.map_or(0, |t| t.as_micros() / 1000);
    let mut missed = vec![];
    let mut after = None;
    loop {
        let page = crate::permit_sync::members_page(app, gid, after).await?;
        missed.extend(
            page.iter()
                .filter(|m| {
                    let at = ms(m);
                    at > since.max(done)
                        && at <= until
                        && !held.contains(&(m.user.id.get() as i64))
                        && !verified(m)
                })
                .cloned(),
        );
        match page.last() {
            Some(m) if page.len() == crate::permit_sync::MEMBER_PAGE => after = Some(m.user.id),
            _ => break,
        }
    }
    missed.sort_by_key(|m| ms(m));
    for m in missed {
        let at = ms(&m);
        let add = MemberAdd {
            guild_id: gid,
            member: m,
        };
        if let Err(e) = Box::pin(on_join(app, &add, false, Some(at))).await {
            tracing::warn!(?e, "checking a join while Brim was offline failed");
        }
        jobs::save_place(&app.pool, job.id, serde_json::json!({ "done": at })).await?;
    }
    // The live joins after the last one of the gap: a raid may have begun in the gap and gone on.
    if let Some(raid) = cfg.joinraid.as_ref().filter(|r| r.enabled) {
        let found = {
            let mut live = app.raids.lock().unwrap();
            let mut missed = app.missed_raids.lock().unwrap();
            missed.remove(&gid.get()).map(|mut gap| {
                let out = gap.catch_up(raid, i64::MAX);
                let found = Found::of(&mut gap, gid, out);
                live.entry(gid.get())
                    .or_default()
                    .learn(&gap, &[], &found.flagged);
                found
            })
        };
        if let Some(found) = found {
            raid_found(app, &cfg, gid, raid, found, None).await?;
        }
    }
    app.missed_raids.lock().unwrap().remove(&gid.get());
    Ok(())
}

/// A quarantined member who rejoined while the bot was down got no `MemberAdd`. At
/// GuildCreate each member with a quarantine row who joined after the bot last quarantined them is
/// quarantined again, through the rejoin path (a join quarantine with verification off ends there).
/// One who joined before is in the same membership, still held or released by hand (Quarantine
/// Whitelist, Quarantine Hold off), and is left alone. `known`: GuildCreate's members, the whole
/// list when `complete`; otherwise each member with a row is read by ID, one at a time, when
/// they are 10 at most and no more than the server's member pages, else the member list is paged (both in their own rate-limit
/// buckets, not the one punishments use). During a raid or lock the check waits in one job per guild, 5 minutes at
/// a time and 30 minutes at most from the first wait, then runs anyway (`job`: the job's payload
/// with `first` and `tries`). A failed run queues the job too, 5 times at most. Runs one at a time per guild: a second run sees the first's
/// `quarantine` action_log rows and skips those members, so a restart's job and GuildCreate never
/// quarantine or log one rejoin twice.
pub async fn requarantine_missed(
    app: &App,
    gid: Id<GuildMarker>,
    known: &[twilight_model::guild::Member],
    complete: bool,
    job: Option<&serde_json::Value>,
) -> Result<()> {
    let lock = {
        let mut all = MISSED_LOCKS.lock().unwrap_or_else(|p| p.into_inner());
        all.retain(|_, l| std::sync::Arc::strong_count(l) > 1);
        all.entry(gid.get()).or_default().clone()
    };
    let _one = lock.lock().await;
    let defer = lockdown::Deferred::new(app, gid, MISSED_REJOINS, job).await;
    if defer.waits(app, gid).await {
        return defer.later(app, gid, None).await;
    }
    if let Err(e) = missed(app, gid, known, complete).await {
        tracing::warn!(
            ?e,
            "checking members who rejoined while the bot was down failed, retrying in a job"
        );
        return defer.later(app, gid, Some(&e)).await;
    }
    crate::scheduler::solved(
        app,
        gid.get() as i64,
        &[MISSED_REJOINS],
        &serde_json::Value::Null,
    )
    .await;
    Ok(())
}

type GuildLocks =
    std::sync::Mutex<std::collections::HashMap<u64, std::sync::Arc<tokio::sync::Mutex<()>>>>;
static MISSED_LOCKS: std::sync::LazyLock<GuildLocks> = std::sync::LazyLock::new(Default::default);

async fn missed(
    app: &App,
    gid: Id<GuildMarker>,
    known: &[twilight_model::guild::Member],
    complete: bool,
) -> Result<()> {
    use sqlx::types::chrono::{DateTime, Utc};
    let rows: Vec<(i64, DateTime<Utc>)> = sqlx::query_as(
        "SELECT q.user_id, greatest(q.created_at, a.at) FROM quarantines q
         LEFT JOIN (SELECT target_id, max(created_at) AS at FROM action_log
                    WHERE guild_id = $1 AND actor_id = $2 AND action = 'quarantine'
                    GROUP BY target_id) a ON a.target_id = q.user_id
         WHERE q.guild_id = $1",
    )
    .bind(gid.get() as i64)
    .bind(app.me.get() as i64)
    .fetch_all(&app.pool)
    .await?;
    if rows.is_empty() {
        return Ok(());
    }
    let since: std::collections::HashMap<u64, i64> = rows
        .into_iter()
        .map(|(u, at)| (u as u64, at.timestamp_micros()))
        .collect();
    let mut joined: Vec<(u64, Option<i64>)> = known
        .iter()
        .filter(|m| since.contains_key(&m.user.id.get()))
        .map(|m| (m.user.id.get(), m.joined_at.map(|j| j.as_micros())))
        .collect();
    // Few rows on a big server: each member is read by ID, one at a time with a gap, so a kick or
    // role edit never waits behind a burst. More rows, or fewer pages: the member list as before.
    let n: Option<i64> = sqlx::query_scalar("SELECT n FROM stat_members WHERE guild_id = $1")
        .bind(gid.get() as i64)
        .fetch_optional(&app.pool)
        .await?;
    let by_id = since.len() <= BY_ID_MAX && n.is_some_and(|n| since.len() as i64 <= n / 1000);
    if !complete && by_id {
        joined.clear();
        for (i, &user) in since.keys().enumerate() {
            if i > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(BY_ID_GAP_MS)).await;
            }
            match app.http.guild_member(gid, Id::new(user)).await {
                Ok(r) => {
                    let m = r.model().await?;
                    joined.push((user, m.joined_at.map(|j| j.as_micros())));
                }
                Err(e) if crate::http_err::api_code(&e) == Some(10007) => {}
                Err(e) => return Err(e.into()),
            }
        }
    } else if !complete {
        joined.clear();
        let mut after = None;
        // shortcut: stops after 500 pages (500k members); a bigger server is checked only that far.
        for _ in 0..500 {
            let req = app.http.guild_members(gid).limit(1000);
            let req = match after {
                Some(a) => req.after(a),
                None => req,
            };
            let page = req.await?.models().await?;
            joined.extend(
                page.iter()
                    .filter(|m| since.contains_key(&m.user.id.get()))
                    .map(|m| (m.user.id.get(), m.joined_at.map(|j| j.as_micros()))),
            );
            match page.last() {
                Some(m) if page.len() == 1000 && joined.len() < since.len() => {
                    after = Some(m.user.id)
                }
                _ => break,
            }
        }
    }
    for (user, at) in joined {
        // The row's times come from the database's clock, the join time from Discord's: a
        // rejoin counts only past a margin, so a skewed clock never catches a same-membership row.
        if at.is_none_or(|j| j <= since[&user] + CLOCK_MARGIN_MICROS) {
            continue;
        }
        if let Err(e) = crate::antinuke::requarantine_rejoin(app, gid, Id::new(user)).await {
            tracing::warn!(
                ?e,
                user,
                "quarantining a member who rejoined while the bot was down failed"
            );
        }
    }
    Ok(())
}

/// At most this many members with a row are read by ID; more page the member list.
const BY_ID_MAX: usize = 10;
/// The gap between two reads by ID.
const BY_ID_GAP_MS: u64 = 250;

/// The job that runs [`requarantine_missed`] again once a raid or lock is over.
pub(crate) const MISSED_REJOINS: &str = "requarantine_missed";
const CLOCK_MARGIN_MICROS: i64 = 30_000_000;

/// The punishment takes the member out of the server.
fn removes(action: Action) -> bool {
    matches!(action, Action::Kick | Action::Ban)
}

/// The alert when a join raid starts: what happens next and the first flagged accounts.
pub(crate) fn raid_trigger_log(
    raid: &RaidCfg,
    flagged: &[(u64, &str)],
    code: &str,
    url: Option<String>,
) -> Log {
    let mut next = format!(
        "Flagged accounts joining for the next `{}` will be **{}**.",
        duration(raid.active_ms / 1000),
        punished(raid.action)
    );
    if let Some(kind) = raid.lock_kind() {
        next.push_str(&format!(
            " The server is locked (`{}`) until then.",
            lockdown::lock_name(&kind)
        ));
    }
    trigger_log(
        (
            &format!("{} Join Raid Trigger!", brim_logging::emoji::RAID_ALERT),
            "join",
        ),
        &next,
        flagged,
        code,
        url,
    )
}

/// "timed out", "banned", ...: what a raid action does to a member.
pub(crate) fn punished(action: Action) -> &'static str {
    match action {
        Action::Log => "logged",
        Action::Rename => "renamed",
        Action::Warn => "warned",
        Action::Timeout(_) => "timed out",
        Action::Kick => "kicked",
        Action::Ban => "banned",
    }
}

/// The roles a raid trigger log pings (join and voice). A stored id that is not a snowflake is
/// skipped: `Id::new` panics on 0.
pub(crate) fn warned_roles(raid: &RaidCfg) -> Vec<Id<RoleMarker>> {
    raid.warned_roles
        .iter()
        .filter_map(|r| r.parse().ok().and_then(Id::new_checked))
        .collect()
}

/// A raid trigger alert (join or voice): `(title, pattern)`, what happens next, the first flags.
pub(crate) fn trigger_log(
    (title, pattern): (&str, &str),
    next: &str,
    flagged: &[(u64, &str)],
    code: &str,
    url: Option<String>,
) -> Log {
    // 40 IDs stay under Discord's 1024-character field limit; the page lists all
    let flags = (flagged
        .iter()
        .take(40)
        .map(|(u, n)| format!("`{} | {n}`", crate::invites::short_id(*u))))
    .chain((flagged.len() > 40).then(|| format!("+{} more", flagged.len() - 40)))
    .collect::<Vec<_>>()
    .join("\n");
    let link = url.map_or(String::new(), |url| {
        format!("{ARROW} [Every caught account]({url})")
    });
    Log::new(title, ALERT)
        .entry("log.join_raid.raid_started")
        .text(&format!(
            "{YES} Brim has identified a weird {pattern} pattern."
        ))
        .var("pattern", pattern)
        .text(&format!("{ARROW} {next}"))
        .var("next", next)
        .text(&format!(
            "{ARROW} A full report will be posted once the duration ends."
        ))
        .field("Initial Flags:", &flags)
        .var("flags", &flags)
        .field("Code:", &format!("`{code}`"))
        .var("raid_code", code)
        .fact_text("caught_link", &link)
}

/// The report when a join raid ends; `code` names the raid when the full report has a link.
/// `lock`: the lock the raid took, which its timer lifts now.
pub(crate) fn raid_report_log(caught: i64, code: Option<&str>, lock: Option<&str>) -> Log {
    let line = lock.map_or(String::new(), |l| {
        format!("{ARROW} The raid lock (`{l}`) ends now.")
    });
    report_log(
        (
            &format!("{} Join Raid Report!", brim_logging::emoji::RAID_ALERT),
            "join raid",
        ),
        caught,
        code,
    )
    .fact_text("lock_line", &line)
}

/// Brim may not take the raid's action: no raider is removed until staff give the permission.
pub(crate) fn lacks_log(perm: &str) -> Log {
    Log::new("Raid Action Not Possible", ALERT)
        .text(&format!(
            "{NO} Brim lacks the **{perm}** permission, so it cannot act on raiders. Give Brim's role {perm}; until the raid ends no raider is removed."
        ))
        .var("permission", perm)
}

/// The job that takes a join raid's lock: `lock`, `until_ms`, `code`.
pub(crate) const RAID_LOCK: &str = "raid_lock";

/// Takes the join raid's lock until the raid's active time ends. The lock's own timer lifts it,
/// and the raid report says so. A raid already over takes no lock.
pub(crate) async fn raid_lock(app: &App, gid: Id<GuildMarker>, job: &jobs::Job) -> Result<()> {
    use anyhow::Context;
    let p = &job.payload;
    let kind: brim_automod::lockdown::LockKind =
        serde_json::from_value(p["lock"].clone()).context("job payload has no lock")?;
    let until = p["until_ms"]
        .as_i64()
        .context("job payload has no until_ms")?;
    let left = (until - now_ms()) / 1000;
    if left <= 0 {
        return Ok(());
    }
    if !lockdown::lock_job(
        app,
        gid,
        kind.clone(),
        Some(left),
        lockdown::For::Job(job.id),
    )
    .await?
    {
        // Staff or panic hold that part already: their lock stays as it is.
        return Ok(());
    }
    lockdown::count(app, gid, "lockdown", "join_raid", 1);
    // The report names the lock, as the timer lifts it at the same time.
    let code = p["code"].as_str().unwrap_or_default();
    sqlx::query(
        "UPDATE scheduled_jobs SET payload = payload || jsonb_build_object('lock', $3::text)
         WHERE guild_id = $1 AND kind = 'raid_end' AND payload->>'code' = $2",
    )
    .bind(gid.get() as i64)
    .bind(code)
    .bind(lockdown::lock_name(&kind))
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// A raid report (join or voice): `(title, raid)`.
pub(crate) fn report_log((title, raid): (&str, &str), caught: i64, code: Option<&str>) -> Log {
    let line = code.map_or(String::new(), |code| format!("{ARROW} `{code}`"));
    Log::new(title, DONE)
        .entry("log.join_raid.raid_report")
        .text(&format!(
            "{YES} `{caught}` users have been caught by the {raid}."
        ))
        .var("count", &caught.to_string())
        .var("raid", raid)
        .fact_text("code_line", &line)
}

/// The link button under a raid report.
pub(crate) const RAID_REPORT: &str = "Full Raid Report ↗";

/// What a raid count answered: who to punish now, and the raid they belong to.
struct Found {
    triggered: bool,
    flagged: Vec<u64>,
    /// When the raid started and ends (ms), and its code.
    started: i64,
    until: i64,
    code: String,
    /// Of each flagged account: its name, its invite and the roles and bot flag of its join.
    names: Vec<String>,
    invites: Vec<String>,
    known: Vec<Option<bool>>,
    /// The Raider List already acted on these.
    skip: Vec<u64>,
}

impl Found {
    /// `out` of this detector, with a code for a new raid.
    fn of(d: &mut RaidDetector, gid: Id<GuildMarker>, out: RaidOutcome) -> Self {
        if out.triggered || d.code.is_empty() {
            d.code = crate::invites::raid_code(gid.get());
        }
        let ids = &out.flagged;
        let text = |t: Option<&str>| t.unwrap_or_default().to_string();
        Found {
            started: d.started,
            until: d.until(),
            code: d.code.clone(),
            names: ids.iter().map(|id| text(d.name_of(*id))).collect(),
            invites: ids.iter().map(|id| text(d.invite_of(*id))).collect(),
            known: ids.iter().map(|id| d.bot_of(*id)).collect(),
            skip: ids.iter().copied().filter(|id| d.listed(*id)).collect(),
            triggered: out.triggered,
            flagged: out.flagged,
        }
    }
}

/// (the joiner was among the flagged raiders, the raid's kick or ban of them went through).
/// `listed`: the Raider List already acted on the joiner, who counts but is not punished again
/// (nor is an earlier listed joiner).
#[allow(clippy::too_many_arguments)]
async fn join_raid(
    app: &std::sync::Arc<App>,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    raid: &RaidCfg,
    j: &Joiner<'_>,
    suspicious: bool,
    (now, missed): (i64, bool),
    (listed, joiner_immune): (bool, Option<bool>),
) -> Result<(bool, bool)> {
    let count = |d: &mut RaidDetector| {
        let out = d.on_join(j, suspicious, raid, now);
        d.note(j.id, listed, None);
        out
    };
    let found = {
        // Joins made while Brim was offline count in their own time order, and both counts tell
        // each other what they find.
        let mut raids = app.raids.lock().unwrap();
        let mut gaps = app.missed_raids.lock().unwrap();
        let live = raids.entry(gid.get()).or_default();
        if missed {
            let gap = gaps.entry(gid.get()).or_insert_with(|| live.for_gap(now));
            let out = count(gap);
            let found = Found::of(gap, gid, out);
            live.learn(gap, &[j.id], &found.flagged);
            found
        } else {
            let out = count(live);
            let found = Found::of(live, gid, out);
            if let Some(gap) = gaps.get_mut(&gid.get()) {
                gap.seen_live(live, j.id, found.triggered, &found.flagged);
            }
            found
        }
    };
    raid_found(app, cfg, gid, raid, found, Some((j.id, joiner_immune))).await
}

/// Records, reports and punishes what a raid count found. `joiner`: who joined now and if they are
/// immune. The answer is that of [`join_raid`] for them.
async fn raid_found(
    app: &std::sync::Arc<App>,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    raid: &RaidCfg,
    out: Found,
    joiner: Option<(u64, Option<bool>)>,
) -> Result<(bool, bool)> {
    let Found {
        started,
        until,
        code,
        names,
        invites,
        known,
        skip,
        ..
    } = out;
    let joined = joiner.map(|j| j.0);
    if !out.flagged.is_empty() {
        let ids: Vec<i64> = out.flagged.iter().map(|&id| id as i64).collect();
        let logged = sqlx::query(
            "insert into raid_log (guild_id, raid_ms, user_id, name, invite_code, code)
             select $1, $2, u, n, nullif(i, ''), $6
             from unnest($3::bigint[], $4::text[], $5::text[]) as t(u, n, i) on conflict do nothing",
        )
        .bind(gid.get() as i64)
        .bind(started)
        .bind(&ids)
        .bind(&names)
        .bind(&invites)
        .bind(&code)
        .execute(&app.pool)
        .await;
        match logged {
            // Only new rows: an account already caught in this raid counts once.
            Ok(r) => raid_count(app, gid, "raid_caught", "join_raid", r.rows_affected()),
            Err(e) => tracing::warn!(?e, "saving the raid log failed"),
        }
    }
    if out.triggered {
        // The lock is a job of the protection line, so a restart cannot lose it; it lifts itself
        // when the raid's active time ends.
        if let Some(kind) = raid.lock_kind() {
            let job = serde_json::json!({ "lock": kind, "until_ms": until, "code": code });
            if let Err(e) =
                jobs::enqueue(&app.pool, gid.get() as i64, RAID_LOCK, job, now_secs()).await
            {
                tracing::warn!(?e, "queueing the join raid lock failed");
            }
        }
        // The report job must not hold back the lock and the punishments below. Its own job, not a
        // replace: the last raid's report may be due and not yet claimed.
        if let Err(e) = jobs::enqueue(
            &app.pool,
            gid.get() as i64,
            "raid_end",
            serde_json::json!({ "until_ms": until, "started_ms": started, "code": code }),
            until / 1000,
        )
        .await
        {
            tracing::warn!(?e, "queueing the raid report failed");
        }
    }
    let hit = joined.is_some_and(|j| out.flagged.contains(&j));
    let flagged_ids = out.flagged.clone();
    // In its own task, started before the punishments but not awaited: the log and the owner DM
    // (up to 3 s) must not hold back the first wave's punishments or the rest of this join. The
    // lock is its own job (above).
    if out.triggered {
        raid_count(app, gid, "raid", "join_raid", 1);
        let (app, gid, raid, code) = (app.clone(), gid, raid.clone(), code.clone());
        let flagged: Vec<(u64, String)> = flagged_ids.iter().copied().zip(names).collect();
        let until = until / 1000;
        crate::events::spawn_waited(async move {
            // Once per raid, apart from the first wave: when Brim lacks the raid's permission, the
            // rest of the raid sends none of that punishment (each would be refused and count
            // towards Discord's block of the bot), and staff are told why.
            let lacks = crate::discord_health::raid_check(&app, gid, raid.action, until).await;
            let warned = warned_roles(&raid);
            let flagged: Vec<(u64, &str)> =
                flagged.iter().map(|(id, n)| (*id, n.as_str())).collect();
            let log = raid_trigger_log(&raid, &flagged, &code, crate::invites::raid_url(&code));
            if let Err(e) = send_log_pinging(&app, gid.get(), LogKind::JoinRaid, log, &warned).await
            {
                tracing::warn!(?e, "join raid log failed");
            }
            crate::reply::alert_owner(&app, gid, "A join raid started", LogKind::JoinRaid).await;
            if let Some(perm) = lacks {
                if let Err(e) = send_log(&app, gid.get(), LogKind::JoinRaid, lacks_log(perm)).await
                {
                    tracing::warn!(?e, "join raid permission log failed");
                }
            }
        });
    }
    // One raider who already left (404) or a failed log must not let the rest go. All at once:
    // with "DM Members" on, each punishment first waits up to 3 s for its DM.
    let tries = out
        .flagged
        .into_iter()
        .zip(known)
        .filter(|(id, _)| !skip.contains(id))
        .map(|(id, known)| async move {
            // An earlier joiner may have been made staff since: their level is read again, from
            // what their join gave (a DB read, no member fetch per join), or with a fetch after a
            // member update: they may have left. A failed lookup is no reason to punish possible
            // staff: the retry job checks immunity again.
            let immune = match known {
                _ if joined == Some(id) => {
                    let immune = joiner.and_then(|j| j.1);
                    immune.ok_or_else(|| anyhow::anyhow!("the joiner's level is unread"))
                }
                Some(bot) => immune_by_id(app, gid, id, bot).await,
                None => app.is_immune(gid, Id::new(id)).await,
            };
            match immune {
                Ok(true) => return false,
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(
                        ?e,
                        user = id,
                        "join raid: immunity check failed, retrying later"
                    );
                    queue_held(app, gid, id, raid.action, RAID_WHY).await;
                    return false;
                }
            }
            let d = Detail::default();
            let done = punish_or_retry(app, cfg, gid, id, raid.action, RAID_WHY, d).await;
            joined == Some(id) && done && removes(raid.action)
        });
    let removed = futures_util::future::join_all(tries).await.contains(&true);
    crate::raiders::raid_flagged(app, gid, &flagged_ids, &code).await;
    Ok((hit, removed))
}

/// The cured names, one per line, as `GateCfg::name_matches` reads them.
pub(crate) fn names(raw: &[Option<&String>]) -> String {
    raw.iter()
        .flatten()
        .map(|n| filters::cure(n))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Re-runs the username filter when a member renames, if the gate asks for it. True when the
/// filter acted on the name, so auto-dehoist leaves it alone: a dehoist nick would read as a new
/// name and punish again. Test mode does nothing, so auto-dehoist runs.
pub async fn on_member_update(app: &App, m: &MemberUpdate) -> Result<bool> {
    let cfg = app.cfg(m.guild_id.get()).await?;
    let g = &cfg.joingate;
    let Some(action) = g
        .username_filter
        .get(Filter::UsernameFilter.default_action())
        .filter(|_| g.enabled && g.username_post_join)
    else {
        return Ok(false);
    };
    let timed_out = m
        .communication_disabled_until
        .is_some_and(|t| t.as_secs() > now_secs());
    let key = (m.guild_id.get(), m.user.id.get());
    let global = m.user.global_name.as_ref();
    let mut seen_as = post_join_key(g, action, &m.user.name, global, m.nick.as_ref());
    // A name only logged in test mode is acted on once test mode is off.
    if let Some(s) = seen_as.as_mut().filter(|_| g.test_mode) {
        s.push_str("\0test");
    }
    let skip = {
        let mut seen = app.punished_names.lock().unwrap();
        let Some(names) = seen_as else {
            seen.remove(&key);
            return Ok(false);
        };
        // A timeout fires another update and a role change keeps the name: act once per bad name pair.
        // Past the cap the server holding the most names forgets them: a repeat costs one more check.
        if seen.len() > 100_000 {
            crate::caps::drop_biggest(&mut seen, |k| k.0);
        }
        timed_out || seen.insert(key, names.clone()) == Some(names)
    };
    // Owner, Extra Owners and Trusted Admins are immune to every bot action, here too.
    let test = only_logs(g, action);
    if skip {
        return Ok(!test);
    }
    match app.is_immune(m.guild_id, m.user.id).await {
        Ok(false) => {}
        Ok(true) => return Ok(!test),
        Err(e) => {
            // The next update looks at this name again.
            app.punished_names.lock().unwrap().remove(&key);
            if !test {
                hold_back(app, m.guild_id, m.user.id.get(), action, NAME_WHY).await;
            }
            return Err(e);
        }
    }
    let (user, d) = (m.user.id.get(), Detail::default());
    if test {
        test_only(app, m.guild_id, user, action, NAME_WHY, d).await;
        return Ok(false);
    }
    punish_or_retry(app, &cfg, m.guild_id, user, action, NAME_WHY, d).await;
    Ok(true)
}

/// What the post-join check remembers for a member it acts on, None when it has nothing to do.
/// Rename leaves the nick out: its own nick would otherwise read as a new name and rename again.
/// A clean nick already hides a bad username, which is all Rename can do.
fn post_join_key(
    g: &GateCfg,
    action: Action,
    user: &String,
    global: Option<&String>,
    nick: Option<&String>,
) -> Option<String> {
    let rename = action == Action::Rename;
    let hidden = rename && nick.is_some_and(|n| !g.name_matches(&names(&[Some(n)])));
    if hidden || !g.name_matches(&names(&[Some(user), global, nick])) {
        return None;
    }
    let global = global.map_or("", |s| s.as_str());
    let nick = nick.filter(|_| !rename).map_or("", |s| s.as_str());
    Some(format!("{user}\0{global}\0{nick}"))
}

/// Bots added by the owner or an Extra Owner may skip the account filters; Trusted Admins and
/// other admins do not count, so one taken-over admin account cannot let a bot in.
fn vouches(level: &Level) -> bool {
    matches!(level, Level::Owner | Level::ExtraOwner)
}

/// What the Join Gate log and records add to the reason: the filters that matched and, for a
/// bot, who added it.
#[derive(Default, Clone, Copy)]
pub(crate) struct Detail<'a> {
    pub filters: &'a [&'a str],
    pub is_bot: bool,
    pub adder: Option<u64>,
}

/// The Invite Used log; `group` is the size of a group match.
pub(crate) fn invite_log(uid: u64, code: &str, inviter: u64, group: Option<usize>) -> Log {
    let mut log = Log::new("Invite Used", DONE)
        .user("Member", uid)
        .line("Invite", &format!("`{code}`"))
        .user("Inviter", inviter);
    let mut n = String::new();
    if let Some(g) = group {
        n = format!("Matched together with {g} joins");
        log = log.line("Group", &n);
    }
    log.var("member", &brim_logging::embed::user(uid))
        .var("code", code)
        .var("inviter", &brim_logging::embed::user(inviter))
        .var("group", &n)
}

/// The Join Gate log of one punishment; `failed` is Discord's refusal.
pub(crate) fn gate_log(
    user: u64,
    action: Action,
    why: &str,
    d: Detail,
    failed: Option<&str>,
) -> Log {
    let kind = format!("{action:?}");
    let log = Log::new("Join Gate", if failed.is_some() { RED } else { ORANGE })
        .user("Member", user)
        .line("Action", &format!("`{kind}`"))
        .var("kind", &kind);
    let mut log = gate_facts(log, user, why, d);
    if let Some(e) = failed {
        log = log.text(&format!("{NO} **Failed:** {e}"));
    }
    log.var("refused", failed.unwrap_or(""))
}

/// The Join Gate log of a punishment that test mode held back.
pub(crate) fn test_log(user: u64, action: Action, why: &str, d: Detail) -> Log {
    let would = match action {
        Action::Log => "Log only",
        Action::Rename => "Rename the member",
        Action::Warn => "Warn the member",
        Action::Timeout(_) => "Time out the member",
        Action::Kick => "Kick the member",
        Action::Ban => "Ban the member",
    };
    let log = Log::new("Join Gate (test mode)", ORANGE)
        .entry("log.join_gate.test_mode")
        .user("Member", user)
        .test_mode(would);
    gate_facts(log, user, why, d)
}

/// The lines both Join Gate logs end with: the reason, the filters and who added a bot.
fn gate_facts(mut log: Log, user: u64, why: &str, d: Detail) -> Log {
    log = log
        .line("Reason", why)
        .var("member", &brim_logging::embed::user(user))
        .var("reason", why);
    let filters = d.filters.join(", ");
    if !d.filters.is_empty() {
        log = log.line("Filters", &filters);
    }
    let mut bot = String::new();
    if d.is_bot {
        let by = d
            .adder
            .map_or("an unknown member".into(), brim_core::people::person);
        bot = format!("Yes, added by {by}");
        log = log.line("Bot", &bot);
    }
    log.var("filters", &filters).var("bot", &bot)
}

/// Saves the punishment for the dashboard's Join Gate records; `action` as the `Action` name.
pub(crate) async fn record(
    app: &App,
    gid: Id<GuildMarker>,
    user: u64,
    (action, why, d): (&str, &str, Detail<'_>),
    failed: Option<&str>,
) {
    let saved = sqlx::query(
        "INSERT INTO joingate_actions (guild_id, user_id, is_bot, adder_id, filters, reason, action, ok, error)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9)",
    )
    .bind(gid.get() as i64)
    .bind(user as i64)
    .bind(d.is_bot)
    .bind(d.adder.map(|a| a as i64))
    .bind(serde_json::json!(d.filters))
    .bind(why)
    .bind(action)
    .bind(failed.is_none())
    .bind(failed)
    .execute(&app.pool)
    .await;
    if let Err(e) = saved {
        tracing::warn!(?e, "saving the join gate record failed");
    }
    if failed.is_none() {
        count(app, gid, action, why).await;
    }
}

/// Counts a raid event (`raid`, `raid_caught`, `raid_stopped`) of a join or voice raid.
pub(crate) fn raid_count(app: &App, gid: Id<GuildMarker>, kind: &'static str, raid: &str, n: u64) {
    brim_core::stats::spawn(&app.pool, gid.get() as i64, kind, raid, n as i64, None);
}

/// The stats count of a done Join Gate or join raid action: `Ban`, `Timeout(600)` count as `ban`,
/// `timeout`. Only Brim's warn is a case, which already counts through `mod_actions`.
async fn count(app: &App, gid: Id<GuildMarker>, action: &str, why: &str) {
    let kind = action
        .split(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    // Test mode did nothing.
    if kind == "warn" || action.starts_with(TEST_MODE) {
        return;
    }
    let feature = if why == RAID_WHY {
        "join_raid"
    } else {
        "joingate"
    };
    let r = async {
        let mut c = app.pool.acquire().await?;
        brim_core::stats::record(&mut c, gid.get() as i64, &kind, feature, 1, None).await?;
        anyhow::Ok(())
    };
    if let Err(e) = r.await {
        tracing::warn!(?e, "counting a join gate action failed");
    }
}

/// With no log channel at all, the owner hears once that Join Gate acts without a log.
async fn no_log_channel(app: &App, gid: Id<GuildMarker>) {
    static TOLD: std::sync::Mutex<std::collections::BTreeSet<u64>> =
        std::sync::Mutex::new(std::collections::BTreeSet::new());
    if TOLD.lock().unwrap().insert(gid.get()) {
        reply::dm_owner(app, gid, "dm.owner_alert", "Brim's Join Gate punished a member, but your server has no log channel, so only the Join Gate Log on the dashboard shows it. Pick a log channel on the dashboard.").await;
    }
}

/// The reason of a join raid punishment; the stats count it apart from other Join Gate actions.
const RAID_WHY: &str = "join raid";

/// The reason of the punishment of whoever added a bot without permission.
const ADDER_WHY: &str = "adding a bot without permission";

/// The reason when the username filter hits a changed name.
const NAME_WHY: &str = "username filter";

/// Whether a punishment with this reason is the Join Gate's own, so its test mode covers it.
fn gate_why(why: &str) -> bool {
    why.starts_with("join gate") || why == ADDER_WHY || why == NAME_WHY
}

/// Test mode holds back every action that does something to the member; Log does nothing anyway.
fn only_logs(g: &GateCfg, action: Action) -> bool {
    g.test_mode && !matches!(action, Action::Log | Action::Timeout(..=-1))
}

/// What the Join Gate records say instead of the action in test mode.
fn test_kind(action: Action) -> String {
    format!("{TEST_MODE}: would be {}", punished(action))
}

/// [`punish_or_retry`] for the Join Gate's own filters; its test mode only logs. True when the
/// punishment was done.
async fn gate_punish(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    user: u64,
    action: Action,
    why: &str,
    detail: Detail<'_>,
) -> bool {
    if only_logs(&cfg.joingate, action) {
        test_only(app, gid, user, action, why, detail).await;
        return false;
    }
    punish_or_retry(app, cfg, gid, user, action, why, detail).await
}

/// Test mode: the Join Gate record and log of a punishment that is not done.
async fn test_only(
    app: &App,
    gid: Id<GuildMarker>,
    user: u64,
    action: Action,
    why: &str,
    detail: Detail<'_>,
) {
    let kind = test_kind(action);
    record(app, gid, user, (&kind, why, detail), None).await;
    let log = test_log(user, action, why, detail);
    if let Err(e) = send_log(app, gid.get(), LogKind::JoinGate, log).await {
        tracing::warn!(?e, "join gate test mode log failed");
    }
}

/// The nick Join Gate's Rename action sets.
const RENAMED: &str = "Moderated Nickname";

/// A punishment Discord refused (role too low, permission missing) is shown to staff, not
/// only written to the container log.
pub(crate) async fn punish(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    user: u64,
    action: Action,
    why: &str,
    detail: Detail<'_>,
) -> Result<()> {
    tell(app, cfg, gid, user, action, why).await;
    act(app, cfg, gid, user, action, why, detail).await
}

/// The Join Gate DM of a punishment, if the server sends one. Before the action: a kicked or
/// banned member cannot be reached afterwards.
async fn tell(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    user: u64,
    action: Action,
    why: &str,
) {
    let uid = Id::new(user);
    let punishing = !matches!(
        action,
        Action::Log | Action::Rename | Action::Timeout(..=-1)
    );
    // No DM tells of a punishment that Brim then does not send, or lacks the permission for.
    let cannot = || async {
        // A renamed member or a bot's adder can rank above Brim: that takes a member read. A
        // joiner cannot, so a raid reads none. A warn needs no rank.
        if action != Action::Warn && (why == NAME_WHY || why == ADDER_WHY) {
            return !crate::automod::may_remove(app, gid, uid, action).await;
        }
        crate::discord_health::refusing(gid.get(), action)
            || app
                .guild_info(gid)
                .await
                .is_ok_and(|i| !crate::discord_health::permitted(&i, action))
    };
    // Near Discord's limit of refused calls a DM can wait: a closed DM counts as one.
    if punishing && cfg.joingate.dm_punished && !crate::discord_health::busy() && !cannot().await {
        let mut text = if cfg.misc.show_reason_on_auto {
            format!("Automod action: {action:?} ({why})")
        } else {
            format!("Automod action: {action:?}")
        };
        if cfg.joingate.expose_min_age && why.starts_with("join gate") {
            let min = duration(cfg.joingate.min_age_ms() / 1000);
            text.push_str(&format!("\nMinimum account age: `{min}`"));
        }
        let note =
            crate::appeals::note(&cfg.appeals, &cfg.misc.ban_appeal_message, gid).filter(|_| {
                match action {
                    Action::Ban => true,
                    // Short automatic timeouts (5 minutes or less) get no appeal link.
                    Action::Timeout(0) => cfg.misc.timeout_secs() > 300,
                    Action::Timeout(ms) => ms > 300_000,
                    _ => false,
                }
            });
        let text = note.map_or(text.clone(), |n| format!("{text}\n{n}"));
        reply::dm_msg(app, Some(gid), uid, "dm.join_gate", &[("text", &text)], &[]).await;
    }
}

/// [`punish`] without the DM.
async fn act(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    user: u64,
    action: Action,
    why: &str,
    detail: Detail<'_>,
) -> Result<()> {
    let uid = Id::new(user);
    match action {
        Action::Log => {}
        Action::Rename => {
            let Some(m) = crate::http_err::member(&app.http, gid, uid).await? else {
                return Ok(());
            };
            let bot = m.user.bot;
            let old = m.nick.or(m.user.global_name).unwrap_or(m.user.name);
            let names = (old.as_str(), RENAMED);
            let done = crate::dehoist::rename(
                app,
                gid,
                (uid, bot),
                &m.roles,
                names,
                "Join Gate: username filter",
            )
            .await;
            match done {
                Ok(None) => {}
                // Recorded and logged like a refusal, so staff see why the name stayed.
                Ok(Some(skip)) => {
                    // Past the cap: forget the name so the next update tries again.
                    if skip == crate::dehoist::CAPPED {
                        app.punished_names
                            .lock()
                            .unwrap()
                            .remove(&(gid.get(), user));
                    }
                    let reason = format!("rename skipped: {skip}");
                    finish(app, cfg, gid, user, (action, why, detail), Some(&reason)).await;
                    return Ok(());
                }
                Err(e) => {
                    let reason = crate::http_err::why(&e);
                    finish(app, cfg, gid, user, (action, why, detail), Some(&reason)).await;
                    return Err(e);
                }
            }
        }
        Action::Warn => {
            // One warn at a time per member, as in Auto Mod and `?warn`.
            let lock = crate::automod::WARNS.of((gid.get(), uid.get()));
            let _turn = lock.lock().await;
            cases::create(
                &app.pool,
                NewCase {
                    guild_id: gid.get() as i64,
                    kind: "warn",
                    user_id: user as i64,
                    mod_id: app.me.get() as i64,
                    reason: Some(why),
                    points: cfg.misc.warn_base_points,
                    duration_s: None,
                    proof: None,
                    inverse: None,
                    feature: "joingate",
                },
            )
            .await?;
            // The warn landed, also when its warn-point punishment fails.
            if let Err(e) = warn_actions(app, cfg, gid, uid).await {
                finish(app, cfg, gid, user, (action, why, detail), None).await;
                return Err(e);
            }
        }
        Action::Timeout(..=-1) => return Ok(()),
        // The server keeps refusing Brim, or Brim may not take the raid's action: sending more
        // would count towards Discord's block of the bot in every server.
        Action::Timeout(_) | Action::Kick | Action::Ban
            if crate::discord_health::refusing(gid.get(), action) =>
        {
            let e = anyhow::Error::new(crate::discord_health::Refusing);
            finish(
                app,
                cfg,
                gid,
                user,
                (action, why, detail),
                Some(&e.to_string()),
            )
            .await;
            return Err(e);
        }
        Action::Timeout(_) | Action::Kick | Action::Ban => {
            let done = match action {
                Action::Timeout(ms) => {
                    let secs = match ms {
                        0 => cfg.misc.timeout_secs() as i64,
                        ms => ms / 1000,
                    };
                    timeout(app, gid, uid, secs, "Join Gate").await
                }
                Action::Kick => app
                    .http
                    .remove_guild_member(gid, uid)
                    .await
                    .map(drop)
                    .map_err(Into::into),
                // The reason tells a Raider List ban apart when the list lifts its bans.
                _ => crate::bans::ban(app, gid, uid, why).await,
            };
            if let Err(e) = done {
                // `bans::ban` counts its own.
                if action != Action::Ban && crate::discord_health::note(gid.get(), action, &e) {
                    crate::discord_health::tell(app, gid.get()).await;
                }
                // Logged like a success, so a refused kick still shows up in the Join Gate log.
                let reason = crate::http_err::why(&e);
                finish(app, cfg, gid, user, (action, why, detail), Some(&reason)).await;
                return Err(e);
            }
            if action == Action::Ban {
                crate::scheduler::forget_jobs(app, gid, user, crate::scheduler::BANNED, None).await;
            }
        }
    }
    finish(app, cfg, gid, user, (action, why, detail), None).await;
    Ok(())
}

/// A raid punishment: one that failed without a refusal (5xx, timeout) is tried again from a
/// `raid_punish` job, so an outage during a raid does not let a raider stay. True when it worked.
pub(crate) async fn punish_or_retry(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    user: u64,
    action: Action,
    why: &str,
    detail: Detail<'_>,
) -> bool {
    let Err(e) = punish(app, cfg, gid, user, action, why, detail).await else {
        return true;
    };
    tracing::warn!(?e, user, why, "punishing a raider failed");
    // A warn writes its case before anything can fail, so it is never retried.
    let retries = matches!(action, Action::Timeout(_) | Action::Kick | Action::Ban);
    if !retries || crate::http_err::refused(&e) {
        return false;
    }
    queue_retry(app, gid, user, action, why).await;
    false
}

/// Owner, EO or TA, from the join's own data: no member fetch per join in a raid.
async fn joiner_immune(app: &App, m: &MemberAdd) -> Result<bool> {
    // A bot is never Owner, EO or TA: no read that could hold back its kick.
    if m.user.bot {
        return Ok(false);
    }
    immune_by_id(app, m.guild_id, m.user.id.get(), m.user.bot).await
}

/// Owner, EO or TA, from what an event gave: a DB read, no member fetch.
async fn immune_by_id(app: &App, gid: Id<GuildMarker>, user: u64, bot: bool) -> Result<bool> {
    let owner = app.guild_info(gid).await?.owner;
    let (g, o, u) = (gid.get() as i64, owner.get() as i64, user as i64);
    let level = brim_core::permits::resolve(&app.pool, g, o, u, bot).await?;
    Ok(level.immune())
}

/// A punishment held back because the target's immunity is unread: a kick, ban or timeout waits
/// for the `raid_punish` job, which reads it again; a lighter one is dropped.
async fn hold_back(app: &App, gid: Id<GuildMarker>, user: u64, action: Action, why: &str) {
    if matches!(action, Action::Timeout(_) | Action::Kick | Action::Ban) {
        queue_held(app, gid, user, action, why).await;
    }
}

/// [`queue_retry`] for a punishment not tried yet: the job also sends its DM.
pub(crate) async fn queue_held(
    app: &App,
    gid: Id<GuildMarker>,
    user: u64,
    action: Action,
    why: &str,
) {
    queue(app, gid, user, serde_json::json!(action), why, true).await;
}

/// The `action` of a `raid_punish` job for the Raider List's quarantine.
const QUARANTINE_RETRY: &str = "Quarantine";

/// Queues a `raid_punish` job in 30 s; it checks immunity and the Raider List's Allow again.
pub(crate) async fn queue_retry(
    app: &App,
    gid: Id<GuildMarker>,
    user: u64,
    action: Action,
    why: &str,
) {
    queue(app, gid, user, serde_json::json!(action), why, false).await;
}

/// [`queue_retry`] for the Raider List's quarantine.
pub(crate) async fn queue_quarantine_retry(app: &App, gid: Id<GuildMarker>, user: u64, why: &str) {
    queue(app, gid, user, QUARANTINE_RETRY.into(), why, false).await;
}

async fn queue(
    app: &App,
    gid: Id<GuildMarker>,
    user: u64,
    action: serde_json::Value,
    why: &str,
    tell: bool,
) {
    let rank = match action.as_str() {
        Some("Ban") => 4,
        Some("Kick") => 3,
        Some(QUARANTINE_RETRY) => 2,
        _ => 1,
    };
    let mut job = serde_json::json!({ "user": user, "action": action, "why": why });
    if tell {
        job["tell"] = true.into();
    }
    // Test mode drops the Join Gate's own retries when they run, so none may stand in for this one.
    if !gate_why(why) && app.cfg(gid.get()).await.is_ok_and(|c| c.joingate.test_mode) {
        let dropped = sqlx::query(
            "DELETE FROM scheduled_jobs
             WHERE guild_id = $1 AND kind = 'raid_punish' AND payload->>'user' = $2
               AND (waiting OR locked_until IS NULL OR locked_until < now())
               AND (payload->>'why' LIKE 'join gate%' OR payload->>'why' = ANY($3))",
        )
        .bind(gid.get() as i64)
        .bind(user.to_string())
        .bind(vec![ADDER_WHY, NAME_WHY])
        .execute(&app.pool)
        .await;
        if let Err(e) = dropped {
            tracing::warn!(?e, user, "dropping the join gate retry failed");
        }
    }
    // One pending retry per member, with the harshest action: the join lock, the Raider List, the
    // raid and the Join Gate can each queue one for the same joiner, and each run punishes.
    // shortcut: two retries queued at the same instant for one member can both insert; a job
    // being run (leased) does not count. Both only repeat a punishment Discord treats as done.
    let queued = sqlx::query(
        "WITH pending AS (
           SELECT id, CASE payload->>'action' WHEN 'Ban' THEN 4 WHEN 'Kick' THEN 3
                             WHEN 'Quarantine' THEN 2 ELSE 1 END AS rank
           FROM scheduled_jobs
           WHERE guild_id = $1 AND kind = 'raid_punish' AND payload->>'user' = $2
             AND (waiting OR locked_until IS NULL OR locked_until < now())
           FOR UPDATE),
         harsher AS (
           -- A retry after a try that told the member ends the pending job's DM.
           UPDATE scheduled_jobs s
           SET payload = CASE WHEN p.rank < $4 THEN $3 ELSE s.payload - 'tell' END
           FROM pending p
           WHERE s.id = p.id
             AND (p.rank < $4 OR NOT $3 ? 'tell' AND $3->>'action' <> 'Quarantine'))
         INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at)
         SELECT $1, 'raid_punish', $3, to_timestamp($5::float8)
         WHERE NOT EXISTS (SELECT 1 FROM pending)",
    )
    .bind(gid.get() as i64)
    .bind(user.to_string())
    .bind(job)
    .bind(rank)
    .bind((now_secs() + 30) as f64)
    .execute(&app.pool)
    .await;
    if let Err(e) = queued {
        tracing::error!(?e, user, "queueing the raid punishment retry failed");
    }
}

/// The invite a joiner used, learned after raid detection: kept for the raid log.
async fn note_invite(app: &App, gid: Id<GuildMarker>, user: u64, invite: &str, code: Option<&str>) {
    // The detector keeps it for raid rows not written yet (a raid that triggers after this join
    // gets a new code); rows already written are updated under either code.
    let now = app.raids.lock().unwrap().get_mut(&gid.get()).map(|d| {
        d.note(user, false, Some(invite));
        d.code.clone()
    });
    let codes: Vec<&str> = [code, now.as_deref()].into_iter().flatten().collect();
    let r = sqlx::query(
        "UPDATE raid_log SET invite_code = $3
         WHERE guild_id = $1 AND user_id = $2 AND code = ANY($4) AND invite_code IS NULL",
    )
    .bind(gid.get() as i64)
    .bind(user as i64)
    .bind(invite)
    .bind(&codes)
    .execute(&app.pool)
    .await;
    if let Err(e) = r {
        tracing::warn!(?e, "saving the raid log invite failed");
    }
}

/// The `raid_punish` job. Someone made staff or let back in since is left alone (staff's unban,
/// appeal or Allow also drop the job). A refusal is final (the failed punishment is already
/// logged); anything else fails the job, so the scheduler tries again.
pub(crate) async fn punish_job(
    app: &App,
    gid: Id<GuildMarker>,
    p: &serde_json::Value,
) -> Result<()> {
    use anyhow::Context;
    let user = crate::scheduler::need(p, "user")?;
    let why = p["why"].as_str().context("job payload has no why")?;
    if app.is_immune(gid, Id::new(user)).await? || crate::raiders::allowed(app, gid, user).await? {
        return Ok(());
    }
    if p["action"] == QUARANTINE_RETRY {
        return match crate::raiders::join::retry_quarantine(app, gid, user, why).await {
            Err(e) if !crate::http_err::refused(&e) => Err(e),
            _ => Ok(()),
        };
    }
    let action: Action = serde_json::from_value(p["action"].clone())?;
    let cfg = app.cfg(gid.get()).await?;
    // Queued before test mode went on.
    if cfg.joingate.test_mode && gate_why(why) {
        return Ok(());
    }
    // Held back before any try: the DM goes now. The mark comes off first, so it goes once.
    if p["tell"] == true && claim_dm(app, gid, user).await? {
        // A retry runs later: the member can have left, or rank above Brim now.
        let works = !matches!(action, Action::Kick | Action::Ban)
            || crate::automod::may_remove(app, gid, Id::new(user), action).await;
        if works {
            tell(app, &cfg, gid, user, action, why).await;
        }
    }
    match act(app, &cfg, gid, user, action, why, Detail::default()).await {
        Err(e) if !crate::http_err::refused(&e) => Err(e),
        Err(_) => Ok(()),
        Ok(()) => {
            crate::raiders::join::retried(app, gid, user, action, why).await;
            Ok(())
        }
    }
}

/// Takes the DM mark off the member's pending `raid_punish` jobs. True when there was one.
async fn claim_dm(app: &App, gid: Id<GuildMarker>, user: u64) -> Result<bool> {
    let claimed = sqlx::query(
        "UPDATE scheduled_jobs SET payload = payload - 'tell'
         WHERE guild_id = $1 AND kind = 'raid_punish' AND payload->>'user' = $2
           AND payload ? 'tell'",
    )
    .bind(gid.get() as i64)
    .bind(user.to_string())
    .execute(&app.pool)
    .await?;
    Ok(claimed.rows_affected() > 0)
}

/// Records and logs a punishment, done or `failed`. A failed log is only logged: `punish` fails
/// only when the action did, so a retry never punishes twice.
async fn finish(
    app: &App,
    cfg: &GuildCfg,
    gid: Id<GuildMarker>,
    user: u64,
    what: (Action, &str, Detail<'_>),
    failed: Option<&str>,
) {
    let (action, why, detail) = what;
    let name = format!("{action:?}");
    record(app, gid, user, (&name, why, detail), failed).await;
    if cfg.logging.target(LogKind::JoinGate, None).is_none() {
        no_log_channel(app, gid).await;
    }
    let log = gate_log(user, action, why, detail, failed);
    if let Err(e) = send_log(app, gid.get(), LogKind::JoinGate, log).await {
        tracing::warn!(?e, "join gate log failed");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_kick_and_ban_remove_the_joiner() {
        assert!(removes(Action::Kick) && removes(Action::Ban));
        for a in [
            Action::Log,
            Action::Rename,
            Action::Warn,
            Action::Timeout(0),
        ] {
            assert!(!removes(a), "{a:?}");
        }
    }

    #[test]
    fn only_the_owner_and_extra_owners_vouch_for_bots() {
        assert!(vouches(&Level::Owner));
        assert!(vouches(&Level::ExtraOwner));
        assert!(!vouches(&Level::TrustedAdmin));
        assert!(!vouches(&Level::None));
    }

    #[test]
    fn rename_does_not_loop_on_its_own_nick() {
        let g = GateCfg {
            username_terms: vec!["raid".into()],
            ..Default::default()
        };
        let s = |v: &str| v.to_string();
        let (bad, clean, renamed) = (s("raidbot"), s("bob"), s(RENAMED));
        let key = |a, nick: Option<&String>| post_join_key(&g, a, &bad, None, nick);
        // Rename: one key before and after its own nick, and a clean nick needs nothing.
        assert_eq!(key(Action::Rename, None), Some(s("raidbot\0\0")));
        assert_eq!(key(Action::Rename, Some(&renamed)), None);
        let bad_nick = s("raid2");
        assert_eq!(
            key(Action::Rename, Some(&bad_nick)),
            key(Action::Rename, None)
        );
        // Other actions keep the nick, so a new bad nick acts again.
        assert_eq!(
            key(Action::Kick, Some(&renamed)),
            Some(format!("raidbot\0\0{RENAMED}"))
        );
        // A clean username with a bad nick is renamed; a clean name is left alone.
        assert!(post_join_key(&g, Action::Rename, &clean, None, Some(&bad_nick)).is_some());
        assert_eq!(post_join_key(&g, Action::Kick, &clean, None, None), None);
    }

    #[test]
    fn gate_log_names_filters_bot_and_failure() {
        let d = Detail {
            filters: &["No Avatar", "Suspicious Account"],
            is_bot: true,
            adder: Some(5),
        };
        let e = gate_log(9, Action::Kick, "join gate", d, Some("Missing Permissions")).build();
        let text = serde_json::to_string(&e).unwrap();
        for part in [
            "No Avatar, Suspicious Account",
            "added by <@5>",
            "Missing Permissions",
            "Kick",
        ] {
            assert!(text.contains(part), "{part}: {text}");
        }
        assert_eq!(e.color, Some(RED));
        let human = gate_log(9, Action::Ban, "join raid", Detail::default(), None).build();
        let text = serde_json::to_string(&human).unwrap();
        assert!(!text.contains("Filters") && !text.contains("Bot") && !text.contains("Failed"));
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres.
    #[tokio::test]
    async fn records_keep_the_newest_thousand() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let pool = brim_core::db::connect(&url).await.unwrap();
        let app = App::new(
            twilight_http::Client::new(String::new()),
            twilight_http::Client::new(String::new()),
            pool,
            brim_automod::discord_api::Api::new(""),
            Id::new(1),
        );
        let gid = Id::new(6_110_000_000 + std::process::id() as u64);
        let g = gid.get() as i64;
        // 1000 old-enough rows in one go, then a row older than 30 days.
        sqlx::query("INSERT INTO joingate_actions (guild_id, user_id, reason, action, ok) SELECT $1, n, 'x', 'Kick', true FROM generate_series(1, 1000) n")
            .bind(g)
            .execute(&app.pool)
            .await
            .unwrap();
        sqlx::query("UPDATE joingate_actions SET created_at = now() - interval '31 days' WHERE guild_id = $1 AND user_id = 500")
            .bind(g)
            .execute(&app.pool)
            .await
            .unwrap();
        let d = Detail {
            filters: &["No Avatar"],
            is_bot: true,
            adder: Some(7),
        };
        record(
            &app,
            gid,
            2000,
            ("Kick", "join gate", d),
            Some("Missing Permissions"),
        )
        .await;
        let users: Vec<i64> = sqlx::query_scalar(
            "SELECT user_id FROM joingate_actions WHERE guild_id = $1 ORDER BY id",
        )
        .bind(g)
        .fetch_all(&app.pool)
        .await
        .unwrap();
        // The oldest row and the 31-day-old one are gone, the new one is in.
        assert_eq!(users.len(), 999);
        assert!(!users.contains(&1) && !users.contains(&500) && users.contains(&2000));
        let (filters, ok, error): (serde_json::Value, bool, Option<String>) = sqlx::query_as(
            "SELECT filters, ok, error FROM joingate_actions WHERE guild_id = $1 AND user_id = 2000",
        )
        .bind(g)
        .fetch_one(&app.pool)
        .await
        .unwrap();
        assert_eq!(
            (filters, ok, error.as_deref()),
            (
                serde_json::json!(["No Avatar"]),
                false,
                Some("Missing Permissions")
            )
        );
        sqlx::query("DELETE FROM joingate_actions WHERE guild_id = $1")
            .bind(g)
            .execute(&app.pool)
            .await
            .unwrap();
    }
}
