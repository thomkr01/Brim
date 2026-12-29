use crate::{
    access::Level,
    api::{log_by, require, Res},
    auth::Sess,
    ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    routing::{get, post, put},
    Json, Router,
};
use brim_automod::{
    discord_api::{
        approve_rule, is_keyword_rule, rule_body, rule_fingerprint, BotAction, DiscordAutomodCfg,
        MentionScope, RuleSpec,
    },
    lockdown::{
        kind_from, missing, tshoot, Fix, JoinLock, LockKind, LockdownPrefs, Overwrite, Problem,
        RoleInfo, Snapshot,
    },
};
use brim_core::{
    jobs,
    push::access::{TEMP_VOICE_IN, TICKET_ACCESS},
};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/guilds/{guild}/lockdown", get(status))
        .route("/api/guilds/{guild}/lockdown/lock", post(lock))
        .route("/api/guilds/{guild}/lockdown/unlock", post(unlock))
        .route("/api/guilds/{guild}/lockdown/update", post(send_update))
        .route("/api/guilds/{guild}/lockdown/channels", get(channels))
        .route("/api/guilds/{guild}/lockdown/check", get(check))
        .route("/api/guilds/{guild}/lockdown/fix", post(fix))
        .route(
            "/api/guilds/{guild}/discord-rules",
            get(rules).post(create_rule),
        )
        .route(
            "/api/guilds/{guild}/discord-rules/{rule}",
            put(update_rule).delete(delete_rule),
        )
        .route(
            "/api/guilds/{guild}/discord-rules/{rule}/enabled",
            post(set_enabled),
        )
        .route(
            "/api/guilds/{guild}/discord-rules-migrate-words",
            post(migrate_words),
        )
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// A lock for the page. `parts`: the kinds of [`kind_from`] it covers, each a line there; `until`:
/// the end of its own timer; `channels`: Discord's channel list; `paused`: whether Discord lets
/// nobody in by an invite now.
fn lock_row(
    snap: &Snapshot,
    since: chrono::DateTime<chrono::Utc>,
    until: Option<chrono::DateTime<chrono::Utc>>,
    channels: &Value,
    paused: bool,
) -> Value {
    let kind = snap.kind.as_ref();
    let (server, roles, join) = kind.map(LockKind::covers).unwrap_or_default();
    let parts: Vec<&str> = [
        (server, "server"),
        (roles, "role"),
        (join == Some(JoinLock::Kick), "kick"),
        (join == Some(JoinLock::Ban), "ban"),
    ]
    .into_iter()
    .filter_map(|(on, part)| on.then_some(part))
    .collect();
    // The rest of a refused unlock holds nobody out.
    let join = join.filter(|_| !snap.is_left());
    let channel = kind.and_then(|k| match k {
        LockKind::Channel(c) => Some(c.to_string()),
        _ => None,
    });
    let name = channel.as_ref().map(|id| {
        let mut all = channels.as_array().into_iter().flatten();
        match (channels.as_array(), all.find(|c| c["id"] == **id)) {
            (_, Some(c)) => format!("#{}", c["name"].as_str().unwrap_or("?")),
            (Some(_), None) => "A deleted channel".into(),
            _ => format!("Channel {id}"),
        }
    });
    json!({"parts": parts, "join": join.map(|j| format!("{j:?}")), "left": snap.is_left(),
           "channel": channel, "name": name, "since": since, "until": until,
           "hidden": matches!(kind, Some(LockKind::Blind)),
           "invites_paused": snap.invites_paused && paused})
}

/// Whether the invites of `server`, as Discord gives it, are paused at `now`.
fn invites_paused(server: &Value, now: chrono::DateTime<chrono::Utc>) -> bool {
    let end = server["incidents_data"]["invites_disabled_until"].as_str();
    end.and_then(|e| chrono::DateTime::parse_from_rfc3339(e).ok())
        .is_some_and(|e| e > now)
}

