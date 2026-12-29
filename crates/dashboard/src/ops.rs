use crate::{
    access::Level,
    api::{log_by, log_change, require, Res},
    auth::{self, Sess},
    ApiError, AppState,
};
use axum::{
    extract::{Path, Query, State},
    routing::{get, post},
    Json, Router,
};
use brim_antinuke::{
    security::{
        checks, expression_targets, for_members, log_overwrites, move_under_bot, overwrite_targets,
        setting_fix, strip_targets, stripped, stripped_overwrite, synced_children, Check, Fix,
        Severity, AUTOMOD_WHITELIST, CATCH_CHANNEL, EVERYONE_TO_MAIN, EXPRESSIONS,
        EXPRESSION_PERMS, LOG_FALLBACK, MEMBER_ROLE, MODULES, MOD_LOG, PRIVATE,
        QUARANTINE_CHANNELS, QUARANTINE_ROLE, STANDARD_ACCESS,
    },
    RoleImg,
};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

type ActionRow = (
    i64,
    i64,
    String,
    Option<i64>,
    Option<Value>,
    bool,
    chrono::DateTime<chrono::Utc>,
);

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/guilds/{guild}/score", get(score))
        .route("/api/guilds/{guild}/score/fix", post(fix))
        .route("/api/guilds/{guild}/score/lose", get(lose))
        .route("/api/guilds/{guild}/wizard/on", get(parts_on))
        .route(
            "/api/guilds/{guild}/enforce-permits",
            get(enforce_permits_preview),
        )
        .route("/api/guilds/{guild}/actions", get(actions))
        .route("/api/guilds/{guild}/revert", post(revert))
        .route("/api/guilds/{guild}/rescue", get(rescue_status))
        .route(
            "/api/guilds/{guild}/rescue/regenerate",
            post(rescue_regenerate),
        )
        .route("/api/rescue/claim", post(rescue_claim))
        .route(
            "/api/guilds/{guild}/rescue/give-back",
            post(rescue_give_back),
        )
}

#[derive(Deserialize, Clone)]
pub(crate) struct Role {
    pub id: String,
    #[serde(default)]
    pub name: String,
    pub position: i64,
    #[serde(default)]
    pub managed: bool,
    permissions: String,
    #[serde(default)]
    pub color: u32,
}

impl Role {
    pub fn perms(&self) -> u64 {
        self.permissions.parse().unwrap_or(0)
    }

    /// [`brim_core::roles::unfit`]; `position` is already a rank.
    pub fn unfit(&self, guild: i64, bot_pos: i64) -> Option<&'static str> {
        let id = self.id.parse().unwrap_or(0);
        brim_core::roles::unfit(guild as u64, id, self.managed, self.position, bot_pos)
    }
}

/// Positions are ranks in Discord's order (ties broken by id), as in `recovery::live_image`.
/// For checks: what Brim knows ([`crate::discord::Discord::known`]); Discord itself refuses a write
/// above Brim's role.
async fn roles_of(st: &AppState, guild: i64) -> Result<Vec<Role>, ApiError> {
    let mut roles: Vec<Role> =
        serde_json::from_value(st.discord.known(&format!("/guilds/{guild}/roles")).await?)
            .map_err(anyhow::Error::from)?;
    let rank = brim_core::roles::ranks(
        roles
            .iter()
            .map(|r| (r.id.parse().unwrap_or(0), r.position)),
        guild as u64,
    );
    for r in &mut roles {
        r.position = rank[&r.id.parse().unwrap_or(0)];
    }
    Ok(roles)
}

/// Guild roles and the position of the bot's top role.
pub(crate) async fn roles_and_bot_pos(
    st: &AppState,
    guild: i64,
) -> Result<(Vec<Role>, i64), ApiError> {
    let (roles, mine) = roles_and_mine(st, guild).await?;
    let bot_pos = top_of(&roles, &mine);
    Ok((roles, bot_pos))
}

/// The position list that puts role `q` right below the bot, from Discord's own role list `raw`.
/// None when it stands there.
fn under_bot(raw: &Value, guild: u64, mine: &[u64], q: u64) -> Option<Value> {
    use brim_core::roles::{below, order, order_body, top_of, Order};
    let raw: std::collections::HashMap<u64, i64> = raw
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| Some((r["id"].as_str()?.parse().ok()?, r["position"].as_i64()?)))
        .collect();
    let top = top_of(&raw, guild, mine);
    let mut want = below(&raw, guild, top);
    want.retain(|r| *r != q);
    want.insert(0, q);
    match order(&raw, guild, top, &want) {
        Order::Right => None,
        Order::Send(list) => Some(order_body(&list)),
    }
}

/// Moves the permissions of @everyone (`every`) to the main roles, so that an account without one has
/// none, and to the other bots, which get no main role. `roles` are all roles, `ours` Brim's own and
/// `bot_pos` the place of its highest. The dangerous ones go to nobody, and members get none that
/// are for Admins ([`for_members`]). Gives each role that changes its new permissions, @everyone last: no
/// member is without them in between. Then the bots that lose some because they stand above Brim.
/// The Overview's Fix and a setup both use it.
pub(crate) fn everyone_to_main(
    guild: u64,
    every: u64,
    mains: &[(u64, u64)],
    roles: &[RoleImg],
    ours: &[u64],
    bot_pos: i64,
) -> (Vec<(u64, u64)>, Vec<String>) {
    let member = for_members(every);
    let safe = every & !brim_antinuke::DANGEROUS_PERMS;
    let mut out: Vec<(u64, u64)> = mains.iter().map(|&(r, had)| (r, had | member)).collect();
    let mut lose = vec![];
    for r in roles.iter().filter(|r| r.bot && !ours.contains(&r.id)) {
        // One with Administrator may do everything already.
        if r.permissions & (1 << 3) != 0 || r.permissions & safe == safe {
            continue;
        }
        match r.position < bot_pos {
            true => out.push((r.id, r.permissions | safe)),
            false => lose.push(r.name.clone()),
        }
    }
    out.push((guild, 0));
    out.retain(|(id, p)| {
        let had = roles.iter().find(|r| r.id == *id);
        had.is_none_or(|r| r.permissions != *p)
    });
    (out, lose)
}

/// Highest position among the roles with ids in `mine` (0 = @everyone only).
pub(crate) fn top_of(roles: &[Role], mine: &[String]) -> i64 {
    roles
        .iter()
        .filter(|r| mine.contains(&r.id))
        .map(|r| r.position)
        .max()
        .unwrap_or(0)
}

/// The server's roles and the ids of the bot's own roles.
pub(crate) async fn roles_and_mine(
    st: &AppState,
    guild: i64,
) -> Result<(Vec<Role>, Vec<String>), ApiError> {
    let roles = roles_of(st, guild).await?;
    let me = st.discord.known("/users/@me").await?;
    let me = me["id"].as_str().unwrap_or_default();
    let member = st.discord.known_member(guild, me).await?;
    let mine = member["roles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str().map(String::from))
        .collect();
    Ok((roles, mine))
}

pub(crate) use brim_core::push::live::{live_from, log_channel_ids, overwrite_body, Live, Reads};

/// [`overwrite_body`] with its id, as a channel create or edit lists overwrites.
pub(crate) fn with_id(o: &brim_antinuke::OverwriteImg) -> Value {
    let mut b = overwrite_body(o);
    b["id"] = json!(o.target.to_string());
    b
}

async fn read(st: &AppState, guild: i64) -> Result<Reads, ApiError> {
    let get = |path: String| async move { st.discord.call(Method::GET, &path, None).await };
    // The bot's own id never changes, so it comes from the memo; with its member read (memo too)
    // it runs beside the three server reads.
    let mine = async {
        let me = st.discord.bot_user().await?.to_string();
        let mine = st.discord.member_roles(guild, &me).await?;
        anyhow::Ok((me, mine))
    };
    let (g, roles, channels, (me, mine)) = tokio::try_join!(
        get(format!("/guilds/{guild}")),
        get(format!("/guilds/{guild}/roles")),
        get(format!("/guilds/{guild}/channels")),
        mine,
    )?;
    Ok(Reads {
        g,
        roles,
        channels,
        me,
        mine,
    })
}

/// A read, when it was taken, its push mark and the Discord write count when it began.
type Stored = std::collections::HashMap<(String, i64), (std::time::Instant, String, u64, Reads)>;

/// The last Discord read of a server, for the pages that must show at once (Overview, Channel Setup
/// edits), with the push mark it was taken under.
static READS: std::sync::Mutex<Option<Stored>> = std::sync::Mutex::new(None);
/// An edit uses an older read too, and renews it in the background.
const READS_FRESH: std::time::Duration = std::time::Duration::from_secs(20);
/// A page load uses a read this young as it is, as the GET memo of `discord.rs` does.
const READS_NOW: std::time::Duration = std::time::Duration::from_secs(2);
/// Past this age a page waits for a new read.
const READS_MAX: std::time::Duration = std::time::Duration::from_secs(600);
/// A page load waits this long for a new read, then uses the last one: Discord's rate limit can
/// hold a read for 15 s (the owner's server, 2026-12-08).
const READ_WAIT: std::time::Duration = std::time::Duration::from_millis(1500);

/// Which push of the server ran, and whether it still runs. The bot's push changes Discord, so a
/// read taken under another mark (before the push started or ended) is not used.
async fn push_mark(st: &AppState, guild: i64) -> Result<String, ApiError> {
    let m: Option<String> = sqlx::query_scalar(
        "SELECT coalesce(push_state->>'job', '') || ':' || (pushing IS NOT NULL)::text
         FROM channel_drafts WHERE guild_id = $1",
    )
    .bind(guild)
    .fetch_optional(&st.db)
    .await?;
    Ok(m.unwrap_or_default())
}

/// A fresh read, kept for the pages only when no push started or ended while it read: a read that
/// began before the end of a push holds the server as it was before (PITFALLS.md).
async fn read_stored(st: &AppState, guild: i64) -> Result<Reads, ApiError> {
    let mark = push_mark(st, guild).await?;
    let writes = st.discord.writes();
    let r = read(st, guild).await?;
    if push_mark(st, guild).await? == mark {
        READS
            .lock()
            .unwrap()
            .get_or_insert_with(Default::default)
            .insert(
                (st.discord.api.clone(), guild),
                (std::time::Instant::now(), mark, writes, r.clone()),
            );
    }
    Ok(r)
}

/// The push mark of the stored read of `guild`, for the tests.
/// A test that changed the server in Discord itself: the next page load reads it again.
#[cfg(test)]
pub(crate) fn forget_reads(st: &AppState, guild: i64) {
    let key = (st.discord.api.clone(), guild);
    if let Some(all) = READS.lock().unwrap().as_mut() {
        all.remove(&key);
    }
    st.discord.memo.lock().unwrap().clear();
}

#[cfg(test)]
pub(crate) fn stored_mark(st: &AppState, guild: i64) -> Option<String> {
    let key = (st.discord.api.clone(), guild);
    READS
        .lock()
        .unwrap()
        .as_ref()?
        .get(&key)
        .map(|e| e.1.clone())
}

/// A Discord read of the server that never keeps a page waiting. `edit` (the Channel Setup edits,
/// which send nothing to Discord before Push) uses the last read and renews an older one in the
/// background. A page load uses a read of the last [`READS_NOW`] when nothing was written since,
/// else asks Discord again but waits [`READ_WAIT`] at most, then uses the last read: Discord's
/// rate limit can hold a read for 15 s. While the rate limit holds, it does not wait at all. A read from before a push started or ended is not used.
/// `fresh` is false when the answer is the last read because Discord did not answer in time.
pub(crate) async fn reads_cached(
    st: &AppState,
    guild: i64,
    edit: bool,
) -> Result<(Reads, bool), ApiError> {
    let key = (st.discord.api.clone(), guild);
    let mark = push_mark(st, guild).await?;
    let stored = READS
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(&key).cloned())
        .filter(|(at, m, ..)| at.elapsed() < READS_MAX && *m == mark);
    let renew = || {
        let st = st.clone();
        tokio::spawn(async move { read_stored(&st, guild).await })
    };
    let list = format!("/guilds/{guild}/channels");
    let held = match edit {
        true => None,
        false => st.discord.held(&list).await,
    };
    Ok(match stored {
        Some((at, .., r)) if edit => {
            if at.elapsed() >= READS_FRESH {
                renew();
            }
            (r, true)
        }
        Some((at, _, w, r)) if w == st.discord.writes() && at.elapsed() < READS_NOW => (r, true),
        // Discord holds the channel list back now: the last read at once, a new one meanwhile.
        Some((at, .., r)) if held.is_some() => {
            renew();
            crate::discord::used_known(at.elapsed(), held.unwrap_or_default());
            (r, false)
        }
        Some((at, .., r)) => match tokio::time::timeout(READ_WAIT, renew()).await {
            Ok(Ok(Ok(new))) => (new, true),
            no => {
                let wait = match no {
                    Ok(Ok(Err(ApiError::Wait(wait)))) => wait,
                    _ => std::time::Duration::ZERO,
                };
                crate::discord::used_known(at.elapsed(), wait);
                (r, false)
            }
        },
        None => (read_stored(st, guild).await?, true),
    })
}

/// [`live`] from [`reads_cached`] for a page load.
pub(crate) async fn live_cached(
    st: &AppState,
    guild: i64,
    config: &Value,
) -> Result<(Live, bool), ApiError> {
    let (r, fresh) = reads_cached(st, guild, false).await?;
    Ok((live_from(&st.db, guild, config, r).await?, fresh))
}

/// [`live`] for the Channel Setup edits. Nothing is sent to Discord before Push, so an edit works on
/// the last read (the page load made it) instead of waiting for five Discord calls; Push reads fresh.
pub(crate) async fn live_edit(st: &AppState, guild: i64, config: &Value) -> Result<Live, ApiError> {
    let (r, _) = reads_cached(st, guild, true).await?;
    Ok(live_from(&st.db, guild, config, r).await?)
}

/// [`live`] for the Channel Setup page load: the read is kept for the edits that follow. While
/// Discord holds the read back, it is the last one, and the page says so.
pub(crate) async fn live_keep(st: &AppState, guild: i64, config: &Value) -> Result<Live, ApiError> {
    let r = match read_stored(st, guild).await {
        Err(ApiError::Wait(_)) => reads_cached(st, guild, false).await?.0,
        r => r?,
    };
    Ok(live_from(&st.db, guild, config, r).await?)
}

pub(crate) async fn live(st: &AppState, guild: i64, config: &Value) -> Result<Live, ApiError> {
    let r = read(st, guild).await?;
    Ok(live_from(&st.db, guild, config, r).await?)
}

pub(crate) async fn score(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    let level = require(&st, &s, guild, Level::Viewer, false).await?;
    let (_, config) = crate::store::current(&st.db, guild).await?;
    let (l, fresh) = live_cached(&st, guild, &config).await?;
    let marked: bool =
        sqlx::query_scalar("select exists(select 1 from guild_setup_done where guild_id = $1)")
            .bind(guild)
            .fetch_one(&st.db)
            .await?;
    // A server set up before the marker existed counts as set up when the basics are there.
    let setup_done =
        marked || (l.setup.quarantine_role.is_some() && !l.setup.main_roles.is_empty());
    let mut rows = checks(
        &l.safety,
        &l.image.roles,
        &l.image.channels,
        l.bot_pos,
        &l.setup,
    );
    rows.extend(crate::channels::overview_check(&st, guild, &config, &l).await?);
    rows.extend(crate::staff_role::overview_check(&st, guild, &l.image.roles, l.bot_pos).await?);
    rows.extend(crate::staff_role::given_check(&st, guild, &config).await?);
    rows.extend(
        crate::exempt_roles::overview_check(&st, guild, &config, &l.image.roles, level).await?,
    );
    rows.extend(crate::msghooks::overview_check(&st, guild, &l.image.channels).await?);
    rows.extend(crate::forms::overview_check(&st, guild, &l.image.channels).await?);
    rows.extend(crate::msgdead::overview_check(&st, guild, &config).await?);
    rows.extend(crate::feeds::overview_check(&st, guild, &config, &l.image.channels).await?);
    if crate::overview::on(&config, "voice") {
        rows.extend(crate::voice::overview_check(&config, &l.image.channels));
    }
    // Its rows name paused and kept permit holders, which Viewers do not see (security review).
    if level > Level::Viewer {
        rows.extend(handover_check(&st, guild).await?);
    }
    let staff = brim_core::permits::all_staff_roles(&st.db, guild).await?;
    let staff_u = crate::channel_access::live_staff(
        &staff.iter().map(|&r| r as u64).collect::<Vec<_>>(),
        &l.image.roles,
    );
    rows.extend(crate::channel_access::staff_access_check(
        &l.image.channels,
        &staff_u,
        &log_channel_ids(&config),
    ));
    rows.extend(brim_antinuke::security::staff_hoist_check(
        &l.image.roles,
        &brim_core::permits::grouped_staff_roles(&st.db, guild).await?,
        l.bot_pos,
    ));
    rows.extend(brim_antinuke::security::catch_gone_check(
        &l.image.channels,
        config["catch"]["channel"]
            .as_str()
            .and_then(|x| x.parse().ok()),
        crate::overview::on(&config, "catch"),
    ));
    rows.extend(brim_antinuke::security::golden_name_check(
        &l.image.channels,
        config["catch"]["channel"]
            .as_str()
            .and_then(|x| x.parse().ok()),
        crate::overview::on(&config, "catch"),
    ));
    rows.extend(brim_antinuke::security::catch_files_check(
        &l.image.channels,
        config["catch"]["channel"]
            .as_str()
            .and_then(|x| x.parse().ok()),
        crate::overview::on(&config, "catch"),
    ));
    let lost = crate::sections::lost_logs(&st, guild, &config, &l.image.channels).await?;
    rows.extend(brim_antinuke::security::ticket_log_check(
        &l.image.channels,
        // Only while Tickets runs (B52).
        config["tickets"]["log_channel"]
            .as_str()
            .filter(|_| crate::overview::on(&config, "tickets"))
            .and_then(|x| x.parse().ok()),
        &lost.iter().map(|c| c.0).collect::<Vec<_>>(),
    ));
    // The same channels Auto Setup asks about moving (question 10).
    rows.extend(brim_antinuke::security::loose_check(
        crate::channel_access::loose_in(&st, guild, &config, &l.image.channels)
            .await
            .unwrap_or(0),
    ));
    rows.extend(brim_antinuke::security::bot_hoist_check(
        &l.image.roles,
        &l.setup.bot_roles,
    ));
    rows.extend(brim_antinuke::security::staff_mention_note(
        &l.image.roles,
        &staff,
    ));
    // The standard set hides channels from members without the main role: shown only while
    // verification hands that role out to new members.
    rows.extend(
        crate::channel_access::overview_check(
            &st,
            guild,
            &l.image.channels,
            &l.image.roles,
            &config,
        )
        .await?,
    );
    rows.extend(crate::lockdown::paused_rule_checks(&st, guild).await?);
    // D48 (S-h3 6): a section the bot cannot read runs on defaults, Anti-nuke off among them.
    let unread = crate::api::unread_sections(&config);
    if !unread.is_empty() {
        rows.push(Check {
            id: "sections_unread".into(),
            severity: Severity::Bad,
            title: "Settings not read",
            detail: format!(
                "Brim could not read these saved settings and runs them on their defaults (off for most systems, Anti-nuke too): {}. A newer Brim version saved them.",
                unread.join(", ")
            ),
            fix: None,
            steps: brim_antinuke::security::steps("sections_unread"),
        });
    }
    // Owner decision 2026-11-22: suspicious accounts, and members whose appeal was accepted in the
    // last week, get a little more heat.
    let automod = &config["automod"];
    // Its heat counts only with Anti Spam on (on unless switched off).
    if automod["enabled"] == true
        && automod["anti_spam"] != false
        && automod["filters"]["suspicion"]["enabled"] != true
    {
        rows.push(Check {
            id: "suspicion_off".into(),
            severity: Severity::Warn,
            title: "Suspicious account filter off",
            detail: "Accounts with no avatar, very new accounts and members whose appeal was accepted in the last 7 days get no extra automod heat.".into(),
            fix: Some(Fix {
                label: "Turn on",
                role_id: None,
                channel_id: None,
                setting: Some(SUSPICION),
                move_under_bot: false,
            }),
            steps: vec![],
        });
    }
    rows.extend(enforce_permits_check(&config));
    let mut rows = json!(rows);
    let rr = crate::reaction_roles::overview_rows(&st, guild, &config, &l).await?;
    let lock = crate::lockdown::overview_check(
        guild,
        &config,
        &staff,
        &l,
        &st.discord.bot_id().await?,
        brim_core::push::live::no_backup_now(&st.db, guild).await?,
        &crate::lockdown::temp_voice(&st, guild).await?,
    );
    let mut more = crate::overview::rows(&st, guild, &config, &l).await?;
    more.extend(crate::overview_on::rows(&st, guild, &config, &l).await?);
    more.extend(crate::discord_edit::rows(&st, guild).await?);
    more.extend(crate::greetings::rows(&config, &l.guild));
    let kept = crate::rowmodel::kept(&st, guild).await?;
    if let Some(r) = rows.as_array_mut() {
        r.extend(rr);
        r.extend(lock);
        r.extend(more);
        r.extend(crate::security_setup::rows(&config, &kept));
        // One row for missing permissions: the red one carries the steps.
        if r.iter().any(|x| x["id"] == "bot_missing_perms") {
            r.retain(|x| x["id"] != "bot_admin_only");
        }
        let (roles, chans) = (&l.image.roles, &l.image.channels);
        let shut = crate::channel_access::shut_out(&st, guild, &config, roles, chans).await?;
        let on = crate::overview::on(&config, "verification");
        if let Some(role) = shut.filter(|_| !on) {
            r.retain(|x| x["id"] != "module_verification");
            r.push(crate::overview_on::members_shut(&role));
        }
        // It says what is wrong with the role and mends it.
        if let Some(x) = crate::way_in::row(&st, guild, &config, &l).await? {
            r.retain(|o| o["id"] != "given_role_verification" || x["severity"] != "bad");
            r.push(x);
        }
        // Turned on with no role that Brim may give, verification lets nobody in.
        let ids = ["module_verification", crate::overview_on::MEMBERS_SHUT];
        let off = r
            .iter_mut()
            .find(|x| ids.iter().any(|i| x["id"] == *i) && x["fix"].is_object());
        if let Some(x) = off {
            if !may_verify(&st, guild, &config, &l).await? {
                x["fix"] = Value::Null;
                let why = match x["id"] == ids[0] {
                    true => "Verification is off.",
                    false => x["detail"].as_str().unwrap_or_default(),
                };
                x["detail"] = json!(format!("{why}{}", crate::overview_on::NO_PASS_ROLE));
                x["page"] = json!("wizard");
                x["page_label"] = json!("Open setup");
            }
        }
        crate::security_setup::explain(r, &config);
        crate::rowmodel::finish(r, &kept);
        // Viewers do not see who: a member named by id is "a member" for them (owner decision 2026-11-17).
        if level < Level::Editor {
            crate::overview::hide_members(r);
        }
    }
    Ok(Json(
        json!({"rows": rows, "setup_done": setup_done, "fresh": fresh,
            "setup_running": crate::auto_setup::goes(&st.db, guild).await?}),
    ))
}