async fn status(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Viewer, false).await?;
    type At = chrono::DateTime<chrono::Utc>;
    let rows: Vec<(sqlx::types::Json<Snapshot>, At)> = sqlx::query_as(
        "select snapshot, created_at from lock_snapshots where guild_id = $1 order by created_at",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    // Only the timers: not the next try of an unlock that is not finished, a deleted channel's end
    // or an unlock that someone pressed.
    let timers: Vec<(Value, At)> = sqlx::query_as(
        "select payload->'lock', run_at from scheduled_jobs
         where guild_id = $1 and kind = 'unlock' and payload ? 'lock'
           and not payload ?| array['left', 'gone', 'by'] order by run_at",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    // The page works without the names too.
    let one =
        |r: &(sqlx::types::Json<Snapshot>, At)| matches!(r.0.kind, Some(LockKind::Channel(_)));
    let channels = match rows.iter().any(one) {
        true => {
            let path = format!("/guilds/{guild}/channels");
            st.discord.known(&path).await.unwrap_or_default()
        }
        false => Value::Null,
    };
    // Discord ends a pause after 24 hours, while the lock goes on. No answer: nothing is said.
    let paused = match rows.iter().any(|(s, _)| s.invites_paused) {
        true => {
            let server = st.discord.known(&format!("/guilds/{guild}")).await;
            server.is_ok_and(|g| invites_paused(&g, chrono::Utc::now()))
        }
        false => false,
    };
    let locks: Vec<Value> = rows
        .iter()
        .map(|(snap, at)| {
            let timer = timers.iter().find(|t| t.0 == json!(snap.kind));
            let until = timer.filter(|_| !snap.is_left()).map(|t| t.1);
            lock_row(&snap.0, *at, until, &channels, paused)
        })
        .collect();
    Ok(Json(json!({ "locks": locks })))
}

/// Below Trusted Admin, the dashboard asks what the chat command asks: the `perm` permit, the
/// lock permit of each kind, and no panic mode mod command lock.
async fn may_lock(
    st: &AppState,
    s: &Sess,
    guild: i64,
    level: Level,
    perm: &str,
    kinds: &[LockKind],
) -> Result<(), ApiError> {
    if level >= Level::Admin {
        return Ok(());
    }
    let actor = brim_core::permits::Level::Custom {
        rank: 0,
        perms: crate::api::permit_perms(st, s, guild).await?,
        whitelist: vec![],
        limits: Default::default(),
    };
    if !actor.has(perm) {
        return Err(ApiError::Forbidden("you lack the permit for this"));
    }
    if let Some(p) = kinds.iter().find_map(|k| missing(|p| actor.has(p), k)) {
        return Err(ApiError::Forbidden(match p {
            "lock_channels" => "you lack the lock_channels permit",
            "lock_staff_roles" => "you lack the lock_staff_roles permit",
            _ => "you lack the lock_joins permit",
        }));
    }
    if crate::appeals::mod_lock(&mut *st.db.acquire().await?, guild).await? {
        return Err(ApiError::Forbidden(
            "panic mode has locked mod commands; only owners and Trusted Admins can do this now",
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
struct LockBody {
    kind: String,
    channel: Option<String>,
    duration_s: Option<i64>,
}

async fn lock(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<LockBody>,
) -> Res {
    let level = require(&st, &s, guild, Level::Editor, false).await?;
    let channel = b.channel.as_deref().and_then(|c| c.parse().ok());
    let kind = kind_from(&b.kind, channel)
        .ok_or_else(|| ApiError::BadRequest("unknown lock kind".into()))?;
    may_lock(&st, &s, guild, level, "lockdown", &[kind]).await?;
    let duration = b.duration_s.filter(|d| *d > 0);
    jobs::enqueue(
        &st.db,
        guild,
        "lock",
        // `by`: the bot runs it only while this person may still lock (security review).
        json!({"kind": b.kind, "channel": b.channel, "duration_s": duration, "by": s.user_id}),
        now(),
    )
    .await?;
    audit(&st, &s, guild, format!("locked the server ({})", b.kind)).await?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize, Default)]
struct UnlockBody {
    /// Lifts only the locks overlapping this kind; absent lifts everything.
    kind: Option<String>,
    /// The channel of the kind `channel`.
    channel: Option<String>,
}

async fn unlock(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    body: Option<Json<UnlockBody>>,
) -> Res {
    let level = require(&st, &s, guild, Level::Editor, false).await?;
    let b = body.map(|b| b.0).unwrap_or_default();
    let channel = b.channel.as_deref().and_then(|c| c.parse().ok());
    let which = match b.kind {
        Some(k) => Some(
            kind_from(&k, channel)
                .ok_or_else(|| ApiError::BadRequest("unknown lock kind".into()))?,
        ),
        None => None,
    };
    // As in chat: lifting needs the permit of every lock it lifts, also a combined one it overlaps.
    let active: Vec<(sqlx::types::Json<Snapshot>,)> =
        sqlx::query_as("select snapshot from lock_snapshots where guild_id = $1")
            .bind(guild)
            .fetch_all(&st.db)
            .await?;
    let lifts: Vec<LockKind> = active
        .into_iter()
        .filter_map(|(snap,)| snap.0.kind)
        .filter(|a| which.as_ref().is_none_or(|k| k.overlaps(a)))
        .chain(which.clone())
        .collect();
    may_lock(&st, &s, guild, level, "lockdown", &lifts).await?;
    // The timer of a lock stays until the bot lifts it: a refused unlock leaves the lock with its end.
    let lock = which.as_ref().map(|k| json!({"lock": k}));
    let mut job = lock.unwrap_or_else(|| json!({}));
    job["by"] = json!(s.user_id);
    jobs::enqueue(&st.db, guild, "unlock", job, now()).await?;
    let line = match which {
        Some(_) => "asked Brim to lift a lock",
        None => "asked Brim to lift every lock",
    };
    audit(&st, &s, guild, line.into()).await?;
    Ok(Json(json!({"ok": true})))
}

/// Text-like channels with whether a server lock already denies sending there ("locked") and
/// whether @everyone cannot see them ("private"); the dashboard flags both in its channel list.
async fn channels(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Viewer, false).await?;
    let (_, c) = crate::store::current(&st.db, guild).await?;
    let main: Vec<String> = c["lockdown"]["main_roles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str().map(String::from))
        .chain([guild.to_string()])
        .collect();
    let all = st
        .discord
        .known(&format!("/guilds/{guild}/channels"))
        .await?;
    let denies = |ch: &Value, bit: u64, roles: &[String]| {
        ch["permission_overwrites"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|o| {
                o["type"] == 0
                    && o["id"]
                        .as_str()
                        .is_some_and(|id| roles.iter().any(|r| r == id))
                    && o["deny"]
                        .as_str()
                        .and_then(|d| d.parse::<u64>().ok())
                        .is_some_and(|d| d & bit != 0)
            })
    };
    let everyone = [guild.to_string()];
    // Discord's order, as Channel Setup lists them (the category sort uses the categories too).
    let mut sorted = all.as_array().cloned().unwrap_or_default();
    crate::sections::discord_order(&mut sorted);
    let list: Vec<Value> = sorted
        .iter()
        .filter(|ch| matches!(ch["type"].as_u64(), Some(0 | 5 | 15)))
        .map(|ch| {
            json!({"id": ch["id"], "name": ch["name"],
            "locked": denies(ch, brim_automod::lockdown::SEND_MESSAGES, &main),
            "private": denies(ch, brim_automod::lockdown::VIEW_CHANNEL, &everyone)})
        })
        .collect();
    Ok(Json(json!(list)))
}

#[derive(Deserialize)]
struct UpdateBody {
    text: String,
}

/// "Send an update": a message to the people locked out, added to the `#server-locked` notice
/// of a hidden-channels lock, else posted in the Mod Logs channel.
async fn send_update(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<UpdateBody>,
) -> Res {
    let level = require(&st, &s, guild, Level::Editor, false).await?;
    may_lock(&st, &s, guild, level, "lock_updates", &[]).await?;
    let text = b.text.trim();
    if text.is_empty() || text.chars().count() > 1900 {
        return Err(ApiError::BadRequest("write 1 to 1900 characters".into()));
    }
    let locked: Option<(i32,)> = sqlx::query_as(
        "select 1 from lock_snapshots where guild_id = $1 and snapshot->>'locked_channel' is not null limit 1",
    )
    .bind(guild)
    .fetch_optional(&st.db)
    .await?;
    if locked.is_some() {
        // The bot owns the lock notice and numbers the update into it.
        jobs::enqueue(
            &st.db,
            guild,
            "lock_update",
            json!({"text": text, "by": s.user_id}),
            chrono::Utc::now().timestamp(),
        )
        .await?;
        return Ok(Json(json!({"ok": true})));
    }
    let (_, c) = crate::store::current(&st.db, guild).await?;
    let channel = c["logging"]["routes"]["mod_command"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| {
            ApiError::BadRequest("no lock channel or Mod logs channel to post in".into())
        })?;
    let log = brim_logging::Log::new("Lockdown Update", brim_logging::embed::ALERT).text(text);
    // The server's frame of its Moderation logs applies, as it does to the bot's own.
    let log = crate::discord::framed(&st.db, guild, "log.mod_command", log).await;
    st.discord
        .post_embed_with(
            guild,
            &crate::discord::Readers::load(&st.db, guild, &c).await?,
            &channel,
            log,
            json!([]),
        )
        .await
        .map(drop)
        .map_err(|e| ApiError::BadRequest(format!("{e:#}")))?;
    Ok(Json(json!({"ok": true})))
}

pub(crate) async fn audit(
    st: &AppState,
    s: &Sess,
    guild: i64,
    what: String,
) -> Result<(), ApiError> {
    audit_version(st, s, guild, what, None).await
}

/// [`audit`] for a route that committed config `version`: the line names it, so it can be rolled back.
async fn audit_version(
    st: &AppState,
    s: &Sess,
    guild: i64,
    what: String,
    version: Option<i32>,
) -> Result<(), ApiError> {
    let (_, c) = crate::store::current(&st.db, guild).await?;
    log_by(
        st,
        s,
        guild,
        &c,
        version,
        &format!("{what} from the dashboard"),
    )
    .await;
    Ok(())
}

async fn roles(st: &AppState, guild: i64) -> Result<(Vec<RoleInfo>, i32), ApiError> {
    let (roles, bot_pos) = crate::ops::roles_and_bot_pos(st, guild).await?;
    let info = roles
        .iter()
        .map(|r| RoleInfo {
            id: r.id.parse().unwrap_or(0),
            perms: r.perms(),
            position: r.position as i32,
            managed: r.managed,
        })
        .collect();
    Ok((info, bot_pos as i32))
}

async fn problems(st: &AppState, guild: i64) -> Result<Vec<Problem>, ApiError> {
    // A lock has taken writing from the main roles already, so the check would offer to give it
    // back. Same for panic mode and a nuke revert.
    if brim_core::push::live::no_backup_now(&st.db, guild).await? {
        return Err(ApiError::Busy(
            "a lock, panic mode or a nuke revert is on: check again when it ends",
        ));
    }
    let (_, c) = crate::store::current(&st.db, guild).await?;
    let (info, bot_pos) = roles(st, guild).await?;
    let channels = st
        .discord
        .known(&format!("/guilds/{guild}/channels"))
        .await?;
    let bot = st.discord.bot_id().await?;
    let staff = brim_core::permits::all_staff_roles(&st.db, guild).await?;
    let voice = temp_voice(st, guild).await?;
    Ok(problems_of(
        guild, &c, &staff, &info, &channels, bot_pos, &bot, &voice,
    ))
}

/// The server's temporary voice channels: Brim lets their owner and invited members in on purpose.
pub(crate) async fn temp_voice(st: &AppState, guild: i64) -> Result<Vec<u64>, ApiError> {
    let ids: Vec<i64> =
        sqlx::query_scalar("select channel_id from temp_voice_channels where guild_id = $1")
            .bind(guild)
            .fetch_all(&st.db)
            .await?;
    Ok(ids.into_iter().map(|i| i as u64).collect())
}

/// The check on roles and channels already read: `channels` is Discord's channel list, `me` the
/// bot's user id, `voice` the temporary voice channels. The Lockdown card and the Overview rows
/// both use it.
#[allow(clippy::too_many_arguments)]
fn problems_of(
    guild: i64,
    c: &Value,
    staff: &[i64],
    info: &[RoleInfo],
    channels: &Value,
    bot_pos: i32,
    me: &str,
    voice: &[u64],
) -> Vec<Problem> {
    let main: Vec<u64> = c["lockdown"]["main_roles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str()?.parse().ok())
        .collect();
    let num = |v: &Value| v.as_str().and_then(|s| s.parse().ok()).unwrap_or(0);
    let tickets = crate::tickets::categories(c);
    let staff: Vec<u64> = staff.iter().map(|&r| r as u64).collect();
    let list = channels.as_array().cloned().unwrap_or_default();
    // Each channel as Discord shows it, so the list never says "unknown" for a category or a
    // voice, stage or forum channel.
    let place = |id: u64| {
        let Some(c) = list.iter().find(|c| num(&c["id"]) == id) else {
            return format!("Channel {id}");
        };
        // The page reads `<...>` in the text as a mention, so a name never carries one.
        let name = c["name"].as_str().unwrap_or("?").replace(['<', '>'], "");
        match c["type"].as_i64() {
            Some(4) => format!("Category {name}"),
            Some(2) => format!("Voice channel {name}"),
            Some(13) => format!("Stage channel {name}"),
            _ => format!("#{name}"),
        }
    };
    // What Brim's own layout gives a member in a channel: a ticket's member may do what the ticket
    // layout gives them, and a temporary voice channel's member what it gives them. Only more counts.
    let layout_of = |c: &Value| {
        let ticket = c["parent_id"]
            .as_str()
            .is_some_and(|p| tickets.contains(&p));
        match (ticket, voice.contains(&num(&c["id"]))) {
            (true, _) => TICKET_ACCESS,
            (_, true) => TEMP_VOICE_IN,
            _ => 0,
        }
    };
    // A member overwrite is checked without its layout bits, and a Fix gives them back
    // (`kept`), so a Fix never takes a member's access to their own ticket or voice channel.
    let mut overwrites: Vec<Overwrite> = Vec::new();
    let mut kept: Vec<(u64, u64, u64)> = Vec::new();
    // With no main role, setup lets @everyone write in the golden channel: that is how it catches.
    let golden = num(&c["catch"]["channel"]);
    let catching = crate::overview::on(c, "catch") && list.iter().any(|c| num(&c["id"]) == golden);
    let open = catching && !main.iter().any(|m| info.iter().any(|r| r.id == *m));
    for c in &list {
        let layout = layout_of(c);
        let trap = open && num(&c["id"]) == golden;
        // Brim's own overwrite is the one that locks: it is not a way around a lock.
        for o in c["permission_overwrites"].as_array().into_iter().flatten() {
            let member = o["type"] == 1;
            if !(o["type"] == 0 || (member && o["id"] != me)) {
                continue;
            }
            let (channel, role, allow) = (num(&c["id"]), num(&o["id"]), num(&o["allow"]));
            let meant = match member {
                true => layout,
                false if trap && role == guild as u64 => crate::channel_access::CATCH_ALLOW,
                false => 0,
            };
            overwrites.push(Overwrite {
                channel,
                role,
                allow: allow & !meant,
                deny: num(&o["deny"]),
                member,
            });
            if allow & meant != 0 {
                kept.push((channel, role, allow & meant));
            }
        }
    }
    // The golden channel is checked against the layout Brim sets there, not skipped.
    let intended: Vec<(u64, u64)> = catching
        .then_some((golden, crate::channel_access::CATCH_ALLOW))
        .into_iter()
        .collect();
    let prefs: LockdownPrefs = serde_json::from_value(c["lockdown"].clone()).unwrap_or_default();
    let mut found = tshoot(
        guild as u64,
        &main,
        &staff,
        info,
        &overwrites,
        place,
        bot_pos,
        prefs.takes(),
        &intended,
    );
    for f in found.iter_mut().flat_map(|p| p.fixes.iter_mut()) {
        if let Fix::SetOverwrite(o) = f {
            if let Some((.., held)) = kept.iter().find(|k| (k.0, k.1) == (o.channel, o.role)) {
                o.allow |= held;
            }
        }
    }
    found
}

/// Fix setting of the Overview rows [`overview_check`].
pub const FIX: &str = "lockdown_check";

/// One Overview row for each line of the check, from what Overview already read, with the
/// Lockdown page's own words. Only while the lock takes writing (its channel part), and never
/// while a lock, panic mode or a nuke revert is on (`locked`). A row's Fix runs that line's fixes
/// (`shown` is its id); `own` keeps a line that waits for its own press out of Fix all.
#[allow(clippy::too_many_arguments)]
pub(crate) fn overview_check(
    guild: i64,
    c: &Value,
    staff: &[i64],
    l: &brim_core::push::live::Live,
    me: &str,
    locked: bool,
    voice: &[u64],
) -> Vec<Value> {
    // The page's own rule (W10): the check runs whatever the lock covers; only a lock that is on
    // now hides it, because its denies are the lock itself.
    if locked {
        return vec![];
    }
    let info: Vec<RoleInfo> = l
        .image
        .roles
        .iter()
        .map(|r| RoleInfo {
            id: r.id,
            perms: r.permissions,
            position: r.position as i32,
            managed: r.managed,
        })
        .collect();
    let list = problems_of(
        guild,
        c,
        staff,
        &info,
        &l.channels,
        l.bot_pos as i32,
        me,
        voice,
    );
    list.into_iter()
        .map(|p| {
            let fix = p.fixes.first().map(|_| brim_antinuke::security::Fix {
                label: "Fix",
                role_id: None,
                channel_id: None,
                setting: Some(FIX),
                move_under_bot: false,
            });
            let mut row = json!(brim_antinuke::security::Check {
                id: format!("lockdown_{}", p.id),
                severity: brim_antinuke::security::Severity::Warn,
                title: "",
                detail: p.text,
                fix,
                steps: vec![],
            });
            row["title"] = json!(p.title);
            row["page"] = json!("lockdown_settings");
            row["page_label"] = json!("Open Lockdown");
            if row["fix"].is_object() {
                row["fix"]["shown"] = json!(p.id);
                row["fix"]["own"] = json!(p.own);
                // What Fix changes, for its question, and what is true after it, for the notice.
                row["fix"]["does"] = json!(p.does);
                row["fix"]["done"] = json!(p.done);
            }
            row
        })
        .collect()
}

async fn check(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Viewer, false).await?;
    Ok(Json(json!(problems(&st, guild).await?)))
}

#[derive(Deserialize, Default)]
pub(crate) struct FixPick {
    /// Ids of the automatic fixes the page showed: Apply Fix runs only what was reviewed.
    #[serde(default)]
    shown: Vec<String>,
}

/// The fixes of the lines the page showed (`shown`), found again now, or `None` when one of them
/// is gone or has no fix now: Apply Fix runs only what was reviewed. A line found since the page
/// showed it is left for the next check.
fn chosen(problems: &[Problem], b: &FixPick) -> Option<Vec<Fix>> {
    let mut out = vec![];
    for id in &b.shown {
        let p = problems.iter().find(|p| &p.id == id)?;
        if p.fixes.is_empty() {
            return None;
        }
        out.extend(p.fixes.iter().copied());
    }
    (!out.is_empty()).then_some(out)
}

/// Fix issues: applies every fix the check found. Refused when they are not the ones the page
/// showed.
pub(crate) async fn fix(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    b: Option<Json<FixPick>>,
) -> Res {
    require(&st, &s, guild, Level::Admin, true).await?;
    crate::sections::not_protecting(&st, guild).await?;
    let b = b.map(|b| b.0).unwrap_or_default();
    // Brim's own change, not "made in Discord": the saved layout takes it, also what a Fix that
    // stopped part way changed. The Overview row's Fix is recorded by its caller.
    let (out, t) = crate::discord::recording(run_fixes(&st, &s, guild, &b)).await;
    crate::layout::record_own(&st, guild, s.user_id, "Lockdown Fix issues", &t).await;
    out
}

/// Runs what [`chosen`] picks, for Fix issues and the Overview row's Fix. It holds the Channel
/// Setup draft lock, shared, from the check to the last write: a push pauses meanwhile, so neither
/// writes over the other.
async fn run_fixes(st: &AppState, s: &Sess, guild: i64, b: &FixPick) -> Res {
    let held = crate::channels::hold_shared(st, guild).await?;
    let r = fix_held(st, s, guild, b).await;
    crate::channels::release_pushes(held).await;
    r
}

async fn fix_held(st: &AppState, s: &Sess, guild: i64, b: &FixPick) -> Res {
    let fixes = chosen(&problems(st, guild).await?, b).ok_or(ApiError::Busy(
        "the check finds other issues than the page showed: check again and review them",
    ))?;
    // A role strip takes permissions away: a backup first, so Backups can put them back.
    let (_, config) = crate::store::current(&st.db, guild).await?;
    let l = crate::ops::live(st, guild, &config).await?;
    let backup = crate::ops::backup(st, guild, &l).await?;
    let mut done = 0;
    for f in &fixes {
        // It stays on the list of the next check.
        if let Fix::SetOverwrite(o) = f {
            if crate::channel_access::locked(st, o.channel).await {
                continue;
            }
        }
        let (path, body) = match *f {
            Fix::SetRolePerms { role, perms } => (
                format!("/guilds/{guild}/roles/{role}"),
                json!({"permissions": perms.to_string()}),
            ),
            Fix::SetOverwrite(o) => (
                format!("/channels/{}/permissions/{}", o.channel, o.role),
                json!({"type": u8::from(o.member), "allow": o.allow.to_string(), "deny": o.deny.to_string()}),
            ),
        };
        let method = if matches!(f, Fix::SetOverwrite(_)) {
            Method::PUT
        } else {
            Method::PATCH
        };
        if let Err(e) = st.discord.call(method, &path, Some(body)).await {
            // A stop part way is logged too: the changes made so far stay.
            let text = format!(
                "applied {done} of {} lockdown compatibility fix(es), then Discord refused one; {}",
                fixes.len(),
                crate::recovery::backup_named(backup)
            );
            audit(st, s, guild, text).await?;
            return Err(e.into());
        }
        done += 1;
    }
    audit(
        st,
        s,
        guild,
        format!(
            "applied {done} lockdown compatibility fix(es); {}",
            crate::recovery::backup_named(backup)
        ),
    )
    .await?;
    Ok(Json(json!({"ok": true, "fixed": done, "backup": backup})))
}

/// An Overview row's Fix: the line the row was drawn with (`shown`). The route already asked for a
/// Trusted Admin and 2FA.
pub(crate) async fn overview_fix(st: &AppState, s: &Sess, guild: i64, shown: &str) -> Res {
    let pick = FixPick {
        shown: shown
            .split(',')
            .filter(|x| !x.is_empty())
            .map(String::from)
            .collect(),
    };
    run_fixes(st, s, guild, &pick).await
}

async fn rules(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Viewer, false).await?;
    let raw = st
        .discord
        .call(
            Method::GET,
            &format!("/guilds/{guild}/auto-moderation/rules"),
            None,
        )
        .await?;
    let (_, config) = crate::store::current(&st.db, guild).await?;
    let mine: DiscordAutomodCfg =
        serde_json::from_value(config["discord_automod"].clone()).unwrap_or_default();
    let ok = approvals(
        &st.db,
        guild,
        raw.as_array().map_or(&[], Vec::as_slice),
        &mine,
    )
    .await?;
    let list: Vec<Value> = raw
        .as_array()
        .into_iter()
        .flatten()
        .zip(ok)
        // Brim's own keyword rule belongs to the Word blacklist ([`ours`]).
        .filter(|(r, _)| !r["name"].as_str().is_some_and(is_keyword_rule))
        .map(|(r, ok)| {
            let mut v = json!(RuleSpec::from_discord(r));
            v["id"] = r["id"].clone();
            v["approved"] = json!(ok);
            v["bot_actions"] = json!(r["id"]
                .as_str()
                .and_then(|id| mine.actions.get(id))
                .cloned()
                .unwrap_or_default());
            v["lock"] = json!(r["id"]
                .as_str()
                .and_then(|id| mine.locks.get(id))
                .cloned()
                .unwrap_or_default());
            if let Some(sc) = r["id"].as_str().and_then(|id| mine.scopes.get(id)) {
                v["raid_protection"] = json!(v["scope"] == "discord");
                v["scope"] = json!(sc.scope);
                v["scope_triggers"] = json!(sc.triggers);
                v["scope_duration_s"] = json!(sc.duration_s);
            }
            v
        })
        .collect();
    Ok(Json(json!(list)))
}

/// Per rule: whether the bot acts on its hits, as the bot decides it (`native::untrusted` and
/// `approved`). Before the guild's first-start approval (rule id 0 row) a rule not marked untrusted
/// and without an approval row counts as approved, because that approval takes it as it is.
/// A rule without Brim actions counts as approved too: the bot does nothing on its hits anyway.
async fn approvals(
    db: &sqlx::PgPool,
    guild: i64,
    raw: &[Value],
    mine: &DiscordAutomodCfg,
) -> Result<Vec<bool>, ApiError> {
    let saved: Vec<(i64, String)> = sqlx::query_as(
        "SELECT rule_id, fingerprint FROM automod_rule_approved WHERE guild_id = $1",
    )
    .bind(guild)
    .fetch_all(db)
    .await?;
    let bad: Vec<i64> = sqlx::query_scalar(
        "SELECT rule_id FROM automod_rule_untrusted WHERE guild_id = $1 AND NOT trusted",
    )
    .bind(guild)
    .fetch_all(db)
    .await?;
    let done = saved.iter().any(|(id, _)| *id == 0);
    Ok(raw
        .iter()
        .map(|r| {
            let id = r["id"]
                .as_str()
                .and_then(|i| i.parse::<i64>().ok())
                .unwrap_or(0);
            if r["id"]
                .as_str()
                .and_then(|i| mine.actions.get(i))
                .is_none_or(Vec::is_empty)
            {
                return true;
            }
            let fp = rule_fingerprint(r);
            // first_start inserts with ON CONFLICT DO NOTHING, so a stale row stays stale.
            let row = saved.iter().find(|(i, _)| *i == id);
            !bad.contains(&id) && row.map_or(!done, |(_, f)| *f == fp)
        })
        .collect())
}

/// Security check rows: one warning per Discord AutoMod rule with Brim actions that the bot
/// ignores until it is approved.
/// No rows when Discord cannot be reached, so paused rules are not shown then.
pub(crate) async fn paused_rule_checks(
    st: &AppState,
    guild: i64,
) -> Result<Vec<brim_antinuke::security::Check>, ApiError> {
    // The Overview never waits long on Discord (W9): the 30 s memo, and at most 2 s for a new
    // read. A slower read goes on and fills the memo for the next load.
    let d = st.discord.clone();
    let read = tokio::spawn(async move {
        d.memo_get(format!("/guilds/{guild}/auto-moderation/rules"))
            .await
    });
    let Ok(Ok(Ok(Some(raw)))) = tokio::time::timeout(std::time::Duration::from_secs(2), read).await
    else {
        return Ok(vec![]);
    };
    let raw = raw.as_array().cloned().unwrap_or_default();
    let (_, config) = crate::store::current(&st.db, guild).await?;
    let mine: DiscordAutomodCfg =
        serde_json::from_value(config["discord_automod"].clone()).unwrap_or_default();
    let ok = approvals(&st.db, guild, &raw, &mine).await?;
    Ok(raw
        .iter()
        .zip(ok)
        .filter(|(_, ok)| !ok)
        .map(|(r, _)| brim_antinuke::security::Check {
            id: format!("automod_paused_{}", r["id"].as_str().unwrap_or_default()),
            severity: brim_antinuke::security::Severity::Warn,
            title: "Discord AutoMod rule paused",
            detail: format!(
                "Someone without a permit changed the rule \"{}\" in Discord. Brim ignores its hits until it is approved on the Discord AutoMod page.",
                r["name"].as_str().unwrap_or_default()
            ),
            fix: None,
            steps: vec!["Open the Discord AutoMod page and press Review and approve on the rule.".into()],
        })
        .collect())
}

fn body(spec: &RuleSpec) -> Result<Value, ApiError> {
    rule_body(spec).map_err(|e| ApiError::BadRequest(e.to_string()))
}

async fn create_rule(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(spec): Json<RuleSpec>,
) -> Res {
    // A new rule that only blocks or alerts adds protection. One that punishes members (a Discord
    // timeout or a bot action such as ban or a lock) has the bar of any other AutoMod change.
    let punishes = !spec.bot_actions.is_empty() || spec.timeout_s > 0;
    let (min, step_up) = if punishes {
        crate::access::level_of_bar(brim_core::bars::Bar::ADMIN_2FA)
    } else {
        (Level::Editor, false)
    };
    require(&st, &s, guild, min, step_up).await?;
    if is_keyword_rule(&spec.name) {
        return Err(ApiError::BadRequest(OURS.into()));
    }
    let b = body(&spec)?;
    let made = st
        .discord
        .call(
            Method::POST,
            &format!("/guilds/{guild}/auto-moderation/rules"),
            Some(b),
        )
        .await?;
    let id = made["id"].as_str().unwrap_or_default();
    trust_rule(&st, guild, id).await?;
    approve_rule(&st.db, guild, &made, s.user_id).await?;
    let v = set_bot_actions(&st, &s, guild, id, &spec).await?;
    audit_version(
        &st,
        &s,
        guild,
        format!("created the Discord AutoMod rule `{}`", spec.name),
        v,
    )
    .await?;
    Ok(Json(json!({"ok": true})))
}

async fn set_bot_actions(
    st: &AppState,
    s: &Sess,
    guild: i64,
    rule: &str,
    spec: &RuleSpec,
) -> Result<Option<i32>, ApiError> {
    // Under the config lock: the Discord rule already exists, so a save in between must not 409 this away.
    let mut tx = st.db.begin().await?;
    let (version, mut config) = crate::store::locked(&mut tx, guild).await?;
    // Mention scopes live next to the bot actions; Discord's own scope is on the rule.
    let scope = (spec.trigger == "mention" && matches!(spec.scope.as_str(), "user" | "server"))
        .then(|| MentionScope {
            scope: spec.scope.clone(),
            triggers: spec.scope_triggers.clamp(1, 100),
            duration_s: spec.scope_duration_s.clamp(1, 3600),
        });
    let mut changed = false;
    for (key, value) in [
        (
            "actions",
            (!spec.bot_actions.is_empty()).then(|| json!(spec.bot_actions)),
        ),
        ("scopes", scope.map(|s| json!(s))),
        (
            "locks",
            (spec.bot_actions.contains(&BotAction::Lock)
                && matches!(
                    spec.lock.as_str(),
                    "channel" | "server" | "kick" | "ban" | "invites"
                ))
            .then(|| json!(spec.lock)),
        ),
    ] {
        let section = &mut config["discord_automod"];
        match value {
            Some(v) => {
                section[key][rule] = v;
                changed = true;
            }
            // `get_mut`, not indexing: indexing a missing key stores a null the bot cannot read.
            None => {
                changed |= section
                    .get_mut(key)
                    .and_then(Value::as_object_mut)
                    .and_then(|m| m.remove(rule))
                    .is_some()
            }
        }
    }
    let committed = if changed {
        Some(crate::store::commit(&mut tx, guild, version, &config, s.user_id).await?)
    } else {
        None
    };
    tx.commit().await?;
    Ok(committed)
}

/// Rule ids are snowflakes; anything else would let a caller reach other Discord endpoints.
/// Brim's own keyword rule has one owner: the bot's sync of the Word blacklist rewrites it from the
/// saved lists. So this page neither shows nor changes it, and no other rule may take its name.
const OURS: &str = "This is Brim's own word rule. Change it on the Word blacklist page.";

/// The rule as Discord has it now; refused when it is Brim's own keyword rule.
async fn not_ours(st: &AppState, guild: i64, rule: &str) -> Result<Value, ApiError> {
    let now = st
        .discord
        .call(Method::GET, &rule_path(guild, rule)?, None)
        .await?;
    if now["name"].as_str().is_some_and(is_keyword_rule) {
        return Err(ApiError::BadRequest(OURS.into()));
    }
    Ok(now)
}

fn rule_path(guild: i64, rule: &str) -> Result<String, ApiError> {
    if rule.is_empty() || !rule.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ApiError::BadRequest("bad rule id".into()));
    }
    Ok(format!("/guilds/{guild}/auto-moderation/rules/{rule}"))
}

/// A dashboard Editor set this rule, so the bot acts on it again. Discord records the edit as the
/// bot's, and the bot's own audit entries keep the earlier verdict (bot `native::on_rule_audit`).
async fn trust_rule(st: &AppState, guild: i64, rule: &str) -> Result<(), ApiError> {
    let Ok(rule) = rule.parse::<i64>() else {
        return Ok(());
    };
    sqlx::query(
        "INSERT INTO automod_rule_untrusted (guild_id, rule_id, audit_id, actor, trusted)
         VALUES ($1, $2, 0, 0, true)
         ON CONFLICT (guild_id, rule_id) DO UPDATE SET trusted = true, at = now()",
    )
    .bind(guild)
    .bind(rule)
    .execute(&st.db)
    .await?;
    Ok(())
}

async fn update_rule(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, rule)): Path<(i64, String)>,
    Json(spec): Json<RuleSpec>,
) -> Res {
    // A rule edit can make it weaker or turn it against members (`brim_core::bars`).
    let (min, step_up) = crate::access::level_of_bar(brim_core::bars::Bar::ADMIN_2FA);
    require(&st, &s, guild, min, step_up).await?;
    if is_keyword_rule(&spec.name) {
        return Err(ApiError::BadRequest(OURS.into()));
    }
    not_ours(&st, guild, &rule).await?;
    let b = body(&spec)?;
    let now = st
        .discord
        .call(Method::PATCH, &rule_path(guild, &rule)?, Some(b))
        .await?;
    trust_rule(&st, guild, &rule).await?;
    approve_rule(&st.db, guild, &now, s.user_id).await?;
    let v = set_bot_actions(&st, &s, guild, &rule, &spec).await?;
    audit_version(
        &st,
        &s,
        guild,
        format!("edited the Discord AutoMod rule `{}`", spec.name),
        v,
    )
    .await?;
    Ok(Json(json!({"ok": true})))
}