/// How many members lose access by "Move to main roles" or the standard set: read when the button
/// is pressed, never on the Overview load (the member list is up to 20 pages).
async fn lose(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Admin, false).await?;
    let (_, config) = crate::store::current(&st.db, guild).await?;
    let (l, _) = live_cached(&st, guild, &config).await?;
    Ok(Json(
        match members_without(&st, guild, &l.setup.main_roles).await {
            Ok((n, more)) => json!({"count": n, "more": more}),
            Err(_) => json!({"count": null}),
        },
    ))
}

/// Pages of 1000 members [`members_without`] reads at most.
const MEMBER_PAGES: usize = 20;

/// How many members (not bots) hold none of `main`, and whether there may be more than counted.
pub(crate) async fn members_without(
    st: &AppState,
    guild: i64,
    main: &[u64],
) -> Result<(u64, bool), ApiError> {
    let mut n = 0;
    let more = member_pages(st, guild, |m| {
        let holds = m["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| r.as_str()?.parse::<u64>().ok())
            .any(|r| main.contains(&r));
        if m["user"]["bot"] != true && !holds {
            n += 1;
        }
    })
    .await?;
    Ok((n, more))
}

/// Every role id some member holds; `None` when there are more members than [`MEMBER_PAGES`] read.
pub(crate) async fn held_roles(st: &AppState, guild: i64) -> Result<Option<Vec<String>>, ApiError> {
    let mut held = std::collections::BTreeSet::new();
    let more = member_pages(st, guild, |m| {
        let ids = m["roles"].as_array().into_iter().flatten();
        held.extend(ids.filter_map(|r| r.as_str().map(String::from)));
    })
    .await?;
    Ok((!more).then(|| held.into_iter().collect()))
}

/// Calls `each` for every member on up to [`MEMBER_PAGES`] pages; `true` when there are more.
pub(crate) async fn member_pages(
    st: &AppState,
    guild: i64,
    mut each: impl FnMut(&Value),
) -> Result<bool, ApiError> {
    let mut after = "0".to_string();
    for _ in 0..MEMBER_PAGES {
        let page = st
            .discord
            .call(
                Method::GET,
                &format!("/guilds/{guild}/members?limit=1000&after={after}"),
                None,
            )
            .await?;
        let page = page.as_array().cloned().unwrap_or_default();
        page.iter().for_each(&mut each);
        match page.last().and_then(|m| m["user"]["id"].as_str()) {
            Some(id) if page.len() == 1000 => after = id.to_string(),
            _ => return Ok(false),
        }
    }
    Ok(true)
}

/// The [`Fix::setting`] that turns on the automod's Suspicious account filter.
const SUSPICION: &str = "enable_suspicion";

/// The [`Fix::setting`] that turns on Remove dangerous roles from members without permits.
const ENFORCE_PERMITS: &str = "enforce_permits";

/// The Overview row while Remove dangerous roles is off (also with no value saved): offered
/// here with the list of who loses roles, never turned on by itself (`MiscCfg::enforce_permits`).
fn enforce_permits_check(config: &Value) -> Option<Check> {
    (config["misc"]["enforce_permits"] != true).then(|| Check {
        id: "enforce_permits_off".into(),
        severity: Severity::Warn,
        title: "Dangerous roles kept without a permit",
        detail: "Members without a permit keep the roles with dangerous permissions they hold now. Brim only takes back such a role when someone gives it.".into(),
        fix: Some(Fix {
            label: "Remove dangerous roles",
            role_id: None,
            channel_id: None,
            setting: Some(ENFORCE_PERMITS),
            move_under_bot: false,
        }),
        steps: vec![],
    })
}

/// The members (not bots) who lose roles once `misc.enforce_permits` is on: no permit, Owner,
/// Extra Owner or Trusted Admin, and a role with dangerous permissions below Brim that is not
/// managed. The same rule as the bot's `antinuke::enforce_permits`. Names only, at most 25.
pub(crate) async fn enforce_permits_preview(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
) -> Res {
    require(&st, &s, guild, crate::access::write_bar("misc").0, false).await?;
    let g = st
        .discord
        .call(Method::GET, &format!("/guilds/{guild}"), None)
        .await?;
    let owner = g["owner_id"]
        .as_str()
        .and_then(|x| x.parse().ok())
        .unwrap_or(0);
    let holders = brim_core::permits::holders(&st.db, guild, owner).await?;
    let (roles, bot_pos) = roles_and_bot_pos(&st, guild).await?;
    // A role lock strips the bits it holds: judge by what the role had before, as the bot does
    // (`lockdown::unlocked_info`), since it is dangerous again once the lock ends.
    let locks: Vec<(sqlx::types::Json<brim_automod::lockdown::Snapshot>,)> =
        sqlx::query_as("select snapshot from lock_snapshots where guild_id = $1")
            .bind(guild)
            .fetch_all(&st.db)
            .await?;
    let saved = |id: &str| {
        locks
            .iter()
            .flat_map(|(l,)| &l.0.role_perms)
            .filter(|(r, _)| r.to_string() == id)
            .fold(0, |a, (_, p)| a | p)
    };
    let held = |r: &Role| r.perms() | saved(&r.id);
    let everyone = roles.iter().find(|r| r.id == guild.to_string());
    let everyone = everyone.map_or(0, held);
    let dangerous: std::collections::HashMap<&str, &str> = roles
        .iter()
        .filter(|r| {
            !r.managed
                && r.position < bot_pos
                && brim_antinuke::dangerous_beyond_everyone(held(r), everyone)
        })
        .map(|r| (r.id.as_str(), r.name.as_str()))
        .collect();
    let (mut count, mut members) = (0u64, vec![]);
    let more = member_pages(&st, guild, |m| {
        let id = m["user"]["id"].as_str().and_then(|x| x.parse::<i64>().ok());
        if m["user"]["bot"] == true || id.is_none_or(|u| holders.contains(&u)) {
            return;
        }
        let lose: Vec<String> = m["roles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| dangerous.get(r.as_str()?))
            .map(|n| format!("@{n}"))
            .collect();
        if lose.is_empty() {
            return;
        }
        count += 1;
        if members.len() < 25 {
            let name = [
                &m["nick"],
                &m["user"]["global_name"],
                &m["user"]["username"],
            ]
            .into_iter()
            .find_map(|v| v.as_str())
            .unwrap_or("Unknown member");
            members.push(json!({"name": name, "roles": lose}));
        }
    })
    .await?;
    Ok(Json(
        json!({"count": count, "more": more, "members": members}),
    ))
}

/// The [`Fix::setting`] that gives back one thing the previous owner set (`role_id` names it:
/// `eo:<user>`, `ta:<user>`, `member:<user>:<permit>`, `role:<role>:<permit>`), or with `role_id` "done" closes the card.
const KEEP_STAFF: &str = "keep_previous_staff";

/// "name (id)" for a user, or the id alone when Discord does not answer.
async fn user_label(st: &AppState, id: i64) -> String {
    match st.discord.user(id).await.ok().flatten() {
        Some(u) if u["username"].is_string() => {
            format!("{} ({id})", u["username"].as_str().unwrap_or_default())
        }
        _ => id.to_string(),
    }
}

async fn role_label(st: &AppState, guild: i64, role: &str) -> String {
    match st.discord.role_name(guild, role).await.ok().flatten() {
        Some(n) => format!("@{n} ({role})"),
        None => role.to_string(),
    }
}

fn keep(entry: String) -> Option<Fix> {
    Some(Fix {
        label: "Keep",
        role_id: Some(entry),
        channel_id: None,
        setting: Some(KEEP_STAFF),
        move_under_bot: false,
    })
}

/// The weaker permits from before the last ownership change that still have members, as
/// "name (<@user> (user), ...)": they stayed on, so the card lists them.
pub(crate) async fn weaker_permits(st: &AppState, guild: i64) -> Result<Vec<String>, ApiError> {
    let held: Vec<(String, Vec<String>)> = sqlx::query_as(
        "select p.name, array_agg(r.user_id::text order by r.user_id) from owner_handovers h
         join permits p on p.guild_id = h.guild_id and p.name = any(h.other_permits)
         join permit_members r on r.permit_id = p.id
         where h.guild_id = $1 group by p.name, p.rank order by p.rank desc, p.name",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    let mut on = vec![];
    for (name, ids) in held {
        let labels: Vec<String> = ids.iter().map(brim_core::people::person).collect();
        on.push(format!("{name} ({})", labels.join(", ")));
    }
    Ok(on)
}

/// After an ownership change the bot paused the previous owner's EO/TA and strong permit members
/// (older rows: roles): one Overview row per paused person or role, kept one by one.
async fn handover_check(st: &AppState, guild: i64) -> Result<Vec<Check>, ApiError> {
    type Row = (i64, Vec<i64>, Vec<i64>, Value, Vec<String>, Vec<i64>);
    let row: Option<Row> = sqlx::query_as(
        "select old_owner, extra_owners, trusted_admins, paused_roles, other_permits, quarantine_whitelist
         from owner_handovers where guild_id = $1 and kept_at is null",
    )
    .bind(guild)
    .fetch_optional(&st.db)
    .await?;
    let Some((old, eo, ta, roles, other, qw)) = row else {
        return Ok(vec![]);
    };
    // (kind, id, permit): "member" for a paused person, "role" for an entry from before 2026-11-15.
    let roles: Vec<(&str, String, String)> = roles
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| {
            let (kind, id) = match r["user"].as_str() {
                Some(u) => ("member", u),
                None => ("role", r["role"].as_str()?),
            };
            Some((kind, id.to_string(), r["permit"].as_str()?.to_string()))
        })
        .collect();
    if eo.is_empty() && ta.is_empty() && qw.is_empty() && roles.is_empty() && other.is_empty() {
        return Ok(vec![]);
    }
    let on = weaker_permits(st, guild).await?;
    let old_label = user_label(st, old).await;
    let mut detail = format!(
        "When this server got a new owner, Brim paused what the previous owner, {old_label}, set. Each row below is one person or role: keep only the ones you trust. Only the server owner can keep them."
    );
    if !on.is_empty() {
        detail.push_str(&format!(
            " These permits from before the change stay on: {}.",
            on.join("; ")
        ));
    }
    let mut rows = vec![Check {
        id: "owner_handover".into(),
        severity: Severity::Warn,
        title: "Ownership changed",
        detail,
        fix: Some(Fix {
            label: "Dismiss, keep nothing more",
            role_id: Some("done".into()),
            channel_id: None,
            setting: Some(KEEP_STAFF),
            move_under_bot: false,
        }),
        steps: vec![],
    }];
    let mark = |id: i64| {
        if id == old {
            ". This is the previous owner."
        } else {
            ""
        }
    };
    for (kind, title, ids) in [
        ("eo", "Paused Extra Owner", &eo),
        ("ta", "Paused Trusted Admin", &ta),
        ("qw", "Paused quarantine whitelist user", &qw),
    ] {
        for &id in ids {
            rows.push(Check {
                id: format!("owner_handover:{kind}:{id}"),
                severity: Severity::Warn,
                title,
                detail: format!("{}{}", user_label(st, id).await, mark(id)),
                fix: keep(format!("{kind}:{id}")),
                steps: vec![],
            });
        }
    }
    for (kind, id, permit) in roles {
        let (title, who) = match kind {
            "member" => ("Paused permit member", brim_core::people::person(&id)),
            _ => ("Paused permit role", role_label(st, guild, &id).await),
        };
        rows.push(Check {
            id: format!("owner_handover:{kind}:{id}:{permit}"),
            severity: Severity::Warn,
            title,
            detail: format!("{who} in the permit {permit}"),
            fix: keep(format!("{kind}:{id}:{permit}")),
            steps: vec![],
        });
    }
    Ok(rows)
}

/// Gives back one paused entry stored at the ownership change, as a config version; "done"
/// closes the card and leaves the rest removed.
async fn keep_staff(st: &AppState, s: &Sess, guild: i64, c: &Value, entry: Option<&str>) -> Res {
    if !crate::api::is_discord_owner(st, s, guild).await? {
        return Err(ApiError::Forbidden(
            "only the server owner can keep the previous owner's staff",
        ));
    }
    let entry = entry.ok_or_else(|| ApiError::BadRequest("name what to keep".into()))?;
    let mut tx = st.db.begin().await?;
    // The config lock first, as the bot's on_owner takes it: the other order deadlocks.
    let (cur, mut config) = crate::store::locked(&mut tx, guild).await?;
    type Paused = (Vec<i64>, Vec<i64>, Value, Vec<String>, Vec<i64>);
    let row: Option<Paused> = sqlx::query_as(
        "select extra_owners, trusted_admins, paused_roles, other_permits, quarantine_whitelist
         from owner_handovers where guild_id = $1 and new_owner = $2 and kept_at is null",
    )
    .bind(guild)
    .bind(s.user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let (mut eo, mut ta, roles, other, mut qw) = row.ok_or(ApiError::NotFound)?;
    let mut roles: Vec<Value> = roles.as_array().cloned().unwrap_or_default();
    let done = entry == "done";
    let what = if done {
        None
    } else {
        let (kind, rest) = entry.split_once(':').ok_or(ApiError::NotFound)?;
        let (list, table, label) = match kind {
            "eo" => (Some(&mut eo), "extra_owners", "Extra Owner"),
            "ta" => (Some(&mut ta), "trusted_admins", "Trusted Admin"),
            "qw" => (Some(&mut qw), "", "quarantine whitelist user"),
            "role" | "member" => (None, "", ""),
            _ => return Err(ApiError::NotFound),
        };
        if let Some(list) = list {
            let id: i64 = rest.parse().map_err(|_| ApiError::NotFound)?;
            if !list.contains(&id) {
                return Err(ApiError::NotFound);
            }
            // A bot is refused here as in any save of these lists: only users (owner decision 11-13).
            let w = match kind {
                "qw" => json!({"antinuke": {"quarantine_whitelist": [rest]}}),
                k => json!({"permits": {k: [rest]}}),
            };
            crate::api::users_only(st, &w, &json!({})).await?;
            list.retain(|u| *u != id);
            if table.is_empty() {
                // The quarantine whitelist lives in the config, so this keep is a config change.
                let w = &mut config["antinuke"]["quarantine_whitelist"];
                if !w.is_array() {
                    *w = json!([]);
                }
                if let Some(a) = w
                    .as_array_mut()
                    .filter(|a| !a.contains(&json!(id.to_string())))
                {
                    a.push(json!(id.to_string()));
                }
            } else {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "insert into {table} (guild_id, user_id) values ($1, $2) on conflict do nothing"
                )))
                .bind(guild)
                .bind(id)
                .execute(&mut *tx)
                .await?;
            }
            Some(format!("the {label} {}", brim_core::people::person(id)))
        } else if kind == "member" {
            let (user, permit) = rest.split_once(':').ok_or(ApiError::NotFound)?;
            let at = roles
                .iter()
                .position(|r| r["user"] == user && r["permit"] == permit)
                .ok_or(ApiError::NotFound)?;
            roles.remove(at);
            let user: i64 = user.parse().map_err(|_| ApiError::NotFound)?;
            let other: Option<String> = sqlx::query_scalar(
                "select p.name from permit_members m join permits p on p.id = m.permit_id
                 where m.guild_id = $1 and m.user_id = $2",
            )
            .bind(guild)
            .bind(user)
            .fetch_optional(&mut *tx)
            .await?;
            match other {
                Some(o) if o == permit => {}
                Some(o) => {
                    drop(tx);
                    let who = user_label(st, user).await;
                    return Err(ApiError::BadRequest(format!(
                        "{who} is in the permit {o} now. A person can hold only one permit."
                    )));
                }
                None => {
                    let n = sqlx::query(
                        "insert into permit_members (permit_id, guild_id, user_id, added_by)
                         select id, $1, $3, $4 from permits where guild_id = $1 and name = $2",
                    )
                    .bind(guild)
                    .bind(permit)
                    .bind(user)
                    .bind(s.user_id)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
                    if n == 0 {
                        return Err(ApiError::BadRequest(format!(
                            "the permit {permit} was deleted since"
                        )));
                    }
                    // Someone who left since the handover is not listed again.
                    let added = json!({"custom": [{"members": [user.to_string()]}]});
                    crate::api::members_ok(st, guild, &added, &json!({})).await?;
                }
            }
            let now = chrono::Utc::now().timestamp();
            brim_core::jobs::enqueue_once(&mut *tx, guild, "permit_sync", now).await?;
            Some(format!(
                "{} in the permit {permit}",
                brim_core::people::person(user)
            ))
        } else {
            let (role, permit) = rest.split_once(':').ok_or(ApiError::NotFound)?;
            let at = roles
                .iter()
                .position(|r| r["role"] == role && r["permit"] == permit)
                .ok_or(ApiError::NotFound)?;
            roles.remove(at);
            // A role Discord hands out (Onboarding, linked, subscription) cannot get its permit back.
            let added = json!({"custom": [{"roles": [role]}]});
            let (_, now) = crate::store::current(&st.db, guild).await?;
            crate::api::permit_roles_ok(st, guild, &added, &json!({}), &now).await?;
            let role: i64 = role.parse().map_err(|_| ApiError::NotFound)?;
            let n = sqlx::query(
                "insert into permit_roles (permit_id, guild_id, role_id)
                 select id, $1, $3 from permits where guild_id = $1 and name = $2 on conflict do nothing",
            )
            .bind(guild)
            .bind(permit)
            .bind(role)
            .execute(&mut *tx)
            .await?
            .rows_affected();
            if n == 0
                && !sqlx::query_scalar::<_, bool>(
                    "select exists(select 1 from permits where guild_id = $1 and name = $2)",
                )
                .bind(guild)
                .bind(permit)
                .fetch_one(&mut *tx)
                .await?
            {
                return Err(ApiError::BadRequest(format!(
                    "the permit {permit} was deleted since"
                )));
            }
            let now = chrono::Utc::now().timestamp();
            brim_core::jobs::enqueue_once(&mut *tx, guild, "permit_sync", now).await?;
            Some(format!("the role <@&{role}> in the permit {permit}"))
        }
    };
    let closed = done
        || (eo.is_empty()
            && ta.is_empty()
            && qw.is_empty()
            && roles.is_empty()
            && other.is_empty());
    sqlx::query(
        "update owner_handovers set extra_owners = $2, trusted_admins = $3, paused_roles = $4,
           quarantine_whitelist = $6, kept_at = case when $5 then now() end where guild_id = $1",
    )
    .bind(guild)
    .bind(&eo)
    .bind(&ta)
    .bind(json!(roles))
    .bind(closed)
    .bind(&qw)
    .execute(&mut *tx)
    .await?;
    let Some(what) = what else {
        tx.commit().await?;
        return Ok(Json(json!({"ok": true})));
    };
    let version = crate::store::commit(&mut tx, guild, cur, &config, s.user_id).await?;
    tx.commit().await?;
    log_by(
        st,
        s,
        guild,
        c,
        Some(version),
        &format!("kept the previous owner's {what}"),
    )
    .await;
    Ok(Json(json!({"ok": true, "version": version})))
}