/// "Migrate words to Discord's AutoMod": turns "Use Discord AutoMod" on, so the bot's sync (run on
/// this save) creates or updates its one keyword rule. The local lists stay: thread and reaction
/// names still read them, and messages read only what the rule does not block.
async fn migrate_words(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Editor, false).await?;
    let (version, mut config) = crate::store::current(&st.db, guild).await?;
    let n = migrate_plan(&mut config["automod"]["filters"]["words"])?;
    let mut tx = st.db.begin().await?;
    let v = crate::store::commit(&mut tx, guild, version, &config, s.user_id).await?;
    tx.commit().await?;
    audit_version(
        &st,
        &s,
        guild,
        format!("migrated {n} word(s) to Discord AutoMod"),
        Some(v),
    )
    .await?;
    Ok(Json(json!({"ok": true, "migrated": n})))
}

/// Switches the words config `w` to the sync; the number of words it hands to Discord.
fn migrate_plan(w: &mut Value) -> Result<usize, ApiError> {
    if w["use_discord_automod"] == true {
        return Err(ApiError::BadRequest(
            "The words are already kept in Discord's AutoMod".into(),
        ));
    }
    let list =
        |k: &str| -> Vec<String> { serde_json::from_value(w[k].clone()).unwrap_or_default() };
    let flag = |k: &str| w[k] == true;
    let n = list("strict").len()
        + list("wildcard").len()
        + brim_automod::filters::premade_words(
            flag("premade_profane"),
            flag("premade_vulgar"),
            flag("premade_racist"),
        )
        .len();
    if n == 0 {
        return Err(ApiError::BadRequest("There are no words to migrate".into()));
    }
    w["use_discord_automod"] = json!(true);
    Ok(n)
}