#[derive(Deserialize)]
pub(crate) struct FixBody {
    role_id: Option<String>,
    channel_id: Option<String>,
    setting: Option<String>,
    #[serde(default)]
    move_under_bot: bool,
    /// The recommended setup: what the page showed (`security_setup::digest`).
    shown: Option<String>,
    /// Fix all's run: every fix of one run shares the backup the first one took.
    run: Option<String>,
}

/// The parts that are on and have what they need, by the rule of a setup's result: for the page of
/// a person who saves the setup without a run.
pub(crate) async fn parts_on(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Viewer, false).await?;
    let (_, config) = crate::store::current(&st.db, guild).await?;
    let at = crate::plan::Picture::read(&st, guild).await?;
    let shut = crate::auto_setup::opens_nothing(&st, &config, &at, guild).await;
    Ok(Json(json!(crate::auto_setup::works(
        &config, &at, shut, guild
    ))))
}

/// Role and overwrite strips take a backup first, so Backups can put the old permissions back.
pub(crate) async fn fix(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<FixBody>,
) -> Res {
    let run = b.run.as_ref().map(|r| format!("{}:{r}", s.user_id));
    let (st2, user) = (st.clone(), s.user_id);
    let makes = [
        MEMBER_ROLE,
        crate::way_in::WAY_IN,
        "enable_verification",
        QUARANTINE_ROLE,
    ];
    let makes = makes.iter().any(|k| b.setting.as_deref() == Some(*k));
    // What the Fix wrote goes into the saved layout: Brim's own change, not "made in Discord".
    // Also after a refusal: what it wrote by then is Brim's.
    let (out, t) = crate::discord::recording(FIX_RUN.scope(run, fix_in(st, s, guild, b))).await;
    crate::layout::record_own(&st2, guild, user, "Overview Fix", &t).await;
    if makes {
        crate::way_in::note_made(&st2.db, guild, user, &t).await?;
    }
    out
}

/// Runs a Fix under the Channel Setup draft lock, shared: many write channel overwrites. A waiting
/// push pauses meanwhile and then sends its own state, so the two never write over each other (O10).
async fn fix_in(st: AppState, s: Sess, guild: i64, b: FixBody) -> Res {
    // Access first: someone without it must not pause a push.
    require(&st, &s, guild, Level::Admin, true).await?;
    let held = crate::channels::hold_shared(&st, guild).await?;
    let r = fix_run(st, s, guild, b).await;
    crate::channels::release_pushes(held).await;
    r
}

async fn fix_run(st: AppState, s: Sess, guild: i64, b: FixBody) -> Res {
    let level = require(&st, &s, guild, Level::Admin, true).await?;
    // The level the row showed (`rowmodel::need`): one rule for the button and the route.
    if level < crate::rowmodel::need(b.setting.as_deref(), b.role_id.as_deref()) {
        return Err(ApiError::Forbidden(
            "only the owner or an Extra Owner can do this",
        ));
    }
    // Protection first (P2): no Fix while Brim protects the server; most write to Discord, and the
    // rest wait with them, so Fix all gives one clear answer.
    crate::sections::not_protecting(&st, guild).await?;
    // A setup still makes what most rows miss: a Fix now would make it twice.
    if crate::auto_setup::goes(&st.db, guild).await? {
        return Err(ApiError::Busy(
            "Setup is still running in this server. Try again when it is done.",
        ));
    }
    let (cur, c) = crate::store::current(&st.db, guild).await?;
    if let Some(k @ (crate::rowmodel::KEEP | crate::rowmodel::UNKEEP)) = b.setting.as_deref() {
        return crate::rowmodel::keep(
            &st,
            &s,
            guild,
            &c,
            k,
            b.role_id.as_deref(),
            b.shown.as_deref(),
        )
        .await;
    }
    if let Some(r) = setup_fix(
        &st,
        &s,
        guild,
        level,
        cur,
        &c,
        b.setting.as_deref(),
        b.shown.as_deref(),
    )
    .await?
    {
        return Ok(r);
    }
    if b.setting.as_deref() == Some(crate::exempt_roles::FIX) {
        return crate::exempt_roles::fix(&st, &s, guild, &c).await;
    }
    if b.setting.as_deref() == Some(crate::voice::FIX) {
        let l = live(&st, guild, &c).await?;
        return crate::voice::remove_bad_picks(&st, &s, guild, cur, &c, &l.image.channels).await;
    }
    if b.setting.as_deref() == Some(crate::forms::CHANNEL_FIX) {
        return crate::forms::make_channels_again(&st, &s, guild, &c).await;
    }
    if let Some(x) = b.setting.as_deref().filter(|x| x.starts_with("rr_")) {
        return crate::reaction_roles::fix(&st, &s, guild, &c, x).await;
    }
    if b.setting.as_deref() == Some(crate::lockdown::FIX) {
        return crate::lockdown::overview_fix(
            &st,
            &s,
            guild,
            b.shown.as_deref().unwrap_or_default(),
        )
        .await;
    }
    if b.setting.as_deref() == Some(crate::overview::LOG_READERS) {
        return crate::overview::hide_log(&st, &s, guild, &c, b.channel_id.as_deref()).await;
    }
    if b.setting.as_deref() == Some(crate::overview::BOT_IN) {
        return crate::overview::let_bot_in(&st, &s, guild, &c).await;
    }
    if b.setting.as_deref() == Some(crate::feeds::ROUTES_FIX) {
        let l = live(&st, guild, &c).await?;
        return crate::feeds::routes_fix(
            &st,
            &s,
            guild,
            &c,
            &l.image.channels,
            b.channel_id.as_deref(),
        )
        .await;
    }
    if b.setting.as_deref() == Some(crate::feeds::AGAIN) {
        return crate::feeds::try_again(&st, &s, guild, b.channel_id.as_deref()).await;
    }
    if b.setting.as_deref() == Some(crate::overview::JOBS_AGAIN) {
        return crate::overview::jobs_again(&st, &s, guild, &c).await;
    }
    if b.setting.as_deref() == Some(crate::staff_role::LEVEL_FIX) {
        return crate::staff_role::levels_again(&st, &s, guild, &c).await;
    }
    if b.setting.as_deref() == Some(crate::staff_role::FIX) {
        return crate::staff_role::make_again(&st, &s, guild, level).await;
    }
    if b.setting.as_deref() == Some(QUARANTINE_CHANNELS) {
        let role = c["antinuke"]["quarantine_role"]
            .as_str()
            .ok_or_else(|| ApiError::BadRequest("no quarantine role".into()))?;
        // A stored role deleted in Discord would fail every write.
        let alive = live(&st, guild, &c)
            .await?
            .image
            .roles
            .iter()
            .any(|r| Some(r.id) == role.parse().ok());
        if !alive {
            return Err(ApiError::BadRequest(
                "The quarantine role was deleted in Discord. Use the quarantine role fix first to set up a new one.".into(),
            ));
        }
        // Only adds the deny; Backups is not needed to undo a stricter quarantine.
        let failed = crate::sections::quarantine_channels(&st, guild, role, &c).await;
        let failed = failed.ok_or_else(|| {
            ApiError::BadRequest(
                "Brim could not read the server's channels from Discord. Try again in a minute."
                    .into(),
            )
        })?;
        log_by(&st, &s, guild, &c, None, &format!("denied the quarantine role in every channel from the security score ({failed} failed)"))
        .await;
        return Ok(Json(json!({"ok": true, "failed": failed})));
    }
    if b.setting.as_deref() == Some(crate::channel_access::STAFF_ACCESS) {
        // Only adds access for the staff roles: no backup needed.
        staff_in(&st, guild, &c).await?;
        log_by(
            &st,
            &s,
            guild,
            &c,
            None,
            "let the staff roles into the Logs and Staff categories from the security score",
        )
        .await;
        return Ok(Json(json!({"ok": true})));
    }
    if b.setting.as_deref() == Some(brim_antinuke::security::GOLDEN_NAME) {
        // Only the name changes: no backup needed.
        let Some(ch) = c["catch"]["channel"].as_str() else {
            return Ok(Json(json!({"ok": true})));
        };
        // Only a channel of this server: an old stored id may name another server's channel.
        let here = live(&st, guild, &c).await?.image.channels;
        if !here.iter().any(|x| Some(x.id) == ch.parse().ok()) {
            return Ok(Json(json!({"ok": true})));
        }
        let name = json!({"name": brim_antinuke::security::GOLDEN_CHANNEL});
        st.discord
            .call(Method::PATCH, &format!("/channels/{ch}"), Some(name))
            .await
            .map_err(|e| ApiError::or_wait(&e, ApiError::BadRequest("Discord refused the new name. Check that Brim may manage that channel, then try again.".into())))?;
        log_by(
            &st,
            &s,
            guild,
            &c,
            None,
            "renamed the golden channel from the security score",
        )
        .await;
        return Ok(Json(json!({"ok": true})));
    }
    if b.setting.as_deref() == Some(brim_antinuke::security::CATCH_FILES) {
        // Only lifts a deny of Attach Files in the golden channel: no backup needed.
        crate::channel_access::allow_catch_files(&st, guild, &c).await?;
        log_by(
            &st,
            &s,
            guild,
            &c,
            None,
            "allowed files in the golden channel from the security score",
        )
        .await;
        return Ok(Json(json!({"ok": true})));
    }
    if b.setting.as_deref() == Some(brim_antinuke::security::TICKET_LOG_PLACE) {
        // Only moves the channels; they keep their overwrites, so no backup is needed.
        let mut moves = vec![];
        crate::sections::logs_back(&st, guild, &c, &mut moves).await?;
        if !crate::channel_access::send_moves(&st, guild, moves).await {
            return Err(ApiError::BadRequest(
                "Discord refused moving a channel. A category holds at most 50 channels: make room, then try again".into(),
            ));
        }
        log_by(
            &st,
            &s,
            guild,
            &c,
            None,
            "moved log channels back into their category from the security score",
        )
        .await;
        return Ok(Json(json!({"ok": true})));
    }
    if b.setting.as_deref() == Some(brim_antinuke::security::LOOSE_CHANNELS) {
        // Only moves channels into a category; they keep their overwrites: no backup needed.
        let mut moves = vec![];
        let (made, stay) = crate::channel_access::sort_loose(&st, guild, &c, &mut moves).await?;
        if !crate::channel_access::send_moves(&st, guild, moves).await {
            return Err(ApiError::BadRequest(
                "Discord refused moving the channels. A category holds at most 50 channels: make room, then try again".into(),
            ));
        }
        let also = if made.is_empty() {
            String::new()
        } else {
            format!(", making {}", made.join(" and "))
        };
        let stay = match stay.len() {
            0 => String::new(),
            n => format!(" ({n} stay outside, the category is full)"),
        };
        log_by(
            &st,
            &s,
            guild,
            &c,
            None,
            &format!("moved the channels outside a category into Text Channels and Voice Channels{also}{stay} from the security score"),
        )
        .await;
        return Ok(Json(json!({"ok": true})));
    }
    if b.setting.as_deref() == Some(brim_antinuke::security::BOT_HOIST) {
        // Adds a role with no permissions: no backup needed.
        crate::sections::show_bot(&st, guild, &c).await?;
        log_by(
            &st,
            &s,
            guild,
            &c,
            None,
            "showed Brim separately in the member list from the security score",
        )
        .await;
        return Ok(Json(json!({"ok": true})));
    }
    if b.setting.as_deref() == Some(brim_antinuke::security::STAFF_HOIST) {
        // Only the member-list grouping changes, no permission: no backup needed.
        let l = live(&st, guild, &c).await?;
        let staff = brim_core::permits::grouped_staff_roles(&st.db, guild).await?;
        let mut failed = 0;
        for r in brim_antinuke::security::staff_to_hoist(&l.image.roles, &staff, l.bot_pos) {
            let at = format!("/guilds/{guild}/roles/{}", r.id);
            if st
                .discord
                .call(Method::PATCH, &at, Some(json!({"hoist": true})))
                .await
                .is_err()
            {
                failed += 1;
            }
        }
        log_by(&st, &s, guild, &c, None, &format!("showed the staff roles separately in the member list from the security score ({failed} failed)"))
        .await;
        return Ok(Json(json!({"ok": true, "failed": failed})));
    }
    if b.setting.as_deref() == Some(STANDARD_ACCESS) {
        // Checked here too: the page may be old. Its confirm named who loses access.
        if let Some(why) = crate::channel_access::blocked(&st, guild, &c).await? {
            return Err(ApiError::BadRequest(why));
        }
        crate::way_in::not_giving(&st, guild, &c).await?;
        // Only adds overwrites; the backup lets Backups put the old ones back.
        let l = live(&st, guild, &c).await?;
        // A main role deleted in Discord would leave the channels to staff only.
        if !l
            .setup
            .main_roles
            .iter()
            .all(|m| l.image.roles.iter().any(|r| r.id == *m))
        {
            return Err(ApiError::BadRequest(
                "a main role was deleted in Discord: use Create Member role first".into(),
            ));
        }
        backup(&st, guild, &l).await?;
        let (mut failed, open) = crate::channel_access::standard_access(&st, guild, &c)
            .await
            .ok_or_else(|| {
                ApiError::BadRequest("Brim could not read the server's channels from Discord. Try again in a minute.".into())
            })?;
        crate::auto_setup::opened(&st.db, guild, s.user_id, &open).await?;
        crate::sections::start_limits(&st, guild).await;
        // The same row lists Information and the golden channel while unverified members see
        // them; the confirm named who loses access, so the members check is not repeated.
        // Errors only count: the log line below must follow the changes made already.
        let staff: Vec<u64> = brim_core::permits::all_staff_roles(&st.db, guild)
            .await?
            .into_iter()
            .map(|r| r as u64)
            .collect();
        // A part that Discord did not answer counts as one, with no channel to name.
        let mut unread = 0;
        let info = crate::channel_access::info_access(&st, guild, &c, &staff).await;
        let door = crate::channel_access::verify_access(&st, guild, &c).await;
        for part in [info, door] {
            match part {
                Ok(l) => failed.extend(l),
                Err(_) => unread += 1,
            }
        }
        let at = l.image.channels.iter().filter(|c| failed.contains(&c.id));
        let at: Vec<String> = at.map(|c| c.name.clone()).collect();
        let (failed, at) = (failed.len() + unread, crate::auto_setup::names(&at));
        let mut moves = vec![];
        let catch_stays = match crate::channel_access::move_catch(&st, guild, &c, &mut moves).await
        {
            Ok(why) => why,
            Err(_) => Some("Discord did not answer in time. Wait a minute and try again".into()),
        };
        let catch_stays = match crate::channel_access::send_moves(&st, guild, moves).await {
            true => catch_stays,
            false => Some("Discord refused moving the golden channel. A category holds at most 50 channels: make room, then try again".into()),
        };
        log_by(&st, &s, guild, &c, None, &format!("gave the open channels, Information, the golden channel and the verification channel the standard permissions from the security score ({failed} failed)"))
        .await;
        return Ok(Json(
            json!({"ok": true, "failed": failed, "where": at, "catch_stays": catch_stays}),
        ));
    }
    if b.setting.as_deref() == Some(KEEP_STAFF) {
        return keep_staff(&st, &s, guild, &c, b.role_id.as_deref()).await;
    }
    if b.setting.as_deref() == Some(PRIVATE) {
        return make_private(&st, &s, guild, &c, b.channel_id.as_deref()).await;
    }
    // Strips roles like a role fix, so it takes the backup below.
    let expressions = b.setting.as_deref() == Some(EXPRESSIONS);
    if let Some(setting) = b.setting.filter(|_| !expressions) {
        let (key, value) =
            setting_fix(&setting).ok_or_else(|| ApiError::BadRequest("unknown setting".into()))?;
        st.discord
            .call(
                Method::PATCH,
                &format!("/guilds/{guild}"),
                Some(json!({ key: value })),
            )
            .await?;
        log_by(
            &st,
            &s,
            guild,
            &c,
            None,
            &format!("set `{key}` to `{value}` from the security score"),
        )
        .await;
        return Ok(Json(json!({"ok": true})));
    }
    let target = match b.role_id {
        Some(t) if !expressions => t,
        None if expressions => String::new(),
        _ => return Err(ApiError::BadRequest("nothing to fix".into())),
    };
    let l = live(&st, guild, &c).await?;
    let (g, roles, channels) = (guild as u64, &l.image.roles, &l.image.channels);
    let backup = || backup(&st, guild, &l);
    if b.move_under_bot {
        let t = target.parse().unwrap_or_default();
        let Some(q) = move_under_bot(roles, t, l.bot_pos, &l.setup) else {
            return Err(ApiError::BadRequest(
                "only the quarantine role can be moved, and only when a role sits between it and the bot".into(),
            ));
        };
        let body = under_bot(&l.roles, g, &l.setup.bot_roles, q.id);
        let backup = backup().await?;
        if let Some(body) = body {
            st.discord
                .call(Method::PATCH, &format!("/guilds/{guild}/roles"), Some(body))
                .await
                .map_err(|e| match e.downcast_ref::<reqwest::Error>() {
                    Some(r) if r.status() == Some(reqwest::StatusCode::FORBIDDEN) => {
                        let may = brim_antinuke::reach::bot_base(roles, g, &l.setup.bot_roles);
                        ApiError::BadRequest(brim_core::roles::refused(may).into())
                    }
                    _ => e.into(),
                })?;
        }
        log_by(
            &st,
            &s,
            guild,
            &c,
            None,
            &format!(
                "moved role `{}` right below the bot from the security score, {}",
                q.name,
                crate::recovery::backup_named(backup)
            ),
        )
        .await;
        return Ok(Json(json!({"ok": true, "backup": backup})));
    }
    let all = target == "*";
    let flagged = overwrite_targets(channels, roles, g, &l.setup);
    let overwrites: Vec<_> = flagged
        .iter()
        .filter(|(ch, o)| {
            !expressions
                && (all
                    || (b.channel_id.as_deref() == Some(&ch.id.to_string())
                        && o.target.to_string() == target))
        })
        .collect();
    let role_targets: Vec<&RoleImg> = if expressions {
        expression_targets(roles, g, l.bot_pos, &l.setup)
    } else if all {
        strip_targets(
            roles,
            g,
            l.bot_pos,
            (&l.setup.main_roles, &l.setup.staff_roles),
        )
    } else if b.channel_id.is_some() {
        if overwrites.is_empty() {
            return Err(ApiError::NotFound);
        }
        vec![]
    } else {
        let r = roles
            .iter()
            .find(|r| r.id.to_string() == target)
            .ok_or(ApiError::NotFound)?;
        if r.managed {
            return Err(ApiError::BadRequest(
                "managed roles cannot be changed here".into(),
            ));
        }
        vec![r]
    };
    let backup = backup().await?;
    // Keep going past a failed call (e.g. a private channel the bot cannot see), so everything
    // that can be fixed is, and the log lists both.
    let (mut done, mut failed) = (vec![], vec![]);
    for r in &role_targets {
        let res = st
            .discord
            .call(
                Method::PATCH,
                &format!("/guilds/{guild}/roles/{}", r.id),
                Some(json!({"permissions": if expressions {
                    r.permissions & !EXPRESSION_PERMS
                } else {
                    stripped(r.id, g, (&l.setup.main_roles, &l.setup.staff_roles), r.permissions)
                }
                .to_string()})),
            )
            .await;
        let line = format!("role `{}`", r.name);
        match res {
            Ok(_) => done.push(line),
            Err(e) => failed.push(format!("{line} ({e})")),
        }
    }
    // A category fix also goes to its synced children, so they stay synced.
    for (ch, o) in &overwrites {
        let fixed = stripped_overwrite(o, g, &l.setup);
        let who = match (o.target == g, o.is_role) {
            (true, _) => "@everyone".into(),
            (_, true) => format!("<@&{}>", o.target),
            _ => brim_core::people::person(o.target),
        };
        for id in std::iter::once(ch.id).chain(synced_children(channels, ch).iter().map(|x| x.id)) {
            if crate::channel_access::locked(&st, id).await {
                failed.push(format!(
                    "<#{id}> for {who} (Brim locked it: unlock it first)"
                ));
                continue;
            }
            let res = st
                .discord
                .call(
                    Method::PUT,
                    &format!("/channels/{id}/permissions/{}", o.target),
                    Some(overwrite_body(&fixed)),
                )
                .await;
            let line = format!("<#{id}> for {who}");
            match res {
                Ok(_) => done.push(line),
                Err(e) => failed.push(format!("{line} ({e})")),
            }
        }
    }
    let mut text = format!(
        "{} stripped {} permissions from {}, {}",
        crate::api::who(&s),
        if expressions {
            "emoji, sticker, soundboard and event"
        } else {
            "dangerous"
        },
        if done.is_empty() {
            "nothing".into()
        } else {
            done.join(", ")
        },
        crate::recovery::backup_named(backup)
    );
    if !failed.is_empty() {
        text.push_str(&format!("\nFailed: {}", failed.join(", ")));
    }
    log_change(&st, guild, s.user_id, &c, None, text).await;
    if !failed.is_empty() {
        return Err(ApiError::BadRequest(format!(
            "Fixed {}, but could not fix: {}.{}",
            done.len(),
            failed.join(", "),
            backup.map_or(String::new(), |b| format!(
                " Backup #{b} holds the state before."
            ))
        )));
    }
    Ok(Json(json!({"ok": true, "backup": backup})))
}

/// A backup of the live roles and channels, so Backups can put a fix's changes back. None while
/// the server is locked or in panic mode: that state must not become the newest backup.
pub(crate) async fn backup(st: &AppState, guild: i64, l: &Live) -> Result<Option<i64>, ApiError> {
    let mut image = crate::recovery::live_image(guild, &l.roles, &l.channels);
    if !brim_core::push::live::backup_image(&st.db, guild, &mut image).await? {
        return Ok(None);
    }
    // One Fix all run takes one backup (P17): each strip or move took its own, and the newest 10
    // that Brim keeps then pushed out the backups from before an attack. The first one holds the
    // state before the whole run.
    let run = FIX_RUN.try_with(Clone::clone).ok().flatten();
    if let Some(key) = &run {
        let held = RUN_BACKUPS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&(guild, key.clone()))
            .filter(|(_, at)| at.elapsed() < RUN_KEPT)
            .map(|(id, _)| *id);
        if let Some(id) = held {
            let there: bool = sqlx::query_scalar(
                "SELECT EXISTS (SELECT 1 FROM backups WHERE guild_id = $1 AND id = $2)",
            )
            .bind(guild)
            .bind(id)
            .fetch_one(&st.db)
            .await?;
            if there {
                return Ok(Some(id));
            }
        }
    }
    let id: i64 =
        sqlx::query_scalar("INSERT INTO backups (guild_id, image) VALUES ($1, $2) RETURNING id")
            .bind(guild)
            .bind(sqlx::types::Json(image))
            .fetch_one(&st.db)
            .await?;
    if let Some(key) = run {
        let mut runs = RUN_BACKUPS.lock().unwrap_or_else(|e| e.into_inner());
        runs.retain(|_, (_, at)| at.elapsed() < RUN_KEPT);
        runs.insert((guild, key), (id, std::time::Instant::now()));
    }
    Ok(Some(id))
}

tokio::task_local! {
    /// The Fix all run a fix belongs to ("user:run"), set by [`fix`] for its whole request.
    static FIX_RUN: Option<String>;
}

/// The backup each Fix all run took, by (server, run), and when. A run lasts minutes: an entry
/// older than [`RUN_KEPT`] is not reused (an old backup would undo later changes) and is dropped.
type RunBackups = std::collections::HashMap<(i64, String), (i64, std::time::Instant)>;
static RUN_BACKUPS: std::sync::LazyLock<std::sync::Mutex<RunBackups>> =
    std::sync::LazyLock::new(Default::default);
const RUN_KEPT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// Saves a fix's config as a version (refused when it changed since `cur`) and logs it.
async fn save_fix(
    st: &AppState,
    s: &Sess,
    guild: i64,
    cur: i32,
    config: &Value,
    what: &str,
) -> Result<i32, ApiError> {
    // The one bar of every config write (`brim_core::bars`): a Fix never asks less than a save.
    // The version check of `commit` makes sure `before` is the config the Fix changed.
    let (_, before) = crate::store::current(&st.db, guild).await?;
    let (min, step_up) = crate::access::config_bar(&before, config);
    require(st, s, guild, min, step_up).await?;
    let mut tx = st.db.begin().await?;
    let version = crate::store::commit(&mut tx, guild, cur, config, s.user_id).await?;
    tx.commit().await?;
    log_by(
        st,
        s,
        guild,
        config,
        Some(version),
        &format!("{what} from the security score"),
    )
    .await;
    Ok(version)
}

/// Lets the staff roles into the Logs and Staff categories. A new log channel can bring its
/// category, which only Brim and the owner can see.
async fn staff_in(st: &AppState, guild: i64, config: &Value) -> Result<(), ApiError> {
    let staff = brim_core::permits::all_staff_roles(&st.db, guild).await?;
    let staff: Vec<u64> = staff.into_iter().map(|r| r as u64).collect();
    crate::channel_access::staff_access(st, guild, config, &staff).await
}

/// [`staff_in`] after a Fix that made `made`, which is there and saved also when this is refused.
async fn staff_in_new(
    st: &AppState,
    guild: i64,
    config: &Value,
    made: &str,
) -> Result<(), ApiError> {
    staff_in(st, guild, config).await.map_err(|e| {
        tracing::warn!(?e, guild, "letting the staff into a new channel failed");
        ApiError::BadRequest(format!("Brim made {made}, but Discord did not let every staff role in. Press the Fix of \u{201c}Staff cannot use their channels\u{201d} to try that part again."))
    })
}

/// Whether verification has a role that Brim may give, so members can get in once it is on.
async fn may_verify(st: &AppState, guild: i64, config: &Value, l: &Live) -> Result<bool, ApiError> {
    let know = crate::give_role::Know::new(st, guild, config, l).await?;
    let roles = brim_automod::join::verify_roles_of(config);
    let mut ids = roles.iter().filter_map(|r| r.as_str()?.parse().ok());
    Ok(ids.any(|r| know.verified(r).is_none())
        || crate::way_in::repairs(st, guild, config, l).await?)
}

/// The fixes that do what Auto Setup does, or change the config; `None` for any other setting.
#[allow(clippy::too_many_arguments)]
async fn setup_fix(
    st: &AppState,
    s: &Sess,
    guild: i64,
    level: Level,
    cur: i32,
    c: &Value,
    setting: Option<&str>,
    shown: Option<&str>,
) -> Result<Option<Json<Value>>, ApiError> {
    let Some(setting) = setting else {
        return Ok(None);
    };
    let mut config = c.clone();
    let done = |v: Value| Ok(Some(Json(v)));
    match setting {
        QUARANTINE_ROLE => {
            // A picked or taken-over role loses its permissions: back it up first.
            let l = live(st, guild, &config).await?;
            let backup = backup(st, guild, &l).await?;
            let role = crate::sections::quarantine_role(st, guild, &config).await?;
            // One that the server made keeps its place, as in a setup.
            let new = !l.image.roles.iter().any(|r| r.id.to_string() == role);
            if new
                || crate::auto_setup::made(&st.db, guild)
                    .await?
                    .roles
                    .contains(&role)
            {
                crate::sections::lift_quarantine(st, guild, &role).await;
            }
            config["antinuke"]["quarantine_role"] = json!(role);
            let version =
                save_fix(st, s, guild, cur, &config, "set up the quarantine role").await?;
            // A channel list Discord did not give is no success: the page says so (B53).
            let Some(failed) =
                crate::sections::quarantine_channels(st, guild, &role, &config).await
            else {
                return Err(ApiError::BadRequest("Brim made the quarantine role, but could not read the server's channels from Discord to deny it there. Press Fix again in a minute.".into()));
            };
            done(json!({"ok": true, "version": version, "failed": failed, "backup": backup}))
        }
        CATCH_CHANNEL => {
            // Makes a new channel only: nothing to back up.
            let what = match config["catch"]["enabled"] == true {
                true => "made the golden channel again",
                false => "turned on the golden channel",
            };
            crate::sections::may_switch_on_catch(st, s, guild, &config).await?;
            let held = crate::sections::catch_lock(st, guild, cur).await?;
            let made = crate::sections::make_catch(st, guild, &mut config).await;
            let version = match made {
                Ok(()) => save_fix(st, s, guild, cur, &config, what).await,
                Err(e) => Err(e),
            };
            held.done().await;
            done(json!({"ok": true, "version": version?}))
        }
        AUTOMOD_WHITELIST => {
            // The flag Auto Setup gives the staff permits; the row lists the ones without it.
            let mut tx = st.db.begin().await?;
            let mut p = crate::store::read_permits(&mut tx, guild).await?;
            let mut changed = false;
            for x in p["custom"].as_array_mut().into_iter().flatten() {
                let staff = matches!(x["name"].as_str(), Some("Admins" | "Moderators"));
                let mut wl = x["whitelist"].as_array().cloned().unwrap_or_default();
                if staff && !wl.iter().any(|f| f == "automod" || f == "all") {
                    wl.push(json!("automod"));
                    x["whitelist"] = json!(wl);
                    changed = true;
                }
            }
            if !changed {
                return done(json!({"ok": true}));
            }
            crate::store::write_permits(&mut tx, guild, &p, s.user_id).await?;
            let version = crate::store::commit(&mut tx, guild, cur, &config, s.user_id).await?;
            tx.commit().await?;
            let what = "gave the staff permits Automod Immunity from the security score";
            log_by(st, s, guild, &config, Some(version), what).await;
            done(json!({"ok": true, "version": version}))
        }
        MEMBER_ROLE => {
            // Auto Setup's level: if Auto Setup may do it, a Trusted Admin may (owner decision 11-15).
            let before = config.clone();
            // Only verification needs a main role: with it off, the deleted ones go and no role is
            // made.
            if !crate::overview::on(&config, "verification") {
                let (roles, _) = roles_and_bot_pos(st, guild).await?;
                if let Some(ids) = config["lockdown"]["main_roles"].as_array_mut() {
                    ids.retain(|id| roles.iter().any(|r| id == r.id.as_str()));
                }
                if config == before {
                    return done(json!({"ok": true}));
                }
                let what = "took the deleted main roles out of the settings";
                let version = save_fix(st, s, guild, cur, &config, what).await?;
                return done(json!({"ok": true, "version": version}));
            }
            if crate::way_in::needs_own_role(st, guild, &config).await? {
                return Err(ApiError::BadRequest("On this server @everyone cannot see channels, so your members get in with a role of yours. Brim does not know which one. Pick it on the Lockdown page under Main roles.".into()));
            }
            let what = match crate::sections::member_role(st, guild, &mut config).await? {
                Some(_) => "set the Member role as the main role",
                None if config == before => {
                    // The role itself can be repaired with no setting to save.
                    if crate::discord::wrote_a_role() {
                        let what = "repaired the main role from the security score";
                        log_by(st, s, guild, &config, None, what).await;
                    }
                    return done(json!({"ok": true}));
                }
                None => "matched the main roles and the verification roles",
            };
            let version = save_fix(st, s, guild, cur, &config, what).await?;
            done(json!({"ok": true, "version": version}))
        }
        crate::overview::GONE_AGAIN => {
            // Makes channels only; the old ones are gone, so nothing to back up.
            let l = live(st, guild, &config).await?;
            if l.image.channels.is_empty() {
                return Err(ApiError::BadRequest("Brim could not read the server's channels from Discord. Try again in a minute.".into()));
            }
            let alive = |v: &Value| {
                v.as_str()
                    .and_then(|x| x.parse::<u64>().ok())
                    .is_some_and(|id| l.image.channels.iter().any(|c| c.id == id))
            };
            let held = crate::sections::log_lock(st, guild, cur).await?;
            let saved = async {
                let before = config.clone();
                let made =
                    crate::sections::remake_gone(st, guild, cur, &mut config, &alive).await?;
                // A deleted channel of a quiet event makes nothing, but leaves the settings.
                if made.is_empty() && config == before {
                    return done(json!({"ok": true}));
                }
                let made = made.join(", ");
                let what = match made.is_empty() {
                    true => crate::sections::GONE_TAKEN_OUT.to_string(),
                    false => format!("made {made} again"),
                };
                let version = save_fix(st, s, guild, cur, &config, &what).await?;
                if !made.is_empty() {
                    staff_in_new(st, guild, &config, &made).await?;
                }
                done(json!({"ok": true, "version": version}))
            }
            .await;
            held.done().await;
            saved
        }
        MOD_LOG | LOG_FALLBACK | crate::overview_on::REPORT_LOG => {
            let path: &[&str] = match setting {
                MOD_LOG => &["logging", "routes", "mod_command"],
                crate::overview_on::REPORT_LOG => &["logging", "routes", "report"],
                _ => &["logging", "fallback"],
            };
            let held = crate::sections::log_lock(st, guild, cur).await?;
            let saved = async {
                let made = crate::sections::log_channel(st, guild, &mut config, path).await?;
                let Some(name) = made.first() else {
                    return done(json!({"ok": true}));
                };
                let what = format!("created the log channel #{name}");
                let version = save_fix(st, s, guild, cur, &config, &what).await?;
                staff_in_new(st, guild, &config, &format!("#{name}")).await?;
                done(json!({"ok": true, "version": version}))
            }
            .await;
            held.done().await;
            saved
        }
        EVERYONE_TO_MAIN => {
            // A lock's snapshot holds the roles' permissions and puts them back on unlock.
            let locked: bool = sqlx::query_scalar(
                "select exists(select 1 from lock_snapshots where guild_id = $1)",
            )
            .bind(guild)
            .fetch_one(&st.db)
            .await?;
            if locked {
                return Err(ApiError::BadRequest(
                    "a lockdown is active: end it first".into(),
                ));
            }
            let l = live(st, guild, &config).await?;
            if l.setup.main_roles.is_empty() {
                return Err(ApiError::BadRequest(
                    "no main roles are set: set them first, for example with Create Member role"
                        .into(),
                ));
            }
            // The row has no Fix then; the page may be old.
            if let Some(why) = crate::channel_access::config_gate(&config) {
                return Err(ApiError::BadRequest(why.into()));
            }
            crate::way_in::not_giving(st, guild, &config).await?;
            let g = guild as u64;
            let every = l
                .image
                .roles
                .iter()
                .find(|r| r.id == g)
                .map_or(0, |r| r.permissions);
            // Dangerous bits are stripped, never handed to every member through the main roles.
            if stripped(g, g, (&[], &[]), every) != every {
                return Err(ApiError::BadRequest(
                    "@everyone holds dangerous permissions: strip them first".into(),
                ));
            }
            // A main role deleted in Discord stays in the saved list: skip it, move to the rest.
            let mains: Vec<&RoleImg> = l
                .image
                .roles
                .iter()
                .filter(|r| l.setup.main_roles.contains(&r.id))
                .collect();
            let deleted = l.setup.main_roles.len() - mains.len();
            if mains.is_empty() {
                return Err(ApiError::BadRequest(
                    "none of the main roles exist any more: use Create Member role, or pick them under Lockdown > Main roles"
                        .into(),
                ));
            }
            // Every role must be changeable before the first change, so none is half done.
            if let Some(r) = mains.iter().find(|r| r.managed || r.position >= l.bot_pos) {
                return Err(ApiError::BadRequest(format!(
                    "the main role {} is not below the bot's top role, so the bot cannot change it",
                    r.name
                )));
            }
            let backup = backup(st, guild, &l).await?;
            crate::channel_access::open_door(st, guild, &config).await?;
            let held: Vec<(u64, u64)> = mains.iter().map(|r| (r.id, r.permissions)).collect();
            let ours = &l.setup.bot_roles;
            let (calls, lose) = everyone_to_main(g, every, &held, &l.image.roles, ours, l.bot_pos);
            let calls = calls.into_iter().map(|(id, perms)| {
                let name = l.image.roles.iter().find(|r| r.id == id && id != g);
                let name = name.map_or("@everyone".into(), |r| format!("`{}`", r.name));
                (id, name, perms)
            });
            let (mut changed, mut failed) = (vec![], None);
            for (id, name, perms) in calls {
                let r = st
                    .discord
                    .call(
                        Method::PATCH,
                        &format!("/guilds/{guild}/roles/{id}"),
                        Some(json!({"permissions": perms.to_string()})),
                    )
                    .await;
                match r {
                    Ok(_) => changed.push(name),
                    Err(e) => {
                        failed = Some(format!("{name} ({e})"));
                        break;
                    }
                }
            }
            let mut text = format!(
                "{} moved the permissions of @everyone to the main roles and the other bots from the security score, {}. Changed: {}",
                crate::api::who(s),
                crate::recovery::backup_named(backup),
                if changed.is_empty() { "nothing".into() } else { changed.join(", ") }
            );
            if !lose.is_empty() {
                text.push_str(&format!(
                    "\nThese bots stand above Brim's role and can lose permissions that @everyone gave them: {}",
                    lose.join(", ")
                ));
            }
            if deleted > 0 {
                text.push_str(&format!(
                    "\nSkipped {deleted} saved main role(s) deleted in Discord"
                ));
            }
            if let Some(f) = &failed {
                text.push_str(&format!("\nFailed: {f}"));
            }
            log_change(st, guild, s.user_id, &config, None, text).await;
            if let Some(f) = failed {
                return Err(ApiError::BadRequest(format!(
                    "Changed {}, but could not change {f}.{}",
                    if changed.is_empty() {
                        "nothing".into()
                    } else {
                        changed.join(", ")
                    },
                    backup.map_or(String::new(), |b| format!(
                        " Backup #{b} holds the state before."
                    ))
                )));
            }
            done(json!({"ok": true, "backup": backup}))
        }
        crate::way_in::WAY_IN => {
            if !crate::overview::on(&config, "verification") {
                return done(json!({"ok": true}));
            }
            done(crate::way_in::fix(st, s, guild, cur, c, config, "").await?)
        }
        SUSPICION => {
            if level < crate::access::write_bar("automod").0 {
                return Err(ApiError::Forbidden("you cannot change the automod"));
            }
            let Some(a) = config.get_mut("automod").and_then(Value::as_object_mut) else {
                return Err(ApiError::BadRequest("the automod is not set up yet".into()));
            };
            let f = a.entry("filters").or_insert(json!({}));
            if !f.is_object() {
                *f = json!({});
            }
            let on = &mut f["suspicion"];
            if !on.is_object() {
                *on = json!({});
            }
            on["enabled"] = json!(true);
            crate::api::validate("automod", &config["automod"], &c["automod"])?;
            let version = save_fix(
                st,
                s,
                guild,
                cur,
                &config,
                "turned on the Suspicious account filter",
            )
            .await?;
            done(json!({"ok": true, "version": version}))
        }
        ENFORCE_PERMITS => {
            if level < crate::access::write_bar("misc").0 {
                return Err(ApiError::Forbidden("you cannot change the Bot settings"));
            }
            if config.get("misc").is_some_and(|m| !m.is_object()) {
                return Err(ApiError::BadRequest(
                    "the Bot settings could not be read".into(),
                ));
            }
            config["misc"]["enforce_permits"] = json!(true);
            crate::api::validate("misc", &config["misc"], &c["misc"])?;
            let version = save_fix(
                st,
                s,
                guild,
                cur,
                &config,
                "turned on Remove dangerous roles from members without permits",
            )
            .await?;
            done(json!({"ok": true, "version": version}))
        }
        crate::security_setup::BACKUPS_FIX => {
            if level < crate::access::write_bar("backups").0 {
                return Err(ApiError::Forbidden("you cannot change the backups"));
            }
            config["backups"]["enabled"] = json!(true);
            crate::api::validate("backups", &config["backups"], &c["backups"])?;
            let version = save_fix(st, s, guild, cur, &config, "turned on backups").await?;
            done(json!({"ok": true, "version": version}))
        }
        crate::overview_on::RESTORE_ON => {
            if level < crate::access::write_bar("backups").0 {
                return Err(ApiError::Forbidden("you cannot change the backups"));
            }
            let off = crate::overview_on::restore_off(&config);
            for (k, _) in crate::schema::RESTORE {
                config["backups"][*k] = json!(true);
            }
            crate::api::validate("backups", &config["backups"], &c["backups"])?;
            let what = format!(
                "turned on {}",
                crate::overview::and_list(&off.iter().map(|s| s.to_string()).collect::<Vec<_>>())
            );
            let version = save_fix(st, s, guild, cur, &config, &what).await?;
            done(json!({"ok": true, "version": version}))
        }
        x if crate::overview_on::TEST_MODE_OFF.iter().any(|t| t.1 == x) => {
            for (section, fix, _, title) in crate::overview_on::TEST_MODE_OFF {
                if fix == x && config[section].is_object() {
                    let (key, _, off) = crate::overview_on::test_mode(section);
                    config[section][key] = off;
                    crate::api::validate(section, &config[section], &c[section])?;
                    let what = format!("turned off: {title}");
                    let version = save_fix(st, s, guild, cur, &config, &what).await?;
                    return done(json!({"ok": true, "version": version}));
                }
            }
            done(json!({"ok": true}))
        }
        crate::overview_on::LOGGING_ON => {
            config["modules"]["logging"] = json!(true);
            let version = save_fix(st, s, guild, cur, &config, "turned on Logging").await?;
            done(json!({"ok": true, "version": version}))
        }
        crate::greetings::JOIN_LINE => {
            crate::greetings::fix(st, s, guild, &config).await?;
            done(json!({"ok": true}))
        }
        crate::discord_edit::END_FIX | crate::discord_edit::SAVE_FIX => {
            done(crate::discord_edit::fix(st, s, guild, setting).await?)
        }
        crate::overview_on::BACKUP_NOW => {
            if level < Level::Owner {
                return Err(ApiError::Forbidden("only owners can take a backup"));
            }
            crate::recovery::take(st, s, guild).await?;
            done(json!({"ok": true}))
        }
        crate::overview_on::PERMITS_MOVE => {
            let mut tx = st.db.begin().await?;
            let now = chrono::Utc::now().timestamp();
            brim_core::jobs::enqueue_once(&mut *tx, guild, "permit_sync", now).await?;
            tx.commit().await?;
            crate::api::log_by(
                st,
                s,
                guild,
                &config,
                None,
                "asked Brim to move the permits from roles to members from the security score",
            )
            .await;
            done(json!({"ok": true}))
        }
        crate::security_setup::FIX => {
            let kept = crate::rowmodel::kept(st, guild).await?;
            let keys = crate::security_setup::apply(&mut config, level, shown, &kept)?;
            if keys.is_empty() {
                return done(json!({"ok": true}));
            }
            for k in crate::access::SECTIONS {
                if config[*k] != c[*k] {
                    crate::api::validate(k, &config[*k], &c[*k])?;
                }
            }
            if let Some(e) = brim_automod::join::web_mode_error(&config) {
                return Err(ApiError::BadRequest(e.into()));
            }
            let what = format!("used the Setup wizard values ({} settings)", keys.len());
            let version = save_fix(st, s, guild, cur, &config, &what).await?;
            done(json!({"ok": true, "version": version, "changed": keys}))
        }
        x if x == brim_antinuke::security::PROTECTION.1 => {
            if level < crate::access::write_bar("modules").0 {
                return Err(ApiError::Forbidden(
                    "only owners and trusted admins can turn this on",
                ));
            }
            config["modules"]["protection"] = json!(true);
            let version = save_fix(st, s, guild, cur, &config, "turned on Protection").await?;
            done(json!({"ok": true, "version": version}))
        }
        _ => {
            let Some((name, section, _)) = MODULES.iter().find(|m| m.2 == setting) else {
                return Ok(None);
            };
            if level < crate::access::write_bar(section).0 {
                return Err(ApiError::Forbidden("only owners can turn this on"));
            }
            if *section == "verification"
                && !may_verify(st, guild, &config, &live(st, guild, &config).await?).await?
            {
                return Err(ApiError::BadRequest(
                    "Members who verify would get no role. Run the Setup wizard: it makes the role first.".into(),
                ));
            }
            for k in brim_core::sections::switch_keys(section) {
                let on = crate::security_setup::wanted().get(&format!("{section}.{k}"));
                config[*section][*k] = on.cloned().unwrap_or(json!(true));
            }
            // The same values as the setup wizard: Join Gate with its switch only has no filter on.
            crate::security_setup::fill(&mut config, section);
            crate::security_setup::website(&mut config);
            // Its module goes on too, or the fix would change nothing (same bar: Trusted Admin).
            if let Some(m) = brim_core::sections::module_of(section) {
                if config["modules"][m] == false {
                    if level < crate::access::write_bar("modules").0 {
                        return Err(ApiError::Forbidden(
                            "only owners and trusted admins can turn this on",
                        ));
                    }
                    config["modules"][m] = json!(true);
                }
            }
            crate::api::validate(section, &config[*section], &c[*section])?;
            if let Some(e) = brim_automod::join::web_mode_error(&config) {
                return Err(ApiError::BadRequest(e.into()));
            }
            let what = format!("turned on {name}");
            if *section == "verification" {
                return done(crate::way_in::fix(st, s, guild, cur, c, config, &what).await?);
            }
            let version = save_fix(st, s, guild, cur, &config, &what).await?;
            done(json!({"ok": true, "version": version}))
        }
    }
}