#[derive(Deserialize)]
struct EnabledBody {
    enabled: bool,
}

async fn set_enabled(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, rule)): Path<(i64, String)>,
    Json(b): Json<EnabledBody>,
) -> Res {
    // Turning a rule on stays at Editor; turning it off is a protection off (`brim_core::bars`).
    if b.enabled {
        require(&st, &s, guild, Level::Editor, false).await?;
    } else {
        let (min, step_up) = crate::access::level_of_bar(brim_core::bars::Bar::ADMIN_2FA);
        require(&st, &s, guild, min, step_up).await?;
    }
    // Read first: a rule changed outside the dashboard is refused before the switch flips it, so
    // the page never shows a failure for a change that did land.
    let was = not_ours(&st, guild, &rule).await?;
    // The switch approves the rule only if nothing else changed since its approval: otherwise it
    // would approve a change made in Discord that nobody here reviewed.
    let stored: Option<String> = sqlx::query_scalar(
        "SELECT fingerprint FROM automod_rule_approved WHERE guild_id = $1 AND rule_id = $2",
    )
    .bind(guild)
    .bind(rule.parse::<i64>().unwrap_or(0))
    .fetch_optional(&st.db)
    .await?;
    let only_switched = [true, false].iter().any(|&on| {
        let mut v = was.clone();
        v["enabled"] = json!(on);
        stored.as_deref() == Some(rule_fingerprint(&v).as_str())
    });
    // A rule with no approval row yet keeps its state: the switch flips it, approves nothing.
    if stored.is_some() && !only_switched {
        return Err(ApiError::Busy(
            "This rule was changed outside the dashboard. Open it, review it and save it: until then Brim takes no action on its hits.",
        ));
    }
    let now = st
        .discord
        .call(
            Method::PATCH,
            &rule_path(guild, &rule)?,
            Some(json!({"enabled": b.enabled})),
        )
        .await?;
    if only_switched {
        // Discord's answer must be the rule that was read, with only the switch changed: an edit
        // made in Discord between the read and the switch is not approved.
        let rest = |v: &Value| {
            let mut v = v.clone();
            v["enabled"] = json!(true);
            rule_fingerprint(&v)
        };
        if rest(&now) != rest(&was) {
            return Err(ApiError::Busy(
                "The switch is set, but the rule was changed outside the dashboard at the same time. Open it, review it and save it: until then Brim takes no action on its hits.",
            ));
        }
        approve_rule(&st.db, guild, &now, s.user_id).await?;
        trust_rule(&st, guild, &rule).await?;
    }
    audit(
        &st,
        &s,
        guild,
        format!(
            "{} a Discord AutoMod rule",
            if b.enabled {
                "activated"
            } else {
                "deactivated"
            }
        ),
    )
    .await?;
    Ok(Json(json!({"ok": true})))
}