/// Hides a public log channel (@everyone and the main roles lose View Channel, the bot keeps
/// access) and locks it: only Brim has Manage Messages and Manage Channels there.
async fn make_private(
    st: &AppState,
    s: &Sess,
    guild: i64,
    config: &Value,
    channel: Option<&str>,
) -> Res {
    let l = live(st, guild, config).await?;
    let ch = l
        .image
        .channels
        .iter()
        .find(|x| {
            Some(x.id.to_string().as_str()) == channel && l.setup.log_channels.contains(&x.id)
        })
        .ok_or(ApiError::NotFound)?;
    crate::channel_access::not_locked(st, ch.id).await?;
    // A backup first, so Backups can put the old overwrites back.
    let backup = backup(st, guild, &l).await?;
    let bot = st.discord.client_id.parse().unwrap_or_default();
    let ows = log_overwrites(ch, guild as u64, bot, &l.setup.main_roles);
    for o in ows {
        st.discord
            .call(
                Method::PUT,
                &format!("/channels/{}/permissions/{}", ch.id, o.target),
                Some(overwrite_body(&o)),
            )
            .await?;
    }
    log_by(st, s, guild, config, None, &format!("made the log channel <#{}> private and locked against deletes from the security score, {}", ch.id, crate::recovery::backup_named(backup)))
    .await;
    Ok(Json(json!({"ok": true, "backup": backup})))
}

#[derive(Deserialize)]
struct ActionsQ {
    actor: Option<i64>,
    hours: Option<i32>,
}

async fn actions(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Query(q): Query<ActionsQ>,
) -> Res {
    require(&st, &s, guild, Level::Editor, false).await?;
    let rows: Vec<ActionRow> = sqlx::query_as(
        "select id, actor_id, action, target_id, inverse, reverted, created_at from action_log
         where guild_id = $1 and ($2::bigint is null or actor_id = $2)
           and ($3::int is null or created_at > now() - make_interval(hours => $3))
         order by created_at desc, id desc limit $4",
    )
    .bind(guild)
    .bind(q.actor)
    .bind(q.hours)
    .bind(REVERT_MAX)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(json!(rows.iter().map(|(id, actor, action, target, inverse, reverted, at)| json!({
        "id": id, "actor_id": actor.to_string(), "action": action, "target_id": target.map(|t| t.to_string()),
        "inverse": inverse, "reverted": reverted, "at": at})).collect::<Vec<_>>())))
}

/// The Revert Center lists at most this many entries, and one revert takes no more.
const REVERT_MAX: i64 = 200;

#[derive(Deserialize)]
struct RevertBody {
    ids: Vec<i64>,
    /// Also undo what an Owner, Extra Owner or Trusted Admin did; only owners may.
    #[serde(default)]
    owners: bool,
}

/// Queues the picked rows for the bot's `revert_rows` job (B48): a revert of up to 200 rows ran in
/// the web request, so a proxy cut or a closed tab left part undone with no History line. The bot
/// runs it under the server's rewrite lock, marks each row as it goes and writes the result to
/// History and the server log.
async fn revert(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<RevertBody>,
) -> Res {
    let level = require(&st, &s, guild, Level::Admin, true).await?;
    if b.ids.len() as i64 > REVERT_MAX {
        return Err(ApiError::BadRequest(format!(
            "Pick at most {REVERT_MAX} entries at once."
        )));
    }
    crate::sections::not_protecting(&st, guild).await?;
    let rows: Vec<(i64, i64)> = sqlx::query_as(
        "select id, actor_id from action_log where guild_id = $1 and id = any($2) and not reverted and inverse is not null",
    )
    .bind(guild)
    .bind(&b.ids)
    .fetch_all(&st.db)
    .await?;
    let mut immune: Vec<i64> = sqlx::query_scalar(
        "select user_id from extra_owners where guild_id = $1 union select user_id from trusted_admins where guild_id = $1",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    immune.extend(crate::api::bot_owner(&st, guild, false).await?);
    // Brim's own rows (automatic bans, cleared bot roles) count as an owner's.
    immune.extend(st.discord.bot_id().await?.parse::<i64>().ok());
    // An owner's or TA's actions are undone only when an owner confirms it; the bot checks again.
    let include = b.owners && level >= Level::Owner;
    let (todo, protected): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .partition(|(_, actor)| include || !immune.contains(actor));
    let ids: Vec<i64> = todo.iter().map(|r| r.0).collect();
    if !ids.is_empty() {
        brim_core::jobs::enqueue(
            &st.db,
            guild,
            "revert_rows",
            json!({"ids": ids, "by": s.user_id, "owners": include}),
            chrono::Utc::now().timestamp(),
        )
        .await?;
        let (_, c) = crate::store::current(&st.db, guild).await?;
        log_by(
            &st,
            &s,
            guild,
            &c,
            None,
            &format!("asked Brim to revert {} action(s)", ids.len()),
        )
        .await;
    }
    let protected: Vec<i64> = protected.iter().map(|r| r.0).collect();
    Ok(Json(
        json!({"queued": ids.len(), "protected": protected, "can_include": level >= Level::Owner}),
    ))
}

pub(crate) fn hash(key: &str) -> String {
    Sha256::digest(key.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The rescue authenticator secret XOR a pad made from the key, which only the holder has; the
/// row keeps only the key's hash, so a database read alone cannot make codes (PRIVACY.md).
fn rescue_pad(key: &str, i: usize) -> u8 {
    Sha256::digest(format!("rescue-totp:{}:{key}", i / 32).as_bytes())[i % 32]
}

fn seal(key: &str, secret: &str) -> String {
    let hex: String = secret
        .bytes()
        .enumerate()
        .map(|(i, b)| format!("{:02x}", b ^ rescue_pad(key, i)))
        .collect();
    format!("enc:{hex}")
}

/// A row made before the secret was sealed holds it in plain text.
pub(crate) fn unseal(key: &str, stored: &str) -> Result<String, ApiError> {
    let Some(hex) = stored.strip_prefix("enc:") else {
        return Ok(stored.to_string());
    };
    let bad = || anyhow::anyhow!("the stored rescue authenticator secret is damaged");
    let b = (0..hex.len() / 2)
        .map(|i| {
            u8::from_str_radix(hex.get(2 * i..2 * i + 2).ok_or_else(bad)?, 16)
                .map(|b| b ^ rescue_pad(key, i))
                .map_err(|_| bad())
        })
        .collect::<Result<Vec<u8>, _>>()?;
    Ok(String::from_utf8(b).map_err(|_| bad())?)
}

async fn rescue_status(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Owner, false).await?;
    // The key makes its holder an Extra Owner, so an Extra Owner must not mint one for later.
    if !crate::api::is_discord_owner(&st, &s, guild).await? {
        return Err(ApiError::Forbidden(
            "only the server owner can manage the rescue key",
        ));
    }
    let key: Option<(bool, bool)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select {}, totp_secret is null from rescue_key k where guild_id = $1",
        brim_core::permits::rescue_expired_sql()
    )))
    .bind(guild)
    .fetch_optional(&st.db)
    .await?;
    let opens = rescue_opens(&st.db, guild).await?;
    // The paused server owner account, while this user holds the Owner level by a claim.
    let paused: Option<i64> = sqlx::query_scalar(
        "select discord_owner from rescue_owners where server_id = $1 and user_id = $2",
    )
    .bind(guild)
    .bind(s.user_id)
    .fetch_optional(&st.db)
    .await?;
    Ok(Json(json!({
        "paused_owner": paused.map(|u| u.to_string()),
        "has_key": key == Some((false, false)),
        "expired": key.is_some_and(|k| k.0),
        // A key from before the authenticator: refused since security review (owner decision 2026-11-18).
        "no_code": key.is_some_and(|k| !k.0 && k.1),
        "opens_at": opens.map(|t| t.format("%Y-%m-%d %H:%M UTC").to_string()),
    })))
}

/// While the key made before the last ownership change still works (its 7 days): when a new key
/// can be made. Nobody, not even the new owner, replaces it before then (owner decision 11-17).
async fn rescue_opens(
    db: impl sqlx::PgExecutor<'_>,
    guild: i64,
) -> Result<Option<chrono::DateTime<chrono::Utc>>, ApiError> {
    Ok(sqlx::query_scalar(
        "select h.at + make_interval(days => $2) from owner_handovers h join rescue_key k using (guild_id)
         where h.guild_id = $1 and h.at > k.created_at and h.at > now() - make_interval(days => $2)
           and k.totp_secret is not null",
    )
    .bind(guild)
    .bind(brim_core::permits::RESCUE_GRACE_DAYS as i32)
    .fetch_optional(db)
    .await?)
}

/// Whether the physical owner should be asked to make a new rescue key: the old one expired, or it
/// is from before the authenticator code and no longer works.
pub(crate) async fn rescue_expired(db: &sqlx::PgPool, guild: i64) -> Result<bool, ApiError> {
    Ok(sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select exists(select 1 from rescue_key k where guild_id = $1 and ({} or totp_secret is null))",
        brim_core::permits::rescue_expired_sql()
    )))
    .bind(guild)
    .fetch_one(db)
    .await?)
}

async fn rescue_regenerate(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Owner, true).await?;
    // Under the config lock `on_owner` takes: checked after a handover that commits first, and a
    // handover after it sees this key as the previous owner's.
    let mut tx = st.db.begin().await?;
    crate::store::locked(&mut tx, guild).await?;
    // The key makes its holder an Extra Owner, so an Extra Owner must not mint one for later.
    if !crate::api::is_discord_owner(&st, &s, guild).await? {
        return Err(ApiError::Forbidden(
            "only the server owner can manage the rescue key",
        ));
    }
    if let Some(at) = rescue_opens(&mut *tx, guild).await? {
        return Err(ApiError::BadRequest(format!(
            "the server changed owner less than 7 days ago, so the rescue key made before that keeps working until {} and no new key can be made before then",
            at.format("%Y-%m-%d %H:%M UTC")
        )));
    }
    let key = auth::token();
    let secret = crate::otp::new_secret();
    sqlx::query(
        "insert into rescue_key (guild_id, key_hash, totp_secret) values ($1, $2, $3)
                 on conflict (guild_id) do update set key_hash = $2, totp_secret = $3, created_at = now(), last_step = null,
                     code_fails = 0, code_fails_since = null",
    )
    .bind(guild)
    .bind(hash(&key))
    .bind(seal(&key, &secret))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    // The key can take over the server, so staff see that there is a new one. It works from here
    // on and shows only now: a failed read must not hide it.
    let config = crate::store::current(&st.db, guild).await.map(|c| c.1);
    let config = config.unwrap_or_default();
    log_by(&st, &s, guild, &config, None, "made a new rescue key").await;
    let uri = crate::otp::uri(&secret, "Brim Rescue", &format!("server {guild}"))?;
    Ok(Json(json!({"key": key, "uri": uri})))
}

/// The claimer hands Brim's Owner level back to the server owner account (owner decision 2026-11-20).
/// Its rescue key goes too: the key is the claimer's, and the owner makes a new one.
async fn rescue_give_back(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Owner, true).await?;
    let mut tx = st.db.begin().await?;
    // The config lock before the row, as the claim and the bot's on_owner.
    crate::store::locked(&mut tx, guild).await?;
    let back: Option<i64> = sqlx::query_scalar(
        "delete from rescue_owners where server_id = $1 and user_id = $2 returning discord_owner",
    )
    .bind(guild)
    .bind(s.user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(owner) = back else {
        return Err(ApiError::BadRequest(
            "you do not hold Brim's Owner level here by a rescue claim".into(),
        ));
    };
    sqlx::query("delete from rescue_key where guild_id = $1")
        .bind(guild)
        .execute(&mut *tx)
        .await?;
    owner_check_now(&mut tx, guild).await?;
    tx.commit().await?;
    let (_, config) = crate::store::current(&st.db, guild).await?;
    let text = format!(
        "{} gave Brim's Owner level back to the server owner account {}",
        crate::api::who(&s),
        brim_core::people::person(owner)
    );
    log_change(&st, guild, s.user_id, &config, None, text).await;
    Ok(Json(json!({"ok": true})))
}

/// The rescue key, plus a current 6-digit code from its authenticator.
#[derive(Deserialize)]
struct Claim {
    guild_id: String,
    key: Option<String>,
    code: Option<String>,
}

/// Claim tries per user in 10 minutes; Secure my account presses are counted apart.
const MAX_CLAIMS: i64 = 5;
/// Wrong authenticator codes one rescue key takes in an hour (owner decision 2026-11-18).
pub(crate) const MAX_CODE_FAILS: i32 = 10;

/// At most `MAX_CLAIMS` tries of `kind` per user in 10 minutes, counted in the database so a
/// dashboard restart does not reset them.
pub(crate) async fn within_limit(
    db: &sqlx::PgPool,
    kind: &str,
    user: i64,
) -> Result<bool, ApiError> {
    let mut tx = db.begin().await?;
    let n = crate::auth::tries(&mut tx, (kind, user), 10, true).await?;
    tx.commit().await?;
    crate::auth::prune_tries(db).await;
    Ok(n <= MAX_CLAIMS)
}

async fn claim_key(
    db: &sqlx::PgPool,
    (guild, discord_owner): (i64, i64),
    user: i64,
    (key, code): (Option<&str>, Option<&str>),
) -> Result<(), ApiError> {
    let mut tx = db.begin().await?;
    // The config lock before any row lock, the order the bot's on_owner uses.
    crate::store::locked(&mut tx, guild).await?;
    // Both are needed: the key alone (a leaked note) or the phone alone is not enough.
    let row: Option<(Option<String>, bool, bool, Option<i64>)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select totp_secret, {}, code_fails >= $3 and code_fails_since > now() - interval '1 hour', last_step
         from rescue_key k where guild_id = $1 and key_hash = $2 for update",
        brim_core::permits::rescue_expired_sql()
    )))
    .bind(guild)
    .bind(hash(key.unwrap_or_default()))
    .bind(MAX_CODE_FAILS)
    .fetch_optional(&mut *tx)
    .await?;
    // A key made before an ownership change stops working 7 days after it (owner decision 11-17).
    if row.as_ref().is_some_and(|r| r.1) {
        return Err(ApiError::Forbidden(
            "this rescue key expired: the server changed owner more than 7 days ago",
        ));
    }
    let Some((secret, _, waiting, last_step)) = row else {
        return Err(ApiError::Forbidden("invalid rescue key or code"));
    };
    // Keys made before the authenticator existed have no secret: refused (owner decision 2026-11-18).
    let Some(secret) = secret else {
        return Err(ApiError::Forbidden(
            "this rescue key is from before rescue keys needed an authenticator code, so it no longer works: the server owner must make a new one",
        ));
    };
    // Counted on the key: only someone holding it can use up its tries (security review t-ga-rescue-guessing).
    if waiting {
        return Err(ApiError::TooMany(
            "Too many wrong authenticator codes for this rescue key. Try again in an hour.".into(),
        ));
    }
    // A right code deletes the key below; `last_step` refuses a code a Secure my account press used.
    let step = match code {
        Some(c) => crate::otp::step(&unseal(key.unwrap_or_default(), &secret)?, c)?,
        None => None,
    };
    if !step.is_some_and(|n| last_step.is_none_or(|l| (n as i64) > l)) {
        count_code_fail(&mut tx, guild).await?;
        tx.commit().await?;
        return Err(ApiError::Forbidden("invalid rescue key or code"));
    }
    // The delete is the single-use gate: the row lock makes a concurrent claim wait and then miss.
    sqlx::query("delete from rescue_key where guild_id = $1")
        .bind(guild)
        .execute(&mut *tx)
        .await?;
    // The claimer takes the bot's Owner level from the Discord owner account, which is paused until
    // the claimer gives it back; a new Discord owner ends it (owner decision 2026-11-20). The Discord owner
    // claiming with its own account takes the bot back.
    if user == discord_owner {
        sqlx::query("delete from rescue_owners where server_id = $1")
            .bind(guild)
            .execute(&mut *tx)
            .await?;
    } else {
        sqlx::query(
            "insert into rescue_owners (server_id, user_id, discord_owner) values ($1, $2, $3)
             on conflict (server_id) do update set user_id = $2, discord_owner = $3, at = now()",
        )
        .bind(guild)
        .bind(user)
        .bind(discord_owner)
        .execute(&mut *tx)
        .await?;
    }
    // Without a recorded owner, on_owner would take this for a first sight and skip the handover.
    sqlx::query(
        "insert into guild_owners (guild_id, owner_id) values ($1, $2) on conflict do nothing",
    )
    .bind(guild)
    .bind(discord_owner)
    .execute(&mut *tx)
    .await?;
    owner_check_now(&mut tx, guild).await?;
    tx.commit().await?;
    Ok(())
}

/// A wrong (or already used) rescue authenticator code, counted on the key for a claim and a Secure
/// my account press alike: `MAX_CODE_FAILS` in an hour and the key's code waits.
pub(crate) async fn count_code_fail(
    tx: &mut sqlx::PgConnection,
    guild: i64,
) -> Result<(), ApiError> {
    sqlx::query(
        "update rescue_key set
           code_fails = case when code_fails_since > now() - interval '1 hour' then code_fails + 1 else 1 end,
           code_fails_since = case when code_fails_since > now() - interval '1 hour' then code_fails_since else now() end
         where guild_id = $1",
    )
    .bind(guild)
    .execute(&mut *tx)
    .await?;
    Ok(())
}

/// Queues the bot's `owner_check`, which runs the ownership handover  for a claim or a
/// give-back: it pauses the Extra Owners, Trusted Admins and strong permits of the previous holder
/// (the new one can keep them on Overview) and moves the Owner level role.
async fn owner_check_now(tx: &mut sqlx::PgConnection, guild: i64) -> Result<(), ApiError> {
    brim_core::jobs::enqueue_once(
        &mut *tx,
        guild,
        "owner_check",
        chrono::Utc::now().timestamp(),
    )
    .await?;
    Ok(())
}

/// Counts a failed claim for the server. Some(n) when this failure starts a new hour, which is posted:
/// n is the number of failures of the hour before that were not posted. Nothing is refused by it.
async fn claim_failed(db: &sqlx::PgPool, guild: i64) -> Result<Option<i32>, ApiError> {
    let (fails, before): (i32, i32) = sqlx::query_as(
        "with old as (select fails from rescue_claim_fails where guild_id = $1)
         insert into rescue_claim_fails (guild_id, fails, since) values ($1, 1, now())
         on conflict (guild_id) do update set
           fails = case when rescue_claim_fails.since > now() - interval '1 hour' then rescue_claim_fails.fails + 1 else 1 end,
           since = case when rescue_claim_fails.since > now() - interval '1 hour' then rescue_claim_fails.since else now() end
         returning fails, coalesce((select fails from old), 1)",
    )
    .bind(guild)
    .fetch_one(db)
    .await?;
    Ok((fails == 1).then_some(before - 1))
}

async fn rescue_claim(State(st): State<AppState>, s: Sess, Json(b): Json<Claim>) -> Res {
    let guild: i64 = b
        .guild_id
        .trim()
        .parse()
        .map_err(|_| ApiError::BadRequest("bad guild id".into()))?;
    if !within_limit(&st.db, "claim", s.user_id).await? {
        return Err(ApiError::Forbidden(
            "too many attempts, try again in 10 minutes",
        ));
    }
    // No membership needed: the account may be new (owner decision 2026-11-20). Anyone can try, so a server
    // without Brim gets the wrong-key answer, is not counted and posts nothing; guessing the
    // 32-byte key is hopeless, and only the key's holder can use up its code tries.
    // An error too: Discord may answer 403 for a server Brim is not in.
    let wrong = || ApiError::Forbidden("invalid rescue key or code");
    let name = st.discord.guild_name(guild).await;
    name.map_err(|e| ApiError::or_wait(&e, wrong()))?
        .ok_or_else(wrong)?;
    let Ok(discord_owner) = st.discord.guild_owner_fresh(guild).await?.parse::<i64>() else {
        return Err(ApiError::BadRequest(
            "Discord did not name the server's owner. Try again; the rescue key was not used."
                .into(),
        ));
    };
    let (_, config) = crate::store::current(&st.db, guild).await?;
    let r = claim_key(
        &st.db,
        (guild, discord_owner),
        s.user_id,
        (
            b.key.as_deref().map(str::trim),
            b.code.as_deref().map(str::trim),
        ),
    )
    .await;
    let who = crate::api::who(&s);
    let text = match &r {
        Ok(()) if s.user_id == discord_owner => Some(format!("{who} used the rescue key as the server owner and holds Brim's Owner level again")),
        Ok(()) => Some(format!("{who} used the rescue key and now holds Brim's Owner level in this server. The server owner account {} has no Brim control until it is given back.", brim_core::people::person(discord_owner))),
        Err(ApiError::Internal(_)) => None,
        Err(_) => {
            tracing::warn!(guild, user = s.user_id, "failed rescue claim");
            // A failed count must not hide the claim's own answer.
            let posted = claim_failed(&st.db, guild).await.unwrap_or_else(|e| {
                tracing::warn!(?e, guild, "failed rescue claim not counted");
                None
            });
            posted.map(|earlier| {
                let before = match earlier {
                    0 => String::new(),
                    1 => " 1 more failed claim came in the hour before this one.".into(),
                    n => format!(" {n} more failed claims came in the hour before this one."),
                };
                format!("{who} failed a rescue claim.{before} Further failed claims in the next hour are counted and shown with the next post.")
            })
        }
    };
    // One post per server per hour for failed claims, so they cannot bury the other log lines.
    if let Some(text) = text {
        log_change(&st, guild, s.user_id, &config, None, text).await;
    }
    r?;
    let invite = let_in(&st, guild, s.user_id).await;
    Ok(Json(json!({"ok": true, "invite": invite})))
}

/// After a claim: lifts a ban on the account and, when it is not a member, makes a one-use invite
/// for it (24 h). Best effort: the claim stands either way. Verification and the join gate let the
/// bot owner through, as any owner.
async fn let_in(st: &AppState, guild: i64, user: i64) -> Option<String> {
    let path = format!("/guilds/{guild}/bans/{user}");
    match st.discord.send(reqwest::Method::DELETE, &path, None).await {
        // 404: not banned.
        Ok(r) if r.status().is_success() || r.status() == reqwest::StatusCode::NOT_FOUND => {}
        Ok(r) => tracing::warn!(status = %r.status(), guild, "rescue claim: unban failed"),
        Err(e) => tracing::warn!(?e, guild, "rescue claim: unban failed"),
    }
    if st
        .discord
        .is_member_fresh(guild, user)
        .await
        .unwrap_or(false)
    {
        return None;
    }
    let g = st
        .discord
        .call(reqwest::Method::GET, &format!("/guilds/{guild}"), None)
        .await
        .ok()?;
    let mut tries: Vec<String> = ["system_channel_id", "rules_channel_id"]
        .iter()
        .filter_map(|k| g[*k].as_str().map(String::from))
        .collect();
    let chans = st
        .discord
        .call(
            reqwest::Method::GET,
            &format!("/guilds/{guild}/channels"),
            None,
        )
        .await
        .unwrap_or_default();
    let mut text: Vec<(i64, &str)> = chans
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["type"] == 0)
        .filter_map(|c| Some((c["position"].as_i64().unwrap_or(0), c["id"].as_str()?)))
        .collect();
    text.sort();
    for (_, id) in text {
        if !tries.iter().any(|t| t == id) {
            tries.push(id.to_string());
        }
    }
    for ch in tries.iter().take(4) {
        let body = json!({"max_age": 86_400, "max_uses": 1, "unique": true});
        let path = format!("/channels/{ch}/invites");
        match st
            .discord
            .call(reqwest::Method::POST, &path, Some(body))
            .await
        {
            Ok(v) => {
                if let Some(code) = v["code"].as_str() {
                    return Some(format!("https://discord.gg/{code}"));
                }
            }
            Err(e) => tracing::info!(?e, guild, "rescue claim: no invite in this channel"),
        }
    }
    tracing::warn!(guild, "rescue claim: no invite could be made");
    None
}