async fn delete_rule(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, rule)): Path<(i64, String)>,
) -> Res {
    // Brim makes the delete, so anti-nuke never counts it: Trusted Admin with 2FA.
    let (min, step_up) = crate::access::level_of_bar(brim_core::bars::Bar::ADMIN_2FA);
    require(&st, &s, guild, min, step_up).await?;
    not_ours(&st, guild, &rule).await?;
    st.discord
        .call(Method::DELETE, &rule_path(guild, &rule)?, None)
        .await?;
    let v = set_bot_actions(&st, &s, guild, &rule, &RuleSpec::default()).await?;
    audit_version(&st, &s, guild, "deleted a Discord AutoMod rule".into(), v).await?;
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The state against a mock Discord at `api`, and the session of `owner`.
    fn editor_state(db: &sqlx::PgPool, api: String, g: i64, owner: i64) -> (AppState, Sess) {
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
            user_id: owner,
            username: "t".into(),
            access_token: String::new(),
            stepped_up: true,
            step_up_guild: Some(g),
            csrf: String::new(),
        };
        (st, s)
    }

    /// A lockdown Fix waits for the Channel Setup lock, as every Fix that writes overwrites does.
    #[tokio::test]
    async fn a_fix_waits_for_the_channel_setup_lock() {
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(9_966_000_000).await else {
            return;
        };
        let held = crate::channels::hold_pushes(&st, g).await.unwrap();
        let said = format!("{:?}", overview_fix(&st, &s, g, "x").await);
        assert!(said.contains("another Channel Setup change"), "{said}");
        crate::channels::release_pushes(held).await;
    }

    #[test]
    fn the_rest_of_an_unlock_shows_no_join_lock() {
        let row = |tries| {
            let snap = Snapshot {
                kind: Some(LockKind::All),
                tries,
                ..Default::default()
            };
            lock_row(&snap, Default::default(), None, &Value::Null, false)
        };
        let (on, left) = (row(0), row(1));
        assert_eq!((&on["join"], &left["join"]), (&json!("Ban"), &Value::Null));
        assert_eq!((&on["left"], &left["left"]), (&json!(false), &json!(true)));
        assert_eq!(left["parts"], json!(["server", "role", "ban"]));
    }

    /// Discord ends an invite pause after 24 hours, and staff can end it: the lock then says nothing.
    #[test]
    fn a_lock_shows_the_invite_pause_only_while_it_lasts() {
        let now = chrono::Utc::now();
        let at = |hours| {
            let end = (now + chrono::Duration::hours(hours)).to_rfc3339();
            json!({"incidents_data": {"invites_disabled_until": end}})
        };
        let ended = json!({ "incidents_data": null });
        assert!(invites_paused(&at(1), now));
        assert!(!invites_paused(&at(-1), now) && !invites_paused(&ended, now));
        let snap = Snapshot {
            kind: Some(LockKind::Join(JoinLock::Kick)),
            invites_paused: true,
            ..Default::default()
        };
        for paused in [true, false] {
            let row = lock_row(&snap, now, None, &Value::Null, paused);
            assert_eq!(row["invites_paused"], paused);
        }
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres. Each lock shows its own end, one
    /// channel's lock is on the page by name, and Unlock takes one channel.
    #[tokio::test]
    async fn the_page_shows_and_lifts_the_lock_of_one_channel() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_907_000_000 + std::process::id() as i64;
        let owner = g + 1;
        let mock = Router::new()
            .route(
                "/guilds/{g}",
                get(move || async move { Json(json!({"owner_id": owner.to_string()})) }),
            )
            .route(
                "/guilds/{g}/channels",
                get(|| async { Json(json!([{"id": "5", "name": "rules", "type": 0}])) }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, mock).await });
        let (st, s) = editor_state(&db, api, g, owner);
        let clean = || async {
            for q in [
                "delete from lock_snapshots where guild_id = $1",
                "delete from scheduled_jobs where guild_id = $1",
            ] {
                sqlx::query(q).bind(g).execute(&db).await.unwrap();
            }
        };
        clean().await;
        let kinds = [LockKind::Channel(5), LockKind::Channel(6), LockKind::Server];
        for (kind, tries) in kinds.into_iter().zip([0, 0, 1]) {
            let kind = Some(kind);
            let snap = Snapshot {
                kind,
                tries,
                ..Default::default()
            };
            brim_automod::store::save_lock(&db, g as u64, &snap)
                .await
                .unwrap();
        }
        let at = now() + 600;
        for (job, after) in [
            (json!({"lock": LockKind::Channel(5)}), 0),
            (json!({"lock": LockKind::Channel(6), "gone": true}), -300),
            (json!({"lock": LockKind::Server, "left": true}), -400),
        ] {
            jobs::enqueue(&db, g, "unlock", job, at + after)
                .await
                .unwrap();
        }
        let page = status(State(st.clone()), s.clone(), Path(g)).await;
        let locks = page.unwrap_or_else(|_| panic!("no page")).0["locks"].clone();
        let row = |n: usize| {
            let r = &locks[n];
            (r["name"].clone(), r["left"].clone(), r["until"].is_null())
        };
        assert_eq!(row(0), (json!("#rules"), json!(false), false));
        assert_eq!(row(1), (json!("A deleted channel"), json!(false), true));
        assert_eq!(row(2), (Value::Null, json!(true), true));
        let lift = |channel: Option<&str>| {
            let kind = Some("channel".into());
            let body = UnlockBody {
                kind,
                channel: channel.map(String::from),
            };
            unlock(State(st.clone()), s.clone(), Path(g), Some(Json(body)))
        };
        assert!(lift(None).await.is_err());
        assert!(lift(Some("5")).await.is_ok());
        let queued: Vec<Value> = sqlx::query_scalar(
            "select payload from scheduled_jobs where guild_id = $1
               and payload->'lock' = '{\"Channel\": 5}' order by id",
        )
        .bind(g)
        .fetch_all(&db)
        .await
        .unwrap();
        // The timer stays until the bot has lifted the lock.
        assert_eq!(queued.len(), 2, "{queued:?}");
        assert_eq!(queued[1]["by"], json!(owner));
        clean().await;
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres. Bot actions are saved after the
    /// Discord rule exists, so saves running at the same time must all land, none refused with 409.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn bot_actions_of_parallel_rules_all_land() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_860_000_000 + std::process::id() as i64;
        let st = AppState {
            db: db.clone(),
            discord: crate::discord::Discord {
                http: reqwest::Client::new(),
                client_id: String::new(),
                client_secret: String::new(),
                bot_token: String::new(),
                redirect_uri: String::new(),
                api: String::new(),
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
            user_id: 7,
            username: "t".into(),
            access_token: String::new(),
            stepped_up: true,
            step_up_guild: Some(g),
            csrf: String::new(),
        };
        let mut runs = tokio::task::JoinSet::new();
        for rule in 1..=8 {
            let (st, s) = (st.clone(), s.clone());
            runs.spawn(async move {
                let spec = RuleSpec {
                    bot_actions: vec![BotAction::Warn],
                    ..Default::default()
                };
                set_bot_actions(&st, &s, g, &rule.to_string(), &spec).await
            });
        }
        for r in runs.join_all().await {
            r.unwrap();
        }
        let (v, c) = crate::store::current(&db, g).await.unwrap();
        assert_eq!(v, 8);
        assert_eq!(
            c["discord_automod"]["actions"].as_object().unwrap().len(),
            8
        );
        // A rule without a mention scope or lock never stores `null` for those maps.
        for k in ["scopes", "locks"] {
            let saved = c["discord_automod"].get(k);
            assert!(saved.is_none_or(|v| !v.is_null()), "{k} saved as null");
        }
        sqlx::query("delete from guild_config where guild_id = $1")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres. An Editor's create and edit
    /// approve the rule as Discord returns it, so the bot acts on that state.
    #[tokio::test]
    async fn editor_saves_approve_the_rule_discord_returns() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_906_000_000 + std::process::id() as i64;
        let owner = g + 1;
        let rule = |words: Value| {
            json!({"id": "55", "guild_id": g.to_string(), "name": "r", "event_type": 1,
                   "trigger_type": 1, "trigger_metadata": {"keyword_filter": words},
                   "actions": [{"type": 1}], "enabled": true, "exempt_roles": [], "exempt_channels": []})
        };
        let (made, edited) = (rule(json!(["a"])), rule(json!(["b"])));
        let (m, e, r) = (made.clone(), edited.clone(), edited.clone());
        let mock = Router::new()
            .route(
                "/guilds/{g}",
                get(move || async move { Json(json!({"owner_id": owner.to_string()})) }),
            )
            .route(
                "/guilds/{g}/auto-moderation/rules",
                post(move || async move { Json(m) }),
            )
            .route(
                "/guilds/{g}/auto-moderation/rules/{r}",
                get(move || async move { Json(r) }).patch(move || async move { Json(e) }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, mock).await });
        let (st, s) = editor_state(&db, api, g, owner);
        let approved = || async {
            sqlx::query_as::<_, (String, i64)>(
                "SELECT fingerprint, approved_by FROM automod_rule_approved
                 WHERE guild_id = $1 AND rule_id = 55",
            )
            .bind(g)
            .fetch_one(&db)
            .await
            .unwrap()
        };
        let spec = || RuleSpec {
            name: "r".into(),
            trigger: "keyword".into(),
            keywords: vec!["a".into()],
            block_message: true,
            ..Default::default()
        };
        let _ = create_rule(State(st.clone()), s.clone(), Path(g), Json(spec()))
            .await
            .unwrap();
        let fp = brim_automod::discord_api::rule_fingerprint;
        assert_eq!(approved().await, (fp(&made), owner));
        let _ = update_rule(
            State(st.clone()),
            s.clone(),
            Path((g, "55".into())),
            Json(spec()),
        )
        .await
        .unwrap();
        assert_eq!(approved().await, (fp(&edited), owner));
        // The switch approves only when nothing else changed: Discord returns `edited`.
        let switch = |on| Json(EnabledBody { enabled: on });
        let path = || Path((g, "55".into()));
        let _ = set_enabled(State(st.clone()), s.clone(), path(), switch(false))
            .await
            .unwrap();
        assert_eq!(approved().await, (fp(&edited), owner));
        approve_rule(&db, g, &made, 1).await.unwrap();
        let r = set_enabled(State(st.clone()), s.clone(), path(), switch(false)).await;
        assert!(matches!(r, Err(ApiError::Busy(_))), "changed outside");
        assert_eq!(approved().await, (fp(&made), 1), "not approved");
        for t in [
            "automod_rule_approved",
            "automod_rule_untrusted",
            "guild_config",
        ] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "DELETE FROM {t} WHERE guild_id = $1"
            )))
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        }
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres. A row of the list, saved as it
    /// is, sends Discord the rule it came from: regex patterns, and mention raid protection behind
    /// a Brim mention scope.
    #[tokio::test]
    async fn a_listed_rule_saved_unchanged_keeps_what_the_page_does_not_show() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_909_000_000 + std::process::id() as i64;
        let owner = g + 1;
        let held = json!([
            {"id": "55", "name": "words", "trigger_type": 1, "actions": [{"type": 1}],
             "trigger_metadata": {"keyword_filter": [], "regex_patterns": ["b[a4]d"]}},
            {"id": "56", "name": "pings", "trigger_type": 5, "actions": [{"type": 1}],
             "trigger_metadata": {"mention_total_limit": 5, "mention_raid_protection_enabled": true}},
        ]);
        let list = held.clone();
        let mock = Router::new()
            .route(
                "/guilds/{g}",
                get(move || async move { Json(json!({"owner_id": owner.to_string()})) }),
            )
            .route(
                "/guilds/{g}/auto-moderation/rules",
                get(move || async move { Json(list) }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, mock).await });
        let (st, s) = editor_state(&db, api, g, owner);
        let mut tx = db.begin().await.unwrap();
        let cfg = json!({"discord_automod": {"scopes": {"56":
            {"scope": "user", "triggers": 3, "duration_s": 10}}}});
        crate::store::commit(&mut tx, g, 0, &cfg, owner)
            .await
            .unwrap();
        tx.commit().await.unwrap();
        let Json(rows) = rules(State(st), s, Path(g)).await.unwrap();
        for (row, was) in rows
            .as_array()
            .unwrap()
            .iter()
            .zip(held.as_array().unwrap())
        {
            let spec: RuleSpec = serde_json::from_value(row.clone()).unwrap();
            let sent = rule_body(&spec).unwrap();
            for key in ["regex_patterns", "mention_raid_protection_enabled"] {
                let was = &was["trigger_metadata"][key];
                assert!(
                    was.is_null() || sent["trigger_metadata"][key] == *was,
                    "{key}: {sent}"
                );
            }
        }
        sqlx::query("DELETE FROM guild_config WHERE guild_id = $1")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres. A rule counts as approved like the
    /// bot decides it: untrusted never, else its row's fingerprint, else (no row, guild not done) yes.
    #[tokio::test]
    async fn approved_follows_the_bot() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 9_907_000_000 + std::process::id() as i64;
        let rule = |id: &str, w: &str| {
            json!({"id": id, "name": "r", "event_type": 1, "trigger_type": 1,
                   "trigger_metadata": {"keyword_filter": [w]}, "actions": [{"type": 1}], "enabled": true})
        };
        let (same, changed, bad) = (rule("61", "a"), rule("62", "b"), rule("63", "c"));
        approve_rule(&db, g, &same, 1).await.unwrap();
        approve_rule(&db, g, &rule("62", "old"), 1).await.unwrap();
        sqlx::query(
            "INSERT INTO automod_rule_untrusted (guild_id, rule_id, audit_id, actor, trusted)
             VALUES ($1, 63, 1, 5, false)",
        )
        .bind(g)
        .execute(&db)
        .await
        .unwrap();
        let all = [same, changed, bad, rule("64", "d"), rule("65", "e")];
        // Rule 65 has no Brim actions, so it is never shown as paused.
        let mut mine = DiscordAutomodCfg::default();
        for id in ["61", "62", "63", "64"] {
            mine.actions.insert(id.into(), vec![BotAction::Warn]);
        }
        assert_eq!(
            approvals(&db, g, &all, &mine).await.unwrap(),
            [true, false, false, true, true],
            "not done"
        );
        sqlx::query(
            "INSERT INTO automod_rule_approved (guild_id, rule_id, fingerprint, approved_by)
             VALUES ($1, 0, '', 0)",
        )
        .bind(g)
        .execute(&db)
        .await
        .unwrap();
        assert_eq!(
            approvals(&db, g, &all, &mine).await.unwrap(),
            [true, false, false, false, true],
            "done"
        );
        for t in ["automod_rule_approved", "automod_rule_untrusted"] {
            sqlx::query(sqlx::AssertSqlSafe(format!(
                "DELETE FROM {t} WHERE guild_id = $1"
            )))
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        }
    }

    /// Migrating only turns the sync on and keeps the local lists (thread and reaction names read
    /// them); the sync makes the one rule. A second migrate is refused.
    #[test]
    fn migrate_keeps_the_local_lists() {
        let mut w = json!({"strict": ["darn"], "wildcard": ["heck"], "premade_vulgar": false});
        assert_eq!(migrate_plan(&mut w).unwrap(), 2);
        assert_eq!(w["strict"], json!(["darn"]));
        assert_eq!(w["wildcard"], json!(["heck"]));
        assert_eq!(w["use_discord_automod"], true);
        assert!(migrate_plan(&mut w).is_err());
        assert!(migrate_plan(&mut json!({})).is_err(), "no words");
    }

    #[test]
    fn rule_ids_must_be_snowflakes() {
        assert!(rule_path(1, "123").is_ok());
        assert!(rule_path(1, "../roles/1").is_err());
        assert!(rule_path(1, "").is_err());
    }

    #[test]
    fn apply_fix_runs_only_the_lines_the_page_showed() {
        let p = |id: &str, n| Problem {
            id: id.into(),
            title: String::new(),
            text: String::new(),
            fixes: vec![Fix::SetRolePerms { role: 1, perms: 0 }; n],
            own: false,
            does: String::new(),
            done: String::new(),
        };
        // "a" is one channel's line for two main roles: both fixes run. "r" only reports.
        let list = [p("a", 2), p("b", 1), p("r", 0)];
        let pick = |shown: &[&str]| FixPick {
            shown: shown.iter().map(|s| s.to_string()).collect(),
        };
        assert_eq!(
            super::chosen(&list, &pick(&["b", "a"])).map(|f| f.len()),
            Some(3)
        );
        // One Overview row runs its own line only.
        assert_eq!(
            super::chosen(&list, &pick(&["a"])).map(|f| f.len()),
            Some(2)
        );
        // A line that is gone, or has no fix now, refuses the whole press.
        assert!(super::chosen(&list, &pick(&["a", "gone"])).is_none());
        assert!(super::chosen(&list, &pick(&["r"])).is_none());
        assert!(super::chosen(&list, &pick(&[])).is_none());
    }

    /// A temporary voice channel lets its owner and invited members in on purpose: not a line,
    /// while more than that is.
    #[test]
    fn temp_voice_member_is_checked_against_its_layout() {
        let c = json!({"lockdown": {"voice": true}});
        let ids = |allow: u64, voice: &[u64]| {
            let ch = json!([{"id": "9", "name": "vc", "type": 2,
                "permission_overwrites": [{"id": "7", "type": 1, "allow": allow.to_string(), "deny": "0"}]}]);
            problems_of(1, &c, &[], &[], &ch, 10, "2", voice)
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>()
        };
        assert!(ids(TEMP_VOICE_IN, &[9]).is_empty());
        assert_eq!(ids(TEMP_VOICE_IN, &[]), ["overwrite_9_1_7"]);
        assert_eq!(ids(TEMP_VOICE_IN | (1 << 11), &[9]), ["overwrite_9_1_7"]);
        // The Fix takes only the extra: the member keeps View Channel and Connect.
        let ch = json!([{"id": "9", "name": "vc", "type": 2, "permission_overwrites": [
            {"id": "7", "type": 1, "allow": (TEMP_VOICE_IN | (1 << 11)).to_string(), "deny": "0"}]}]);
        let fixes: Vec<Fix> = problems_of(1, &c, &[], &[], &ch, 10, "2", &[9])
            .into_iter()
            .flat_map(|p| p.fixes)
            .collect();
        assert!(
            matches!(fixes[..], [Fix::SetOverwrite(o)] if o.allow == TEMP_VOICE_IN && o.member)
        );
    }

    #[test]
    fn golden_channel_is_checked_against_its_layout() {
        use crate::channel_access::CATCH_ALLOW;
        let c =
            json!({"lockdown": {"main_roles": ["5"]}, "catch": {"enabled": true, "channel": "9"}});
        // The main role has View Channel and Send Messages, so a lock has them to take.
        let roles = [1, 5].map(|id| RoleInfo {
            id,
            perms: if id == 5 { 3 << 10 } else { 0 },
            position: 1,
            managed: false,
        });
        let ids = |allow: u64| {
            let ch = json!([{"id": "9", "name": "caught", "type": 0, "permission_overwrites": [
                {"id": "5", "type": 0, "allow": allow.to_string(), "deny": "0"}]}]);
            problems_of(1, &c, &[], &roles, &ch, 10, "2", &[])
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>()
        };
        // Brim's layout: nothing to report.
        assert!(ids(CATCH_ALLOW).is_empty());
        // Send was taken away: the golden channel catches nobody.
        assert_eq!(ids(CATCH_ALLOW & !(1 << 11)), ["intended_9_5"]);
        // More than the layout: the extra is a way around a lock.
        assert_eq!(ids(CATCH_ALLOW | (1 << 17)), ["overwrite_9_0_5"]);
        // With no main role, setup lets @everyone write there: that is how it catches.
        let every = |main: Value, allow: u64| {
            let c = json!({"lockdown": {"main_roles": main}, "catch": {"enabled": true, "channel": "9"}});
            let ch = json!([{"id": "9", "name": "caught", "type": 0, "permission_overwrites": [
                {"id": "1", "type": 0, "allow": allow.to_string(), "deny": "0"}]}]);
            let l = problems_of(1, &c, &[], &roles, &ch, 10, "2", &[]);
            l.iter()
                .any(|p| p.id.starts_with("overwrite_9_0_1"))
                .then(|| l.into_iter().flat_map(|p| p.fixes).collect::<Vec<_>>())
        };
        assert!(every(json!([]), CATCH_ALLOW).is_none());
        assert!(every(json!(["77"]), CATCH_ALLOW).is_none(), "deleted");
        assert!(every(json!(["5"]), CATCH_ALLOW).is_some());
        let fixes = every(json!([]), CATCH_ALLOW | (1 << 17)).unwrap();
        let kept = |f: &Fix| matches!(f, Fix::SetOverwrite(o) if o.allow == CATCH_ALLOW);
        assert!(fixes.iter().any(kept), "{fixes:?}");
        // The Moderation switch does not stop the golden channel, so its layout still holds.
        let with = |modules: Value| {
            let mut c = c.clone();
            c["modules"] = modules;
            let ch = json!([{"id": "9", "name": "caught", "type": 0, "permission_overwrites": [
                {"id": "5", "type": 0, "allow": CATCH_ALLOW.to_string(), "deny": "0"}]}]);
            problems_of(1, &c, &[], &roles, &ch, 10, "2", &[])
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>()
        };
        assert!(with(json!({"moderation": false})).is_empty());
        // The golden channel stopped by the Protection switch: its access is a way around a lock.
        assert_eq!(with(json!({"protection": false})), ["overwrite_9_0_5"]);
    }

    #[test]
    fn ticket_member_is_checked_against_the_ticket_layout() {
        let c = json!({"tickets": {"category": "8"}});
        let ids = |allow: u64| {
            let ch = json!([{"id": "9", "name": "ticket-1", "type": 0, "parent_id": "8",
                "permission_overwrites": [{"id": "7", "type": 1, "allow": allow.to_string(), "deny": "0"}]}]);
            problems_of(1, &c, &[], &[], &ch, 10, "2", &[])
                .into_iter()
                .map(|p| p.id)
                .collect::<Vec<_>>()
        };
        // The member may write in their own ticket, as Brim set it up.
        assert!(ids(TICKET_ACCESS).is_empty());
        // More than the ticket layout gives is listed.
        assert_eq!(ids(TICKET_ACCESS | (1 << 17)), ["overwrite_9_1_7"]);
    }
}