/// A press on a Fix or a Keep of the Overview.
#[cfg(test)]
pub(crate) async fn press(st: &AppState, s: &Sess, guild: i64, body: Value) -> Res {
    let b = serde_json::from_value(body).unwrap();
    fix(State(st.clone()), s.clone(), Path(guild), Json(b)).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// D47: the new owner sees each paused person and role on Overview and keeps them one by one.
    #[tokio::test]
    async fn the_new_owner_keeps_the_previous_staff_one_by_one() {
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(9_894_100_000).await else {
            return;
        };
        let run = |sql: &'static str| sqlx::query(sql).bind(g).execute(&st.db);
        for t in [
            "owner_handovers",
            "extra_owners",
            "trusted_admins",
            "guild_config",
            "permits",
        ] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "delete from {t} where guild_id = $1"
            )))
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        }
        assert!(handover_check(&st, g).await.unwrap().is_empty());
        run("insert into permits (guild_id, name, perms) values ($1, 'Admins', '{dashboard_edit}'), ($1, 'Mods', '{ban}')").await.unwrap();
        run("insert into permit_roles (permit_id, guild_id, role_id) select id, $1, 21 from permits where guild_id = $1 and name = 'Mods'").await.unwrap();
        run("insert into permit_members (permit_id, guild_id, user_id) select id, $1, 21 from permits where guild_id = $1 and name = 'Mods'").await.unwrap();
        run("insert into owner_handovers (guild_id, old_owner, new_owner, extra_owners, trusted_admins, paused_roles, other_permits, quarantine_whitelist)
             values ($1, 3, 7, '{3}', '{12, 13}', '[{\"permit\": \"Admins\", \"role\": \"20\"}]', '{Mods}', '{14}')").await.unwrap();
        let rows = handover_check(&st, g).await.unwrap();
        let ids: Vec<&str> = rows.iter().map(|r| r.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "owner_handover",
                "owner_handover:eo:3",
                "owner_handover:ta:12",
                "owner_handover:ta:13",
                "owner_handover:qw:14",
                "owner_handover:role:20:Admins"
            ]
        );
        assert!(
            !rows[0].detail.contains("Ban Sync")
                && rows[0].detail.contains("stay on: Mods (<@21> (21))")
        );
        assert!(
            rows[1].detail.contains("This is the previous owner"),
            "{}",
            rows[1].detail
        );
        assert!(!rows[2].detail.contains("previous owner"));
        let c = json!({});
        crate::api::g3_handler_tests::seed_user(&st, 12, false);
        crate::api::g3_handler_tests::seed_user(&st, 14, false);
        crate::api::g3_handler_tests::seed_user(&st, 13, true);
        // Role 20 comes back: a plain role, no Onboarding.
        {
            let mut m = st.discord.memo.lock().unwrap();
            let now = std::time::Instant::now();
            m.insert(format!("/guilds/{g}/roles"), (now, Some(json!([]))));
            m.insert(format!("/guilds/{g}/onboarding"), (now, None));
        }
        let keep = |e: &'static str| keep_staff(&st, &s, g, &c, Some(e));
        let _ = keep("ta:12").await.unwrap();
        // The kept permit role reaches the bot (its keyword rule exemptions) as a config change.
        let mut l = sqlx::postgres::PgListener::connect_with(&st.db)
            .await
            .unwrap();
        l.listen("config_changed").await.unwrap();
        let _ = keep("role:20:Admins").await.unwrap();
        let heard = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
                let n = l.recv().await.unwrap();
                if n.payload().starts_with(&format!("{g}:")) {
                    break;
                }
            }
        });
        assert!(heard.await.is_ok(), "config_changed sent");
        let _ = keep("qw:14").await.unwrap();
        let qw: Value = sqlx::query_scalar("select config->'antinuke'->'quarantine_whitelist' from guild_config where guild_id = $1 order by version desc limit 1")
            .bind(g).fetch_one(&st.db).await.unwrap();
        assert_eq!(qw, json!(["14"]), "kept into the config");
        assert!(
            matches!(keep("ta:12").await, Err(ApiError::NotFound)),
            "only once"
        );
        assert!(
            matches!(keep("eo:99").await, Err(ApiError::NotFound)),
            "only a paused one"
        );
        let n: i64 = sqlx::query_scalar("select (select count(*) from extra_owners where guild_id = $1) + (select count(*) from trusted_admins where guild_id = $1)")
            .bind(g).fetch_one(&st.db).await.unwrap();
        assert_eq!(n, 1, "only the kept TA");
        let p: Value = sqlx::query_scalar("select config->'permits' from guild_config where guild_id = $1 order by version desc limit 1")
            .bind(g).fetch_one(&st.db).await.unwrap();
        assert_eq!(p["ta"], json!(["12"]), "kept as a config version");
        assert!(p["custom"].to_string().contains("\"20\""), "{p}");
        let ids: Vec<String> = handover_check(&st, g)
            .await
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(
            ids,
            [
                "owner_handover",
                "owner_handover:eo:3",
                "owner_handover:ta:13"
            ]
        );
        // Someone other than the Discord owner (user 7) is refused.
        let other = Sess {
            user_id: 8,
            ..s.clone()
        };
        assert!(matches!(
            keep_staff(&st, &other, g, &json!({}), Some("ta:13")).await,
            Err(ApiError::Forbidden(_))
        ));
        // 13 is a bot: keeping it as TA is refused, so it stays paused (owner decision 11-13).
        let r = keep("ta:13").await;
        assert!(
            matches!(&r, Err(ApiError::BadRequest(m)) if m.contains("member of a permit")),
            "{r:?}"
        );
        let _ = keep("done").await.unwrap();
        assert!(
            handover_check(&st, g).await.unwrap().is_empty(),
            "dismissed"
        );
        let n: i64 = sqlx::query_scalar("select count(*) from extra_owners where guild_id = $1")
            .bind(g)
            .fetch_one(&st.db)
            .await
            .unwrap();
        assert_eq!(n, 0, "dismissing keeps nothing more");
        for t in [
            "owner_handovers",
            "extra_owners",
            "trusted_admins",
            "guild_config",
            "permits",
        ] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "delete from {t} where guild_id = $1"
            )))
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        }
    }

    /// Owner decision 2026-11-15: the bot pauses strong permits by member; Keep lists the person back
    /// into the permit unless the permit is gone or they hold another one now.
    #[tokio::test]
    async fn the_new_owner_keeps_a_paused_permit_member() {
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(9_905_000_000).await else {
            return;
        };
        let wipe = || async {
            for t in [
                "owner_handovers",
                "guild_config",
                "permits",
                "permit_members_migrated",
                "scheduled_jobs",
            ] {
                sqlx::query(sqlx::AssertSqlSafe(format!(
                    "delete from {t} where guild_id = $1"
                )))
                .bind(g)
                .execute(&st.db)
                .await
                .unwrap();
            }
        };
        wipe().await;
        for sql in [
            "insert into permit_members_migrated (guild_id) values ($1)",
            "insert into permits (guild_id, name, perms) values ($1, 'Admins', '{ban}'), ($1, 'Mods', '{warn}')",
            "insert into permit_members (permit_id, guild_id, user_id) select id, $1, u from permits, unnest('{41, 43}'::bigint[]) u where guild_id = $1 and name = 'Mods'",
            "insert into owner_handovers (guild_id, old_owner, new_owner, paused_roles, other_permits)
             values ($1, 3, 7, '[{\"permit\": \"Admins\", \"user\": \"40\"}, {\"permit\": \"Admins\", \"user\": \"41\"}, {\"permit\": \"Gone\", \"user\": \"42\"}, {\"permit\": \"Admins\", \"user\": \"44\"}]', '{Mods}')",
        ] {
            sqlx::query(sql).bind(g).execute(&st.db).await.unwrap();
        }
        // 40 is in the server; 44 left since the handover.
        st.discord.memo.lock().unwrap().extend([
            (
                format!("/guilds/{g}/members/40"),
                (Instant::now(), Some(json!({"roles": []}))),
            ),
            (format!("/guilds/{g}/members/44"), (Instant::now(), None)),
        ]);
        let rows = handover_check(&st, g).await.unwrap();
        assert!(
            rows[0]
                .detail
                .contains("stay on: Mods (<@41> (41), <@43> (43))"),
            "{}",
            rows[0].detail
        );
        assert_eq!(
            (rows[1].id.as_str(), rows[1].title, rows[1].detail.as_str()),
            (
                "owner_handover:member:40:Admins",
                "Paused permit member",
                "<@40> (40) in the permit Admins"
            )
        );
        let c = json!({});
        let keep = |e: &'static str| keep_staff(&st, &s, g, &c, Some(e));
        let _ = keep("member:40:Admins").await.unwrap();
        let by: Option<i64> = sqlx::query_scalar(
            "select added_by from permit_members m join permits p on p.id = m.permit_id
             where m.guild_id = $1 and m.user_id = 40 and p.name = 'Admins'",
        )
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        assert_eq!(by, Some(7));
        let jobs: i64 = sqlx::query_scalar(
            "select count(*) from scheduled_jobs where guild_id = $1 and kind = 'permit_sync'",
        )
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        assert_eq!(jobs, 1);
        for (e, says) in [
            ("member:41:Admins", "in the permit Mods now"),
            ("member:42:Gone", "deleted since"),
            ("member:44:Admins", "not a member of this server"),
        ] {
            let r = keep(e).await;
            assert!(
                matches!(&r, Err(ApiError::BadRequest(m)) if m.contains(says)),
                "{e}: {r:?}"
            );
        }
        let p: Value = sqlx::query_scalar("select config->'permits' from guild_config where guild_id = $1 order by version desc limit 1")
            .bind(g).fetch_one(&st.db).await.unwrap();
        assert!(p["custom"][0]["members"] == json!(["40"]), "{p}");
        wipe().await;
    }

    /// No main role is wanted while verification is off: a deleted one only leaves the settings.
    #[tokio::test]
    async fn with_verification_off_no_member_role_is_made() {
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_901_600_000).await else {
            return;
        };
        wipe(&st, g).await;
        let every = json!([{"id": g.to_string(), "permissions": "0", "position": 0}]);
        let _ = mock_discord(&mut st, g, every).await;
        for main in [json!([]), json!(["99"])] {
            sqlx::query("insert into guild_config (guild_id, version, config) values ($1, (select coalesce(max(version), 0) + 1 from guild_config where guild_id = $1), $2)")
                .bind(g)
                .bind(json!({"lockdown": {"main_roles": main}}))
                .execute(&st.db)
                .await
                .unwrap();
            let r = fix(State(st.clone()), s.clone(), Path(g), body(MEMBER_ROLE)).await;
            assert_eq!(r.unwrap().0["ok"], true);
            let c = crate::store::current(&st.db, g).await.unwrap().1;
            assert_eq!(c["lockdown"]["main_roles"], json!([]));
        }
        wipe(&st, g).await;
    }

    /// Only an event sign-up log points at a deleted channel: nothing is made for it, and the dead
    /// id still leaves the settings, by the Fix and by the Logging page.
    #[tokio::test]
    async fn a_deleted_event_sign_up_log_channel_leaves_the_settings() {
        let Some((mut st, mut s, g)) = crate::api::g3_handler_tests::setup(9_910_000_000).await
        else {
            return;
        };
        wipe(&st, g).await;
        (s.stepped_up, s.step_up_guild) = (true, Some(g));
        let app = axum::Router::new().fallback(move |uri: axum::http::Uri| async move {
            match uri.path().rsplit('/').next() {
                Some("channels") => r#"[{"id": "5", "name": "x", "type": 0}]"#.to_string(),
                Some("roles") => {
                    json!([{"id": g.to_string(), "permissions": "0", "position": 0}]).to_string()
                }
                Some("members") => "[]".into(),
                Some("@me") => r#"{"id": "1"}"#.into(),
                _ if uri.path().contains("/members/") => r#"{"roles": []}"#.into(),
                _ => json!({"id": g.to_string(), "owner_id": "7"}).to_string(),
            }
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        let event = serde_json::to_value(brim_logging::LogEvent::GuildScheduledEventSubscribe);
        let event = event.unwrap().as_str().unwrap().to_string();
        let logging = json!({"fallback": "5", "routes": {"mod_command": "5"},
            "events": {(event.as_str()): "6"}});
        let save = async || {
            sqlx::query("insert into guild_config (guild_id, version, config) values ($1, (select coalesce(max(version), 0) + 1 from guild_config where guild_id = $1), $2)")
                .bind(g)
                .bind(json!({"logging": logging}))
                .execute(&st.db)
                .await
                .unwrap();
            crate::store::current(&st.db, g).await.unwrap().0
        };
        let cleared = async || {
            let c = crate::store::current(&st.db, g).await.unwrap().1;
            assert!(c["logging"]["events"][&event].is_null(), "{c}");
        };
        let cur = save().await;
        let b = serde_json::from_value(json!({"setting": "gone_again", "expected_version": cur}));
        let _ = fix(State(st.clone()), s.clone(), Path(g), Json(b.unwrap()))
            .await
            .unwrap();
        cleared().await;
        let cur = save().await;
        let b = json!({"expected_version": cur, "logs": []});
        let _ = crate::sections::log_setup(
            State(st.clone()),
            s.clone(),
            Path(g),
            Json(serde_json::from_value(b).unwrap()),
        )
        .await
        .unwrap();
        cleared().await;
        wipe(&st, g).await;
    }

    /// A Discord stand-in for the score fixes: answers the reads `live` makes and records each
    /// PATCH as "path" -> body.
    async fn mock_discord(st: &mut AppState, g: i64, roles: Value) -> crate::Shared<String, Value> {
        let seen: crate::Shared<String, Value> = Default::default();
        let s2 = seen.clone();
        let app = axum::Router::new().fallback(
            move |m: axum::http::Method, uri: axum::http::Uri, body: String| {
                let (s2, roles) = (s2.clone(), roles.clone());
                async move {
                    let path = uri.path().to_string();
                    if m == axum::http::Method::PATCH {
                        let b = serde_json::from_str(&body).unwrap_or_default();
                        s2.lock().unwrap().insert(path, b);
                        return "{}".to_string();
                    }
                    if m == axum::http::Method::POST && path.ends_with("/roles") {
                        return r#"{"id": "77"}"#.into();
                    }
                    match path.rsplit('/').next() {
                        Some("roles") => roles.to_string(),
                        Some("channels") => "[]".into(),
                        Some("@me") => r#"{"id": "1"}"#.into(),
                        Some("members") => json!([
                            {"user": {"id": "2"}, "roles": []},
                            {"user": {"id": "3", "bot": true}, "roles": []},
                            {"user": {"id": "4"}, "roles": ["50"]},
                        ])
                        .to_string(),
                        _ if path.contains("/members/") => r#"{"roles": ["60"]}"#.into(),
                        _ => json!({"id": g.to_string(), "owner_id": "7"}).to_string(),
                    }
                }
            },
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        seen
    }

    /// A Fix that Discord refuses part way: what Brim changed by then goes into the saved layout.
    #[tokio::test]
    async fn a_fix_that_fails_part_way_is_taken_into_the_saved_layout() {
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_953_400_000).await else {
            return;
        };
        let role = |id: &str, name: &str, perms: &str, position: i64| {
            json!({"id": id, "name": name, "permissions": perms, "position": position, "color": 0,
                   "hoist": false, "mentionable": false, "managed": id == "60"})
        };
        let perms = std::sync::Arc::new(std::sync::Mutex::new("8".to_string()));
        let p2 = perms.clone();
        let app = axum::Router::new().fallback(
            move |m: axum::http::Method, uri: axum::http::Uri, body: String| {
                let (perms, path) = (p2.clone(), uri.path().to_string());
                async move {
                    use axum::http::StatusCode as C;
                    // Role 66 is refused, role 65 takes its new permissions.
                    if m == axum::http::Method::PATCH && path.ends_with("/roles/66") {
                        return (C::FORBIDDEN, "{}".to_string());
                    }
                    if m == axum::http::Method::PATCH {
                        let b: Value = serde_json::from_str(&body).unwrap_or_default();
                        *perms.lock().unwrap() = b["permissions"].as_str().unwrap().to_string();
                    }
                    let now = perms.lock().unwrap().clone();
                    let body = match path.rsplit('/').next() {
                        Some("roles") => json!([
                            role(&g.to_string(), "@everyone", "0", 0),
                            role("60", "Brim", "8", 3),
                            role("65", "A", &now, 2),
                            role("66", "B", "8", 1),
                        ]),
                        Some("channels" | "members") => json!([]),
                        Some("@me") => json!({"id": "1"}),
                        Some("1") => json!({"roles": ["60"]}),
                        _ => json!({"id": g.to_string(), "owner_id": "7"}),
                    };
                    (C::OK, body.to_string())
                }
            },
        );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        wipe(&st, g).await;
        let forget = "delete from server_layouts where guild_id = $1";
        sqlx::query(forget).bind(g).execute(&st.db).await.unwrap();
        let (_, config) = crate::store::current(&st.db, g).await.unwrap();
        let held = live(&st, g, &config).await.unwrap().image;
        sqlx::query(
            "insert into server_layouts (guild_id, version, image, source, created_by)
             values ($1, 1, $2, 'import', 7)",
        )
        .bind(g)
        .bind(sqlx::types::Json(&held))
        .execute(&st.db)
        .await
        .unwrap();

        let b = FixBody {
            role_id: Some("*".into()),
            setting: None,
            ..body("").0
        };
        let r = fix(State(st.clone()), s, Path(g), Json(b)).await;
        assert!(format!("{r:?}").contains("could not fix"), "{r:?}");
        let saved: sqlx::types::Json<brim_antinuke::Image> = sqlx::query_scalar(
            "select image from server_layouts where guild_id = $1 order by version desc limit 1",
        )
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        let of = |id| saved.roles.iter().find(|r| r.id == id).unwrap().permissions;
        assert_eq!((of(65), of(66)), (0, 8));
        sqlx::query(forget).bind(g).execute(&st.db).await.unwrap();
        wipe(&st, g).await;
    }

    async fn wipe(st: &AppState, g: i64) {
        for t in [
            "guild_config",
            "backups",
            "guild_setup_done",
            "lock_snapshots",
            "overview_kept",
        ] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "delete from {t} where guild_id = $1"
            )))
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        }
    }

    fn body(setting: &str) -> Json<FixBody> {
        Json(FixBody {
            shown: None,
            role_id: None,
            channel_id: None,
            setting: Some(setting.into()),
            move_under_bot: false,
            run: None,
        })
    }

    /// The quarantine role goes right below Brim's with Discord's own positions. On a server that
    /// never sorted its roles no place is free there, and the page says what to do.
    #[tokio::test]
    async fn the_quarantine_role_moves_by_discords_positions() {
        for (at, places, sent) in [
            // Never sorted: all share position 1, so Brim's own role is in the list too.
            (
                9_901_250_000,
                [1, 1, 1],
                Some(
                    json!([{"id": "65", "position": 1}, {"id": "70", "position": 2}, {"id": "60", "position": 3}]),
                ),
            ),
            // Gaps: ranks would name the places 1 and 2 for roles that stand at 4 and 6.
            (
                9_901_260_000,
                [9, 6, 4],
                Some(json!([{"id": "65", "position": 1}, {"id": "70", "position": 2}])),
            ),
        ] {
            let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(at).await else {
                return;
            };
            let roles = json!([
                {"id": g.to_string(), "name": "@everyone", "permissions": "0", "position": 0},
                {"id": "60", "name": "Brim", "permissions": "8", "position": places[0], "managed": true},
                {"id": "65", "name": "Fans", "permissions": "0", "position": places[1]},
                {"id": "70", "name": "Quarantined", "permissions": "0", "position": places[2]},
            ]);
            let seen = mock_discord(&mut st, g, roles).await;
            wipe(&st, g).await;
            sqlx::query("insert into guild_config (guild_id, version, config) values ($1, 1, $2)")
                .bind(g)
                .bind(json!({"antinuke": {"quarantine_role": "70"}}))
                .execute(&st.db)
                .await
                .unwrap();

            let b = FixBody {
                role_id: Some("70".into()),
                setting: None,
                move_under_bot: true,
                ..body("").0
            };
            let r = fix(State(st.clone()), s, Path(g), Json(b)).await;

            let got = seen
                .lock()
                .unwrap()
                .get(&format!("/guilds/{g}/roles"))
                .cloned();
            assert_eq!(got, sent);
            assert!(r.is_ok());
            wipe(&st, g).await;
        }
    }

    /// Remove dangerous roles: offered (never forced) while not saved on, the confirm lists who
    /// loses which role (a Role lock's saved bits count), and the Fix writes it on.
    #[tokio::test]
    async fn dangerous_role_removal_is_offered_listed_and_fixed() {
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_901_200_000).await else {
            return;
        };
        let roles = json!([
            {"id": g.to_string(), "name": "@everyone", "permissions": "1024", "position": 0},
            // Administrator taken off by a Role lock: the lock's snapshot holds it.
            {"id": "50", "name": "Admin", "permissions": "1024", "position": 1},
            {"id": "60", "name": "Brim", "permissions": "8", "position": 2, "managed": true},
        ]);
        mock_discord(&mut st, g, roles).await;
        wipe(&st, g).await;
        sqlx::query("delete from trusted_admins where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        // No saved version: off, and the row offers it.
        let (v, c) = crate::store::current(&st.db, g).await.unwrap();
        assert_eq!(v, 0);
        assert!(enforce_permits_check(&c).is_some());
        let c = json!({"misc": {"prefix": "t!"}});
        sqlx::query("insert into guild_config (guild_id, version, config) values ($1, 1, $2)")
            .bind(g)
            .bind(&c)
            .execute(&st.db)
            .await
            .unwrap();
        let row = enforce_permits_check(&c).unwrap();
        assert_eq!(row.fix.as_ref().unwrap().setting, Some(ENFORCE_PERMITS));
        assert!(enforce_permits_check(&json!({"misc": {"enforce_permits": false}})).is_some());
        let p = enforce_permits_preview(State(st.clone()), s.clone(), Path(g))
            .await
            .unwrap()
            .0;
        assert_eq!(p["count"], 0, "no lock: role 50 is not dangerous now {p}");
        let lock = json!({"kind": null, "role_perms": [[50, 8]], "channel_denies": [], "join_lock": false, "invites_paused": false});
        sqlx::query(
            "insert into lock_snapshots (guild_id, kind, snapshot) values ($1, 'role', $2)",
        )
        .bind(g)
        .bind(&lock)
        .execute(&st.db)
        .await
        .unwrap();
        // Member 4 holds Admin below Brim with no permit; 2 holds nothing, 3 is a bot.
        let p = enforce_permits_preview(State(st.clone()), s.clone(), Path(g))
            .await
            .unwrap()
            .0;
        assert_eq!(p["count"], 1, "{p}");
        assert_eq!(p["members"][0]["roles"], json!(["@Admin"]), "{p}");
        // A Trusted Admin keeps the role, so nobody is listed.
        sqlx::query("insert into trusted_admins (guild_id, user_id) values ($1, 4)")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        let p = enforce_permits_preview(State(st.clone()), s.clone(), Path(g))
            .await
            .unwrap()
            .0;
        assert_eq!(p["count"], 0, "{p}");
        sqlx::query("delete from lock_snapshots where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        let r = fix(State(st.clone()), s.clone(), Path(g), body(ENFORCE_PERMITS))
            .await
            .unwrap();
        assert_eq!(r.0["version"], 2, "{}", r.0);
        let (_, c) = crate::store::current(&st.db, g).await.unwrap();
        assert_eq!(c["misc"], json!({"prefix": "t!", "enforce_permits": true}));
        assert!(enforce_permits_check(&c).is_none());
        sqlx::query("delete from trusted_admins where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        wipe(&st, g).await;
    }

    /// Exemptions by role: the row names each saved role and who holds it, the Fix queues the
    /// bot's move once, and the row then says the move runs.
    #[tokio::test]
    async fn exempt_roles_row_and_fix() {
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_901_300_000).await else {
            return;
        };
        let roles = json!([
            {"id": g.to_string(), "name": "@everyone", "permissions": "1024", "position": 0},
            {"id": "50", "name": "Helpers", "permissions": "0", "position": 1},
            {"id": "60", "name": "Brim", "permissions": "8", "position": 2, "managed": true},
        ]);
        mock_discord(&mut st, g, roles).await;
        wipe(&st, g).await;
        let clear = || async {
            sqlx::query("delete from scheduled_jobs where guild_id = $1")
                .bind(g)
                .execute(&st.db)
                .await
                .unwrap();
        };
        clear().await;
        let c = json!({"whitelist": {"roles": ["50"], "invites": {"roles": ["50"]}}, "catch": {"roles": ["99"]}});
        sqlx::query("insert into guild_config (guild_id, version, config) values ($1, 1, $2)")
            .bind(g)
            .bind(&c)
            .execute(&st.db)
            .await
            .unwrap();
        let row = |v: &Value| {
            v["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == "exempt_roles")
                .cloned()
        };
        let v = score(State(st.clone()), s.clone(), Path(g))
            .await
            .unwrap()
            .0;
        let r = row(&v).expect("the row is shown");
        let d = r["detail"].as_str().unwrap();
        assert!(d.contains("@Helpers (Spam, Invite links)"), "{d}");
        assert!(d.contains("a deleted role (99) (Golden channel)"), "{d}");
        // Who holds them is read by the move, not on the load.
        assert!(d.contains("until you move them"), "{d}");
        assert_eq!(r["fix"]["setting"], crate::exempt_roles::FIX);
        for _ in 0..2 {
            let f = fix(
                State(st.clone()),
                s.clone(),
                Path(g),
                body(crate::exempt_roles::FIX),
            )
            .await
            .unwrap();
            assert_eq!(f.0["queued"], true);
        }
        let jobs: Vec<Value> = sqlx::query_scalar(
            "select payload from scheduled_jobs where guild_id = $1 and kind = 'exempt_roles_move'",
        )
        .bind(g)
        .fetch_all(&st.db)
        .await
        .unwrap();
        assert_eq!(jobs, [json!({"by": s.user_id})], "queued once");
        let v = score(State(st.clone()), s.clone(), Path(g))
            .await
            .unwrap()
            .0;
        let r = row(&v).unwrap();
        assert!(
            r["fix"].is_null() && r["detail"].as_str().unwrap().contains("moving"),
            "{r}"
        );
        clear().await;
        wipe(&st, g).await;
        let v = score(State(st.clone()), s.clone(), Path(g))
            .await
            .unwrap()
            .0;
        assert!(row(&v).is_none(), "no saved roles, no row");
    }

    /// The recommended setup: a server whose parts have other values gets the profile row and the
    /// Backups row, the Fix writes every difference once, and both rows are gone afterwards.
    #[tokio::test]
    async fn security_setup_row_and_fix() {
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_901_400_000).await else {
            return;
        };
        let roles = json!([
            {"id": g.to_string(), "name": "@everyone", "permissions": "1024", "position": 0},
            {"id": "60", "name": "Brim", "permissions": "8", "position": 1, "managed": true},
        ]);
        mock_discord(&mut st, g, roles).await;
        wipe(&st, g).await;
        sqlx::query("insert into guild_config (guild_id, version, config) values ($1, 1, $2)")
            .bind(g)
            .bind(json!({"verification": {"enabled": true, "time_limit_ms": 120000}, "automod": {"enabled": true}}))
            .execute(&st.db)
            .await
            .unwrap();
        let rows = |v: &Value, id: &str| {
            v["rows"]
                .as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == id)
                .cloned()
        };
        let v = score(State(st.clone()), s.clone(), Path(g))
            .await
            .unwrap()
            .0;
        let r = rows(&v, "security_profile").expect("the row is shown");
        assert_eq!(r["fix"]["setting"], crate::security_setup::FIX);
        let lines = r["changes"].as_array().unwrap();
        let line = lines
            .iter()
            .find(|l| {
                l["text"]
                    .as_str()
                    .unwrap()
                    .contains("2 minutes to 5 minutes")
            })
            .unwrap_or_else(|| panic!("{lines:?}"));
        // Kept: the line goes and counts as fine; Show again brings it back.
        let keep = |k: &Value| {
            Json(FixBody {
                shown: k["shown"].as_str().map(String::from),
                role_id: k["role_id"].as_str().map(String::from),
                channel_id: None,
                setting: k["setting"].as_str().map(String::from),
                move_under_bot: false,
                run: None,
            })
        };
        let _ = fix(State(st.clone()), s.clone(), Path(g), keep(&line["keep"]))
            .await
            .unwrap();
        let v2 = score(State(st.clone()), s.clone(), Path(g))
            .await
            .unwrap()
            .0;
        let r2 = rows(&v2, "security_profile").expect("other lines still differ");
        assert_eq!(r2["changes"].as_array().unwrap().len(), lines.len() - 1);
        let mut back = line["keep"].clone();
        back["setting"] = json!(crate::rowmodel::UNKEEP);
        let _ = fix(State(st.clone()), s.clone(), Path(g), keep(&back))
            .await
            .unwrap();
        // A row that is not a choice cannot be kept.
        back["role_id"] = json!("quarantine_unset");
        back["setting"] = json!(crate::rowmodel::KEEP);
        assert!(fix(State(st.clone()), s.clone(), Path(g), keep(&back))
            .await
            .is_err());
        assert!(rows(&v, "backups_off").is_some());
        assert_eq!(rows(&v, "backups_off").unwrap()["fix"]["need"], 4);
        let f = fix(
            State(st.clone()),
            s.clone(),
            Path(g),
            body(crate::security_setup::BACKUPS_FIX),
        )
        .await
        .unwrap();
        assert_eq!(f.0["ok"], true);
        let f = fix(
            State(st.clone()),
            s.clone(),
            Path(g),
            body(crate::security_setup::FIX),
        )
        .await
        .unwrap();
        assert!(f.0["changed"].as_array().unwrap().len() > 15, "{}", f.0);
        let (_, c) = crate::store::current(&st.db, g).await.unwrap();
        assert_eq!(c["verification"]["time_limit_ms"], 300_000);
        assert_eq!(c["backups"]["enabled"], true);
        // Anti-nuke has its own row, so the recommended setup leaves it to that row (D5).
        assert_eq!(c["antinuke"]["enabled"], Value::Null);
        assert_eq!(c["automod"]["filters"]["bad_sites"]["action"], "timeout");
        assert_eq!(c["misc"]["warn_actions"].as_array().unwrap().len(), 2);
        let v = score(State(st.clone()), s.clone(), Path(g))
            .await
            .unwrap()
            .0;
        assert!(rows(&v, "security_profile").is_none() && rows(&v, "backups_off").is_none());
        assert_eq!(
            rows(&v, "module_anti-nuke").unwrap()["fix"]["setting"],
            "enable_antinuke"
        );
        // Pressed again with nothing left to change: no new version.
        let f = fix(
            State(st.clone()),
            s.clone(),
            Path(g),
            body(crate::security_setup::FIX),
        )
        .await
        .unwrap();
        assert!(f.0["changed"].is_null());
        wipe(&st, g).await;
    }

    /// Move to main roles: each main role gets @everyone's bits, @everyone ends with none, and
    /// a backup is taken first.
    #[tokio::test]
    async fn everyone_permissions_move_to_the_main_roles() {
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_901_000_000).await else {
            return;
        };
        let roles = json!([
            {"id": g.to_string(), "name": "@everyone", "permissions": "1024", "position": 0},
            {"id": "50", "name": "Member", "permissions": "2048", "position": 1},
            {"id": "60", "name": "Brim", "permissions": "8", "position": 2, "managed": true},
        ]);
        let seen = mock_discord(&mut st, g, roles).await;
        wipe(&st, g).await;
        // No main roles: refused, nothing is made.
        let r = fix(
            State(st.clone()),
            s.clone(),
            Path(g),
            body(EVERYONE_TO_MAIN),
        )
        .await;
        assert!(matches!(r, Err(ApiError::BadRequest(m)) if m.contains("no main roles")));
        // The confirm names the members who hold no main role: 2, not the bot 3 or 4 on role 50.
        assert_eq!(members_without(&st, g, &[50]).await.unwrap(), (1, false));
        // Role 99 was deleted in Discord: alone it is refused with where to pick main roles.
        let c = json!({"lockdown": {"main_roles": ["99"]}, "verification": {"enabled": true}});
        sqlx::query("insert into guild_config (guild_id, version, config) values ($1, 1, $2)")
            .bind(g)
            .bind(&c)
            .execute(&st.db)
            .await
            .unwrap();
        // Refused during a lock, whose snapshot would put the old permissions back.
        let lock =
            "insert into lock_snapshots (guild_id, kind, snapshot) values ($1, 'role', '{}')";
        sqlx::query(lock).bind(g).execute(&st.db).await.unwrap();
        let r = fix(
            State(st.clone()),
            s.clone(),
            Path(g),
            body(EVERYONE_TO_MAIN),
        )
        .await;
        assert!(matches!(r, Err(ApiError::BadRequest(m)) if m.contains("lockdown")));
        sqlx::query("delete from lock_snapshots where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        let r = fix(
            State(st.clone()),
            s.clone(),
            Path(g),
            body(EVERYONE_TO_MAIN),
        )
        .await;
        assert!(matches!(r, Err(ApiError::BadRequest(m)) if m.contains("Lockdown > Main roles")));
        // Beside a live main role it is skipped.
        sqlx::query("update guild_config set config = $2 where guild_id = $1")
            .bind(g)
            .bind(json!({"lockdown": {"main_roles": ["50", "99"]}, "verification": {"enabled": true}}))
            .execute(&st.db)
            .await
            .unwrap();
        assert!(seen.lock().unwrap().is_empty(), "nothing changed yet");
        let r = fix(
            State(st.clone()),
            s.clone(),
            Path(g),
            body(EVERYONE_TO_MAIN),
        )
        .await
        .unwrap();
        assert!(r.0["backup"].is_i64(), "{}", r.0);
        let seen = seen.lock().unwrap().clone();
        assert_eq!(
            seen[&format!("/guilds/{g}/roles/50")],
            json!({"permissions": "3072"})
        );
        assert_eq!(
            seen[&format!("/guilds/{g}/roles/{g}")],
            json!({"permissions": "0"})
        );
        // A row with dangerous bits is a strip, never a move.
        let roles = json!([{"id": g.to_string(), "permissions": "8", "position": 0}]);
        let _ = mock_discord(&mut st, g, roles).await;
        assert!(matches!(
            fix(
                State(st.clone()),
                s.clone(),
                Path(g),
                body(EVERYONE_TO_MAIN)
            )
            .await,
            Err(ApiError::BadRequest(_))
        ));
        wipe(&st, g).await;
    }

    /// A saved main role deleted in Discord does not stop Create Member role (owner decision 2026-11-17).
    #[tokio::test]
    async fn member_role_replaces_deleted_main_roles() {
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_901_500_000).await else {
            return;
        };
        let at = |st: AppState, c: Value| async move {
            wipe(&st, g).await;
            let q = "insert into guild_config (guild_id, version, config) values ($1, 1, $2)";
            sqlx::query(q)
                .bind(g)
                .bind(&c)
                .execute(&st.db)
                .await
                .unwrap();
        };
        let run = |st: AppState| {
            let s = s.clone();
            async move {
                let _ = fix(State(st.clone()), s, Path(g), body(MEMBER_ROLE))
                    .await
                    .unwrap();
                crate::store::current(&st.db, g).await.unwrap().1
            }
        };
        let dead = json!({"lockdown": {"main_roles": ["99"]}, "verification": {"enabled": true, "roles": ["99"]}});
        // No role named Member: one is made (the mock gives it id 77).
        let only_everyone = json!([{"id": g.to_string(), "permissions": "0", "position": 0}]);
        let _ = mock_discord(&mut st, g, only_everyone).await;
        at(st.clone(), dead.clone()).await;
        let c = run(st.clone()).await;
        assert_eq!(c["lockdown"]["main_roles"], json!(["77"]));
        assert_eq!(c["verification"]["roles"], json!(["77"]));
        // A fit role named Member is taken over; one that may mention @everyone never.
        let roles = json!([
            {"id": g.to_string(), "permissions": "0", "position": 0},
            {"id": "30", "name": "Member", "permissions": "131072", "position": 1},
            {"id": "40", "name": "Member", "permissions": "1024", "position": 1},
            {"id": "60", "name": "Brim", "permissions": "8", "position": 2, "managed": true},
        ]);
        let seen = mock_discord(&mut st, g, roles).await;
        at(st.clone(), dead.clone()).await;
        let c = run(st.clone()).await;
        assert_eq!(c["lockdown"]["main_roles"], json!(["40"]));
        assert_eq!(c["verification"]["roles"], json!(["40"]));
        // A taken-over Member role is the server's own: it keeps its look (question 10).
        assert!(
            !seen
                .lock()
                .unwrap()
                .contains_key(&format!("/guilds/{g}/roles/40")),
            "{:?}",
            seen.lock().unwrap()
        );
        let coloured = json!([
            {"id": g.to_string(), "permissions": "0", "position": 0},
            {"id": "40", "name": "Member", "permissions": "1024", "position": 1, "color": 255},
            {"id": "60", "name": "Brim", "permissions": "8", "position": 2, "managed": true},
        ]);
        let seen = mock_discord(&mut st, g, coloured).await;
        at(st.clone(), dead).await;
        let _ = run(st.clone()).await;
        assert!(
            seen.lock().unwrap().is_empty(),
            "{:?}",
            seen.lock().unwrap()
        );
        // A live main role with deleted verification roles: verification gets the main role.
        at(
            st.clone(),
            json!({"lockdown": {"main_roles": ["40"]}, "verification": {"enabled": true, "roles": ["98"]}}),
        )
        .await;
        let c = run(st.clone()).await;
        assert_eq!(c["lockdown"]["main_roles"], json!(["40"]));
        assert_eq!(c["verification"]["roles"], json!(["40"]));
        wipe(&st, g).await;
    }

    /// Turn on saves `enabled` as a config version, and keeps each section's own write bar.
    #[tokio::test]
    async fn turn_on_saves_the_switch_as_a_version() {
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(9_902_000_000).await else {
            return;
        };
        wipe(&st, g).await;
        let r = fix(
            State(st.clone()),
            s.clone(),
            Path(g),
            body("enable_joingate"),
        )
        .await
        .unwrap();
        let (v, c) = crate::store::current(&st.db, g).await.unwrap();
        assert_eq!(
            (r.0["version"].as_i64(), c["joingate"]["enabled"].clone()),
            (Some(v as i64), json!(true))
        );
        // With the wizard's values: a Join Gate with no filter on does nothing.
        assert_eq!(c["joingate"]["account_age"]["enabled"], json!(true));
        let (v, mut c) = crate::store::current(&st.db, g).await.unwrap();
        c["modules"]["logging"] = json!(false);
        let on = Some(crate::overview_on::LOGGING_ON);
        let _ = setup_fix(&st, &s, g, Level::Admin, v, &c, on, None)
            .await
            .unwrap()
            .unwrap();
        let (_, c) = crate::store::current(&st.db, g).await.unwrap();
        assert_eq!(c["modules"]["logging"], json!(true));
        // The Fix of a test mode row turns only the test mode off.
        let (v, mut c) = crate::store::current(&st.db, g).await.unwrap();
        c["joingate"]["test_mode"] = json!(true);
        c["catch"] = json!({"enabled": true, "action": "Log"});
        let _ = setup_fix(
            &st,
            &s,
            g,
            Level::Owner,
            v,
            &c,
            Some("test_mode_off_joingate"),
            None,
        )
        .await
        .unwrap()
        .unwrap();
        let (v, c) = crate::store::current(&st.db, g).await.unwrap();
        assert_eq!(c["joingate"]["test_mode"], json!(false));
        assert_eq!(c["joingate"]["enabled"], json!(true));
        assert_eq!(c["catch"]["action"], json!("Log"));
        let _ = setup_fix(
            &st,
            &s,
            g,
            Level::Owner,
            v,
            &c,
            Some("test_mode_off_catch"),
            None,
        )
        .await
        .unwrap()
        .unwrap();
        let (v, c) = crate::store::current(&st.db, g).await.unwrap();
        assert_eq!(c["catch"]["action"], json!("Softban"));
        assert_eq!(c["catch"]["enabled"], json!(true));
        // A Trusted Admin cannot switch Anti-nuke, as on its page.
        let r = setup_fix(
            &st,
            &s,
            g,
            Level::Admin,
            v,
            &c,
            Some("enable_antinuke"),
            None,
        )
        .await;
        assert!(matches!(r, Err(ApiError::Forbidden(_))));
        assert!(setup_fix(
            &st,
            &s,
            g,
            Level::Owner,
            v,
            &c,
            Some("verification_level"),
            None
        )
        .await
        .unwrap()
        .is_none());
        // The Suspicious account filter goes on, also with no filters saved yet.
        let (v, mut c) = crate::store::current(&st.db, g).await.unwrap();
        c["automod"] = json!({"enabled": true});
        let _ = setup_fix(&st, &s, g, Level::Owner, v, &c, Some(SUSPICION), None)
            .await
            .unwrap()
            .unwrap();
        let (_, c) = crate::store::current(&st.db, g).await.unwrap();
        assert_eq!(c["automod"]["filters"]["suspicion"]["enabled"], json!(true));
        // A Trusted Admin gives the staff permits Auto Setup's Automod Immunity flag; other
        // flags and other permits stay.
        sqlx::query("insert into permits (guild_id, name, rank, perms, limits, whitelist) values ($1,'Moderators',1,'{}','{}','{words}'), ($1,'Helpers',0,'{}','{}','{}')")
            .bind(g).execute(&st.db).await.unwrap();
        let (v, c) = crate::store::current(&st.db, g).await.unwrap();
        let r = setup_fix(
            &st,
            &s,
            g,
            Level::Admin,
            v,
            &c,
            Some(AUTOMOD_WHITELIST),
            None,
        )
        .await
        .unwrap()
        .unwrap();
        assert!(r.0["version"].is_number());
        assert!(brim_core::permits::unwhitelisted_staff(&st.db, g)
            .await
            .unwrap()
            .is_empty());
        let wl: Vec<(String, Vec<String>)> =
            sqlx::query_as("select name, whitelist from permits where guild_id = $1 order by name")
                .bind(g)
                .fetch_all(&st.db)
                .await
                .unwrap();
        assert_eq!(
            wl,
            [
                ("Helpers".into(), vec![]),
                ("Moderators".into(), vec!["words".into(), "automod".into()])
            ]
        );
        sqlx::query("delete from permits where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        wipe(&st, g).await;
    }

    #[tokio::test]
    async fn a_claim_for_a_server_without_the_bot_counts_nothing() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_300_000_000 + std::process::id() as i64;
        sqlx::query("insert into rescue_key (guild_id, key_hash) values ($1, $2) on conflict (guild_id) do update set key_hash = $2")
            .bind(g).bind(hash("k")).execute(&db).await.unwrap();
        // Discord answers 404: no such server, or Brim is not in it. Anyone may try now, so
        // nothing is counted or posted, and the answer is the wrong-key one.
        let app =
            axum::Router::new().fallback(|| async { (axum::http::StatusCode::NOT_FOUND, "{}") });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        let st = AppState {
            db: db.clone(),
            discord: crate::discord::Discord {
                http: reqwest::Client::builder().no_proxy().build().unwrap(),
                client_id: String::new(),
                client_secret: String::new(),
                bot_token: String::new(),
                redirect_uri: String::new(),
                api,
                memo: Default::default(),
                limits: Default::default(),
            },
            secure: false,
            rate: Default::default(),
            ips: Default::default(),
            vpn_logged: Default::default(),
        };
        let s = Sess {
            id: String::new(),
            user_id: g,
            username: "x".into(),
            access_token: String::new(),
            stepped_up: false,
            step_up_guild: None,
            csrf: String::new(),
        };
        let claim = Claim {
            guild_id: g.to_string(),
            key: Some("k".into()),
            code: None,
        };
        let r = rescue_claim(State(st), s, Json(claim)).await;
        assert!(matches!(
            r,
            Err(ApiError::Forbidden("invalid rescue key or code"))
        ));
        let kept: bool =
            sqlx::query_scalar("select exists(select 1 from rescue_key where guild_id = $1)")
                .bind(g)
                .fetch_one(&db)
                .await
                .unwrap();
        let eo: bool =
            sqlx::query_scalar("select exists(select 1 from rescue_owners where server_id = $1) or exists(select 1 from rescue_claim_fails where guild_id = $1)")
                .bind(g)
                .fetch_one(&db)
                .await
                .unwrap();
        assert!(kept && !eo);
        sqlx::query("delete from rescue_key where guild_id = $1")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn claim_needs_key_and_code_once() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_200_000_000 + std::process::id() as i64;
        let secret = crate::otp::new_secret();
        let sealed = seal("k", &secret);
        assert!(!sealed.contains(&secret));
        assert_eq!(unseal("k", &sealed).unwrap(), secret);
        assert_ne!(unseal("j", &sealed).unwrap_or_default(), secret);
        sqlx::query("insert into rescue_key (guild_id, key_hash, totp_secret) values ($1, $2, $3) on conflict (guild_id) do update set key_hash = $2, totp_secret = $3")
            .bind(g).bind(hash("k")).bind(&sealed).execute(&db).await.unwrap();
        let code = crate::otp::current(&secret);
        assert!(claim_key(&db, (g, 7), 6, (None, Some(&code)))
            .await
            .is_err());
        assert!(claim_key(&db, (g, 7), 6, (Some("k"), None)).await.is_err());
        // A code a Secure my account press used is refused too.
        let step = crate::otp::step(&secret, &code).unwrap().unwrap() as i64;
        sqlx::query("update rescue_key set last_step = $2 where guild_id = $1")
            .bind(g)
            .bind(step)
            .execute(&db)
            .await
            .unwrap();
        assert!(claim_key(&db, (g, 7), 6, (Some("k"), Some(&code)))
            .await
            .is_err());
        sqlx::query("update rescue_key set last_step = $2 where guild_id = $1")
            .bind(g)
            .bind(step - 2)
            .execute(&db)
            .await
            .unwrap();
        claim_key(&db, (g, 7), 6, (Some("k"), Some(&code)))
            .await
            .unwrap();
        assert!(claim_key(&db, (g, 7), 6, (Some("k"), Some(&code)))
            .await
            .is_err());
        sqlx::query("delete from rescue_owners where server_id = $1")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
    }

    /// Not removed by purge_guild on purpose (its column is `server_id`).
    async fn drop_claim(db: &sqlx::PgPool, g: i64) {
        sqlx::query("delete from rescue_owners where server_id = $1")
            .bind(g)
            .execute(db)
            .await
            .unwrap();
    }

    /// A rescue key "k" with an authenticator; returns a current code.
    async fn add_key(db: &sqlx::PgPool, g: i64) -> String {
        let secret = crate::otp::new_secret();
        sqlx::query("insert into rescue_key (guild_id, key_hash, totp_secret) values ($1, $2, $3) on conflict (guild_id) do update set key_hash = $2, totp_secret = $3, code_fails = 0")
            .bind(g).bind(hash("k")).bind(seal("k", &secret)).execute(db).await.unwrap();
        crate::otp::current(&secret)
    }

    #[tokio::test]
    async fn claim_is_single_use() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_100_000_000 + std::process::id() as i64;
        let code = add_key(&db, g).await;
        assert!(matches!(
            claim_key(&db, (g, 7), 5, (Some("bad"), Some(&code))).await,
            Err(ApiError::Forbidden(_))
        ));
        claim_key(&db, (g, 7), 5, (Some("k"), Some(&code)))
            .await
            .unwrap();
        assert!(matches!(
            claim_key(&db, (g, 7), 5, (Some("k"), Some(&code))).await,
            Err(ApiError::Forbidden(_))
        ));
        let n: i64 = sqlx::query_scalar(
            "select count(*) from rescue_owners where server_id = $1 and user_id = 5 and discord_owner = 7",
        )
        .bind(g)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(n, 1);
        drop_claim(&db, g).await;
        for t in ["scheduled_jobs"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "delete from {t} where guild_id = $1"
            )))
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        }
    }

    /// security review: wrong codes count on the key (10 an hour, then it waits, also for the right
    /// code); a wrong key counts nothing; a key without an authenticator is refused; failed claims
    /// are posted once per hour per server with the count of the hour before.
    #[tokio::test]
    async fn wrong_codes_wait_on_the_key_and_old_keys_are_refused() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_103_000_000 + std::process::id() as i64;
        let code = add_key(&db, g).await;
        let wrong = if code == "000000" { "111111" } else { "000000" };
        for _ in 0..20 {
            let r = claim_key(&db, (g, 7), 5, (Some("bad"), Some(wrong))).await;
            assert!(matches!(r, Err(ApiError::Forbidden(_))));
        }
        for _ in 0..MAX_CODE_FAILS {
            let r = claim_key(&db, (g, 7), 5, (Some("k"), Some(wrong))).await;
            assert!(matches!(r, Err(ApiError::Forbidden(_))), "{r:?}");
        }
        let r = claim_key(&db, (g, 7), 5, (Some("k"), Some(&code))).await;
        assert!(matches!(r, Err(ApiError::TooMany(_))), "{r:?}");
        sqlx::query("update rescue_key set code_fails_since = now() - interval '61 minutes' where guild_id = $1")
            .bind(g).execute(&db).await.unwrap();
        claim_key(&db, (g, 7), 5, (Some("k"), Some(&code)))
            .await
            .unwrap();

        sqlx::query("insert into rescue_key (guild_id, key_hash) values ($1, $2) on conflict (guild_id) do update set key_hash = $2, totp_secret = null")
            .bind(g).bind(hash("k")).execute(&db).await.unwrap();
        let r = claim_key(&db, (g, 7), 6, (Some("k"), None)).await;
        assert!(matches!(r, Err(ApiError::Forbidden(_))), "{r:?}");
        assert!(
            rescue_expired(&db, g).await.unwrap(),
            "the owner is asked for a new key"
        );

        assert_eq!(claim_failed(&db, g).await.unwrap(), Some(0));
        assert_eq!(claim_failed(&db, g).await.unwrap(), None);
        assert_eq!(claim_failed(&db, g).await.unwrap(), None);
        sqlx::query("update rescue_claim_fails set since = now() - interval '61 minutes' where guild_id = $1")
            .bind(g).execute(&db).await.unwrap();
        assert_eq!(claim_failed(&db, g).await.unwrap(), Some(2));
        drop_claim(&db, g).await;
        for t in ["rescue_key", "rescue_claim_fails", "scheduled_jobs"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "delete from {t} where guild_id = $1"
            )))
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        }
    }

    /// Owner decision 2026-11-20: a claim moves Brim's Owner level to the claimer; the Discord owner
    /// account then has no level; a new Discord owner keeps it;
    /// the bot is told (owner_check) to run the handover; give-back and a claim by the Discord
    /// owner return it.
    #[tokio::test]
    async fn a_claim_moves_the_bot_owner_until_given_back() {
        use brim_core::permits::{bot_owner, resolve, Level as L};
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(9_101_000_000).await else {
            return;
        };
        let db = st.db.clone();
        let code = add_key(&db, g).await;
        claim_key(&db, (g, 7), 5, (Some("k"), Some(&code)))
            .await
            .unwrap();
        assert_eq!(bot_owner(&db, g, 7).await.unwrap(), 5);
        assert_eq!(
            bot_owner(&db, g, 8).await.unwrap(),
            5,
            "a new Discord owner keeps it"
        );
        assert_eq!(resolve(&db, g, 7, 5, false).await.unwrap(), L::Owner);
        assert_eq!(resolve(&db, g, 7, 7, false).await.unwrap(), L::None);
        let queued: bool = sqlx::query_scalar(
            "select exists(select 1 from scheduled_jobs where guild_id = $1 and kind = 'owner_check')",
        )
        .bind(g)
        .fetch_one(&db)
        .await
        .unwrap();
        assert!(queued);
        // The paused Discord owner account (the session in setup) is no owner on the dashboard.
        assert!(!crate::api::is_discord_owner(&st, &s, g).await.unwrap());
        let r = rescue_give_back(State(st.clone()), s.clone(), Path(g)).await;
        assert!(r.is_err(), "only the claimer gives it back");
        let claimer = Sess {
            user_id: 5,
            ..s.clone()
        };
        // As the bot's on_owner after the claim (the claim seeded the Discord owner).
        sqlx::query("update guild_owners set owner_id = 5 where guild_id = $1")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        assert!(crate::api::is_discord_owner(&st, &claimer, g)
            .await
            .unwrap());
        let status = rescue_status(State(st.clone()), claimer.clone(), Path(g))
            .await
            .unwrap();
        assert_eq!(status.0["paused_owner"], "7");
        add_key(&db, g).await;
        let _ = rescue_give_back(State(st.clone()), claimer, Path(g))
            .await
            .unwrap();
        assert_eq!(bot_owner(&db, g, 7).await.unwrap(), 7);
        let key: bool =
            sqlx::query_scalar("select exists(select 1 from rescue_key where guild_id = $1)")
                .bind(g)
                .fetch_one(&db)
                .await
                .unwrap();
        assert!(!key, "the claimer's key goes with it");
        // The Discord owner using its own key takes the bot back too.
        let code = add_key(&db, g).await;
        claim_key(&db, (g, 7), 5, (Some("k"), Some(&code)))
            .await
            .unwrap();
        let code = add_key(&db, g).await;
        claim_key(&db, (g, 7), 7, (Some("k"), Some(&code)))
            .await
            .unwrap();
        assert_eq!(bot_owner(&db, g, 7).await.unwrap(), 7);
        drop_claim(&db, g).await;
        brim_core::db::purge_guild(&db, g).await.unwrap();
    }

    /// Owner decision 11-17: after an ownership change the old key works 7 days and nobody makes a new one;
    /// after that the key is refused and the physical owner is asked for a new one.
    #[tokio::test]
    async fn the_old_rescue_key_works_7_days_after_a_handover() {
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(9_102_000_000).await else {
            return;
        };
        let db = st.db.clone();
        let handover = |ago: &'static str| {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "insert into owner_handovers (guild_id, old_owner, new_owner, at) values ($1, 1, 7, now() - interval '{ago}')
                 on conflict (guild_id) do update set at = excluded.at"
            )))
            .bind(g)
            .execute(&db)
        };
        sqlx::query("insert into guild_owners (guild_id, owner_id) values ($1, 7) on conflict (guild_id) do update set owner_id = 7")
            .bind(g).execute(&db).await.unwrap();
        let secret = crate::otp::new_secret();
        sqlx::query("insert into rescue_key (guild_id, key_hash, totp_secret, created_at) values ($1, $2, $3, now() - interval '30 days') on conflict (guild_id) do update set key_hash = $2, totp_secret = $3, created_at = excluded.created_at")
            .bind(g).bind(hash("k")).bind(seal("k", &secret)).execute(&db).await.unwrap();
        handover("8 days").await.unwrap();
        assert!(rescue_opens(&db, g).await.unwrap().is_none());
        assert!(rescue_expired(&db, g).await.unwrap());
        assert!(matches!(
            claim_key(&db, (g, 7), 5, (Some("k"), None)).await,
            Err(ApiError::Forbidden(m)) if m.contains("expired")
        ));
        handover("1 day").await.unwrap();
        let opens = rescue_opens(&db, g).await.unwrap().unwrap();
        let left = (opens - chrono::Utc::now()).num_hours();
        assert!((5 * 24 - 1..=6 * 24 + 1).contains(&left), "{opens}");
        assert!(!rescue_expired(&db, g).await.unwrap());
        // Inside the 7 days nobody makes a new key, and the refusal names the date.
        let r = rescue_regenerate(State(st.clone()), s.clone(), Path(g)).await;
        assert!(
            matches!(&r, Err(ApiError::BadRequest(m)) if m.contains("until")),
            "{:?}",
            r.err()
        );
        claim_key(
            &db,
            (g, 7),
            7,
            (Some("k"), Some(&crate::otp::current(&secret))),
        )
        .await
        .unwrap();
        // A key made after the handover is the new owner's: no grace, no expiry, no prompt.
        let _key = rescue_regenerate(State(st.clone()), s.clone(), Path(g))
            .await
            .unwrap();
        assert!(rescue_opens(&db, g).await.unwrap().is_none());
        assert!(!rescue_expired(&db, g).await.unwrap());
        // Its wrong codes count against that key only, not against the next one.
        sqlx::query(
            "update rescue_key set code_fails = $2, code_fails_since = now() where guild_id = $1",
        )
        .bind(g)
        .bind(MAX_CODE_FAILS)
        .execute(&db)
        .await
        .unwrap();
        let _key = rescue_regenerate(State(st.clone()), s.clone(), Path(g))
            .await
            .unwrap();
        let fails: (i32, bool) = sqlx::query_as(
            "select code_fails, code_fails_since is null from rescue_key where guild_id = $1",
        )
        .bind(g)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(fails, (0, true));
        // Each new key is on the History page.
        let lines: i64 = sqlx::query_scalar(
            "select count(*) from dashboard_audit where guild_id = $1 and text = '<@7> (7) made a new rescue key'",
        )
        .bind(g)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(lines, 2);
        drop_claim(&db, g).await;
        for t in [
            "dashboard_audit",
            "guild_config",
            "owner_handovers",
            "rescue_key",
            "guild_owners",
            "scheduled_jobs",
        ] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "delete from {t} where guild_id = $1"
            )))
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        }
    }
}
