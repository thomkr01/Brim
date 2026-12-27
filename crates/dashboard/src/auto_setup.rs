//! Auto Setup as a background run: one run per server at a time (a row in `auto_setup_runs`,
//! migrations 4235 and 4330). The server is read once and the whole setup is planned on that picture
//! (`plan.rs`), so what cannot work is said before the first change; then only the difference is
//! sent, and the settings are saved once. The plan and each made id stay in the row until the end,
//! so a run cut by a restart goes on by itself ([`go_on`]). The page asks the state every second.
//! The roles and channels each run made are kept, so a later run changes only what Brim made
//! (owner decision 2026-12-09, question 10).
use crate::{
    access::{self, Level},
    api::{self, Res},
    auth::Sess,
    channel_access,
    discord::{Halted, Pace},
    plan::{self, Changes, End, Maker, Picture, Progress, What},
    sections::{self, own, Setup, Staff},
    store, way_in, ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use brim_antinuke::{reach::perms_in, RoleImg};
use brim_automod::lockdown::VIEW_CHANNEL;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, HashSet},
    sync::{
        atomic::{AtomicBool, Ordering::SeqCst},
        Arc,
    },
    time::{Duration, Instant},
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/guilds/{guild}/wizard/auto-setup",
            get(state).post(start),
        )
        .route("/api/guilds/{guild}/wizard/auto-setup/check", post(check))
        .route("/api/guilds/{guild}/wizard/auto-setup/stop", post(stop))
}

/// The steps in the order they run; the page lists these names.
pub const STEPS: [&str; 7] = [
    "Roles",
    "Logs",
    "Staff channels",
    "Information",
    "Verification channel",
    "Quarantine",
    "Member-only channels",
];
/// Parts of a run with no line of their own: the page sees them only in `left`.
const MORE: [&str; 3] = ["Discord's own settings", "Tickets", "Temporary voice"];
const DISCORD: usize = 7;
const TICKETS: usize = 8;
const VOICE: usize = 9;
/// The step that hides the channels and takes the permissions of @everyone.
const MEMBERS: usize = 6;

fn step_name(i: usize) -> &'static str {
    match i.checked_sub(STEPS.len()) {
        None => STEPS[i],
        Some(m) => MORE[m.min(2)],
    }
}

/// A run that has not moved for this long was cut off: the dashboard goes on with it.
const CUT: &str = "60 seconds";
/// Nobody went on with it for this long: a new run may start.
const STALE: &str = "2 minutes";
/// Whether a setup of the server goes on, as the setup page shows it: not one that was cut off.
pub(crate) async fn goes(db: &sqlx::PgPool, guild: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM auto_setup_runs WHERE guild_id = $1
             AND state IN ('running', 'waiting') AND updated_at >= now() - $2::interval)",
    )
    .bind(guild)
    .bind(STALE)
    .fetch_one(db)
    .await
}
/// A run cut off longer ago than this is only ended: the server is another one by now.
const OLD: &str = "24 hours";
/// How long a run that goes on waits for Brim to end a protection.
const WAIT_MAX: Duration = Duration::from_secs(30 * 60);
/// Runs at the same time: each holds a database connection for its locks.
static SEATS: std::sync::LazyLock<Arc<Semaphore>> =
    std::sync::LazyLock::new(|| Arc::new(Semaphore::new(if cfg!(test) { 64 } else { 4 })));

const STOPPED: &str = "Stopped. What was made so far stays and is saved.";
const PROTECTS: &str = "Brim began protecting the server, so the setup stopped. What it made stays and is saved. Run it again when that is over.";

/// The roles and channels Auto Setup made in this server, over every run, and in the run now
/// going on. Only these does a run recolour, hoist, re-order or move.
#[derive(Default)]
pub(crate) struct Made {
    pub roles: HashSet<String>,
    pub channels: HashSet<String>,
    /// The channels Brim made or opened for a main role, with that role and what it is denied there:
    /// without the role nothing says any more that they are for members.
    pub open: BTreeMap<u64, (u64, u64)>,
}

/// An entry of [`Made::open`] as it is stored: `role:denied`, and before it only `role`.
fn open_entry((role, deny): (u64, u64)) -> String {
    format!("{role}:{deny}")
}

/// Notes in [`Made::open`] what the Overview's Fix opened.
pub(crate) async fn opened(
    db: &sqlx::PgPool,
    guild: i64,
    user: i64,
    open: &BTreeMap<u64, (u64, u64)>,
) -> sqlx::Result<()> {
    let open: BTreeMap<u64, String> = open.iter().map(|(c, o)| (*c, open_entry(*o))).collect();
    sqlx::query(
        "INSERT INTO auto_setup_runs AS a (guild_id, state, started_by, made)
         VALUES ($1, 'none', $2, jsonb_build_object('open', $3))
         ON CONFLICT (guild_id) DO UPDATE SET
             made = a.made || jsonb_build_object('open', coalesce(a.made->'open', '{}') || $3)",
    )
    .bind(guild)
    .bind(user)
    .bind(json!(open))
    .execute(db)
    .await?;
    Ok(())
}

pub(crate) async fn made(db: &sqlx::PgPool, guild: i64) -> sqlx::Result<Made> {
    let v: Option<Value> =
        sqlx::query_scalar("SELECT made FROM auto_setup_runs WHERE guild_id = $1")
            .bind(guild)
            .fetch_optional(db)
            .await?;
    let v = v.unwrap_or_default();
    let ids = |k: &str| -> HashSet<String> {
        v[k].as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| x.as_str().map(String::from))
            .collect()
    };
    let now = crate::discord::touched_now();
    let mut m = Made {
        roles: ids("roles"),
        channels: ids("channels"),
        open: v["open"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(c, o)| {
                let o = o.as_str()?;
                let (role, deny) = o.split_once(':').unwrap_or((o, "0"));
                Some((c.parse().ok()?, (role.parse().ok()?, deny.parse().ok()?)))
            })
            .collect(),
    };
    m.roles.extend(now.made_roles.iter().map(u64::to_string));
    m.channels
        .extend(now.made_channels.iter().map(u64::to_string));
    Ok(m)
}

type Row = (
    String,
    i32,
    Value,
    Option<String>,
    bool,
    Option<i64>,
    Option<Value>,
    Option<Value>,
    Option<bool>,
    Option<String>,
);

async fn state(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    let row: Option<Row> = sqlx::query_as(
        "SELECT CASE WHEN state IN ('running', 'waiting') AND updated_at < now() - $2::interval
                     THEN 'cut' ELSE state END, step, steps, note, stop,
                extract(epoch FROM wait_until)::bigint, works, todo,
                coalesce((progress->>'asked')::bigint, 0) > 0 AND jsonb_typeof(progress->'here') = 'null',
                extract(epoch FROM began)::text
           FROM auto_setup_runs WHERE guild_id = $1",
    )
    .bind(guild)
    .bind(STALE)
    .fetch_optional(&st.db)
    .await?;
    let (state, step, steps, note, stop, wait, works, todo, gives, began) = row.unwrap_or((
        "none".into(),
        0,
        json!([]),
        None,
        false,
        None,
        None,
        None,
        None,
        None,
    ));
    // The run waits for the bot, which gives the members here their role.
    let giving = match gives {
        Some(true) => {
            let now = brim_core::verify_pass::read(&st.db, guild, &[], 0).await?;
            json!({"done": now.done, "total": now.total})
        }
        _ => Value::Null,
    };
    Ok(Json(json!({
        "names": STEPS, "state": state, "step": step, "steps": steps, "note": note,
        "stopping": stop, "wait_until": wait, "giving": giving,
        // Names the run: a restart goes on with the same one.
        "began": began,
        "on": works.unwrap_or(json!([])), "left": todo.unwrap_or(json!([])),
    })))
}

async fn stop(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    sqlx::query(
        "UPDATE auto_setup_runs SET stop = true WHERE guild_id = $1 AND state IN ('running', 'waiting')",
    )
    .bind(guild)
    .execute(&st.db)
    .await?;
    Ok(Json(json!({"ok": true})))
}

/// What stops the setup `b` on this server, before anyone starts it: planned on one read of the
/// server, with the same choices the start gets, so a choice that stops it is said here too. From
/// the same read: Discord's own settings that are weaker than Brim's now.
/// Nothing is sent or saved, so settings that ask for 2FA are planned without it.
async fn check(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Setup>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    let first = Picture::read(&st, guild).await?;
    let weaker = sections::weaker_in(&first.info);
    let s = Sess {
        stepped_up: true,
        step_up_guild: Some(guild),
        ..s
    };
    let (_, config) = store::current(&st.db, guild).await?;
    let p = design(&st, &s, guild, &b, first, config).await?;
    let weaker: Vec<&String> = weaker.keys().collect();
    Ok(Json(
        json!({"blocks": p.blocks, "says": p.says, "weaker": weaker}),
    ))
}

/// Starts a run. Before its first change it answers what stops it (`blocks`), or how many channels
/// stand outside a category (`ask_loose`, question 10: "ask before moving your loose channels").
async fn start(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Setup>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, true).await?;
    crate::discord_edit::not_on(&st, guild).await?;
    sections::not_protecting(&st, guild).await?;
    let (cur, config) = store::current(&st.db, guild).await?;
    if cur != b.expected_version {
        return Err(ApiError::Conflict(cur));
    }
    if b.member_name
        .as_deref()
        .is_some_and(|n| n.trim().chars().count() > 100)
    {
        return Err(ApiError::BadRequest(
            "the Member role name is longer than 100 characters".into(),
        ));
    }
    const GOES: ApiError = ApiError::Busy("Auto Setup is already running");
    if goes(&st.db, guild).await? {
        return Err(GOES);
    }
    let seat = SEATS.clone().try_acquire_owned().map_err(|_| {
        ApiError::Busy("Brim sets up other servers right now. Try again in a minute.")
    })?;
    let held = sections::run_locks(&st, guild, Some(cur)).await?;
    let planned = async {
        let first = Picture::read(&st, guild).await?;
        let p = design(&st, &s, guild, &b, first.clone(), config).await?;
        Ok::<_, ApiError>((first, p))
    }
    .await;
    let (first, plan) = match planned {
        Ok((first, p)) => {
            let answer = match (p.blocked(b.skip_above), p.loose) {
                (true, _) => Some(json!({"blocks": p.blocks})),
                (_, n) if n > 0 && b.move_loose.is_none() => Some(json!({"ask_loose": n})),
                _ => None,
            };
            if let Some(a) = answer {
                held.done().await;
                return Ok(Json(a));
            }
            (Some(first), Some(p))
        }
        // Discord is slow now: the run itself waits as long as it takes and plans then.
        Err(e) if passing(&e) => (None, None),
        Err(e) => {
            held.done().await;
            return Err(e);
        }
    };
    // The one lock: a second press or tab starts no second run.
    let run: i64 = rand::random();
    let claimed: Result<Option<String>, _> = sqlx::query_scalar(
        "INSERT INTO auto_setup_runs (guild_id, run, state, started_by, choices, plan, progress, began, updated_at)
         VALUES ($1, $4, 'running', $2, $5, $6, '{}', now(), now())
         ON CONFLICT (guild_id) DO UPDATE SET run = $4, state = 'running', step = 0, steps = '[]', note = NULL,
             stop = false, started_by = $2, choices = $5, plan = $6, progress = '{}', began = now(),
             wait_until = NULL, works = NULL, todo = NULL, updated_at = now()
         WHERE auto_setup_runs.state NOT IN ('running', 'waiting')
            OR auto_setup_runs.updated_at < now() - $3::interval
         RETURNING extract(epoch FROM began)::text",
    )
    .bind(guild)
    .bind(s.user_id)
    .bind(STALE)
    .bind(run)
    .bind(json!(b))
    .bind(plan.as_ref().map(|p| json!(p)))
    .fetch_optional(&st.db)
    .await;
    let began = match claimed {
        Ok(Some(b)) => b,
        Ok(None) => {
            held.done().await;
            return Err(GOES);
        }
        Err(e) => {
            held.done().await;
            return Err(e.into());
        }
    };
    let job = Job {
        b,
        first,
        plan,
        p: Progress::default(),
        held: Some(held),
        cut: false,
        old: false,
    };
    // Its own task: a closed tab does not cut the run off half-way.
    tokio::spawn(Run::new(st, s, guild, run).go(job, seat));
    Ok(Json(json!({"started": true, "began": began})))
}

type Cut = (i64, i64, Value, Option<Value>, Option<Value>, bool);

/// Goes on with the runs a restart cut off, one after the other, as long as the dashboard runs.
/// The one update claims a run, so two dashboards never do the same one.
///
/// The person gave 2FA for exactly these stored choices when they started it, and a run takes no
/// new input: so it needs no new code. Their level is read again now and once more at the save.
pub(crate) async fn go_on(st: AppState) {
    loop {
        if let Err(e) = go_on_once(&st, None).await {
            tracing::warn!("going on with a cut setup failed: {e}");
        }
        tokio::time::sleep(Duration::from_secs(20)).await;
    }
}

/// `only`: this server alone (tests share a database).
async fn go_on_once(st: &AppState, only: Option<i64>) -> sqlx::Result<usize> {
    let mut n = 0;
    loop {
        let Ok(seat) = SEATS.clone().try_acquire_owned() else {
            return Ok(n);
        };
        let run: i64 = rand::random();
        let cut: Option<Cut> = sqlx::query_as(
            "WITH cut AS (
                 SELECT guild_id, updated_at FROM auto_setup_runs
                 WHERE state IN ('running', 'waiting') AND choices IS NOT NULL
                   AND updated_at < now() - $2::interval AND ($4::bigint IS NULL OR guild_id = $4)
                   AND guild_id NOT IN (SELECT guild_id FROM guild_left)
                 ORDER BY updated_at LIMIT 1 FOR UPDATE SKIP LOCKED)
             UPDATE auto_setup_runs r SET run = $1, updated_at = now(), wait_until = NULL
             FROM cut WHERE r.guild_id = cut.guild_id
             RETURNING r.guild_id, started_by, choices, plan, progress, cut.updated_at < now() - $3::interval",
        )
        .bind(run)
        .bind(CUT)
        .bind(OLD)
        .bind(only)
        .fetch_optional(&st.db)
        .await?;
        let Some((guild, user, choices, plan, progress, old)) = cut else {
            return Ok(n);
        };
        tracing::info!(guild, "going on with a setup that was cut off");
        let s = Sess {
            id: String::new(),
            user_id: user,
            username: String::new(),
            access_token: String::new(),
            stepped_up: true,
            step_up_guild: Some(guild),
            csrf: String::new(),
        };
        // A plan an older version made may not read any more: it is made again.
        let plan = plan.and_then(|p| serde_json::from_value(p).ok());
        let job = Job {
            b: serde_json::from_value(choices).unwrap_or_default(),
            first: None,
            plan,
            p: progress
                .and_then(|p| serde_json::from_value(p).ok())
                .unwrap_or_default(),
            held: None,
            cut: true,
            old,
        };
        tokio::spawn(Run::new(st.clone(), s, guild, run).go(job, seat));
        n += 1;
    }
}

/// The HTTP status of a Discord refusal in `e`.
fn status(e: &ApiError) -> Option<u16> {
    match e {
        ApiError::Internal(e) => Some(e.downcast_ref::<reqwest::Error>()?.status()?.as_u16()),
        _ => None,
    }
}

/// Whether `e` can be gone in a moment: Discord is busy or down.
fn passing(e: &ApiError) -> bool {
    match (e, status(e)) {
        (ApiError::Wait(_), _) => true,
        (_, Some(s)) => s >= 500,
        (ApiError::Internal(e), None) => e.is::<reqwest::Error>(),
        _ => false,
    }
}

fn halted(e: &ApiError) -> bool {
    matches!(e, ApiError::Internal(e) if e.is::<Halted>())
}

/// What a run does, made before its first change and kept in its row.
#[derive(Serialize, Deserialize, Clone, Default)]
struct Plan {
    /// The settings before the run, and after it with planned ids.
    start: Value,
    config: Value,
    staff: Staff,
    changes: Changes,
    /// What a step could not plan, by step.
    notes: BTreeMap<usize, Vec<String>>,
    /// Settings that were refused, as in the answer's `left`.
    left: Vec<Value>,
    /// The channels become Member-only, so members without the role get the time limit.
    shuts: bool,
    /// The new channels that only members with the role see, also when no other channel is closed yet.
    #[serde(default)]
    inside: Vec<String>,
    /// What stops the setup, or what the person must know first.
    #[serde(default)]
    blocks: Vec<Value>,
    #[serde(default)]
    loose: usize,
    /// The roles that lost Mention @everyone, which they had copied from @everyone.
    #[serde(default)]
    copies: Vec<String>,
    /// The access of the person when their settings were checked, as a number: the save asks it again.
    #[serde(default)]
    level: u8,
    /// What @everyone might do when the plan was made.
    #[serde(default)]
    every: u64,
    /// What the setup takes from people, said before it starts.
    #[serde(default)]
    says: Vec<String>,
}

/// What [`Run::chosen`] reads.
type Picked = (serde_json::Map<String, Value>, Vec<Value>, bool);

/// What [`Run::everyone_has_it`] says when the members did not all get the role.
type Here = Result<(), &'static str>;

impl Plan {
    /// `skip`: the person read those that may be skipped.
    fn blocked(&self, skip: bool) -> bool {
        self.blocks.iter().any(|b| !(skip && b["may_skip"] == true))
    }

    /// Verification starts with this run: it was off, or none of the roles it gave is left. Then
    /// everyone who is here gets the role, also after an older verification that gave it to the
    /// members of then.
    fn begins(&self) -> bool {
        let of = brim_automod::join::verify_roles_of;
        let (was, now) = (of(&self.start), of(&self.config));
        self.turns_on() || !was.iter().any(|r| now.contains(r))
    }

    /// This run turns verification on. It does so only when the Verify button is there and seen.
    fn turns_on(&self) -> bool {
        !crate::overview::on(&self.start, "verification")
            && crate::overview::on(&self.config, "verification")
    }
}

/// Plans the whole setup on `first`: every step works on the picture as if it were Discord.
async fn design(
    st: &AppState,
    s: &Sess,
    guild: i64,
    b: &Setup,
    first: Picture,
    start: Value,
) -> Result<Plan, ApiError> {
    let level = api::require(st, s, guild, Level::Admin, false).await?;
    let mut d = Design {
        st,
        s,
        guild,
        b,
        out: Plan {
            config: start.clone(),
            start,
            level: level as u8,
            every: first.everyone(),
            ..Default::default()
        },
    };
    // The inner recording only tells the steps what the plan makes ([`made`]); it is thrown away.
    let steps = crate::discord::recording(async {
        d.steps().await?;
        Ok::<_, ApiError>(plan::so_far())
    });
    let ((end, _), mut changes) = plan::planning(first.clone(), steps).await;
    let end = end?;
    let mut out = d.out;
    let id = |v: &Value| own(v).and_then(|x| x.parse::<u64>().ok());
    let golden = id(&out.config["catch"]["channel"]);
    let main = out.config["lockdown"]["main_roles"].as_array();
    let main: Vec<u64> = main.into_iter().flatten().filter_map(id).collect();
    changes.sort_late(&end, golden.filter(|g| first.channel(*g).is_some()), &main);
    let front = [
        id(&out.config["verification"]["channel"]),
        golden,
        id(&out.config["catch"]["category"]),
    ];
    changes.sort_channels(&end, vec![3], front);
    out.changes = changes;
    out.inside = inside(st, guild, (&first, &end), &main, golden).await?;
    let more = blocks(st, guild, &first, &end, &out).await?;
    out.blocks.extend(more);
    if first.mine_may() & ADMINISTRATOR == 0 {
        out.says.push("Brim does not have Administrator, so Discord does not show it the channels it cannot see. Setup leaves those as they are.".into());
    }
    Ok(out)
}

/// The names of [`Plan::inside`]: made by this run or an earlier one, and closed now. A category
/// stands for the channels in it.
async fn inside(
    st: &AppState,
    guild: i64,
    (first, end): (&Picture, &Picture),
    main: &[u64],
    golden: Option<u64>,
) -> Result<Vec<String>, ApiError> {
    const VIEW: u64 = 1 << 10;
    let ours = made(&st.db, guild).await?.channels;
    let image =
        |p: &Picture| crate::recovery::live_image(guild, &json!(p.roles), &json!(p.channels));
    let (was, end) = (image(first), image(end));
    let shut = |img: &brim_antinuke::Image, c: &brim_antinuke::ChannelImg| {
        brim_antinuke::reach::perms_in(c, &img.roles, guild as u64, &[], None) & VIEW == 0
    };
    let new = |c: &&brim_antinuke::ChannelImg| {
        let before = was.channels.iter().find(|x| x.id == c.id);
        let closed = match before {
            Some(x) => ours.contains(&c.id.to_string()) && shut(&was, x),
            None => shut(&end, c),
        };
        let may = brim_antinuke::reach::perms_in(c, &end.roles, guild as u64, main, None);
        closed && may & VIEW != 0 && Some(c.id) != golden
    };
    let l: Vec<_> = end.channels.iter().filter(new).collect();
    let alone = l
        .iter()
        .filter(|c| !l.iter().any(|p| Some(p.id) == c.parent));
    Ok(alone.map(|c| c.name.clone()).collect())
}

const ADMINISTRATOR: u64 = 1 << 3;

fn id_in(ids: &[u64], x: &Value) -> bool {
    let id = x["id"].as_str().and_then(|i| i.parse().ok());
    id.is_some_and(|i| ids.contains(&i))
}

struct Design<'a> {
    st: &'a AppState,
    s: &'a Sess,
    guild: i64,
    b: &'a Setup,
    out: Plan,
}

impl Design<'_> {
    fn note(&mut self, step: usize, text: impl Into<String>) {
        self.out.notes.entry(step).or_default().push(text.into());
    }

    /// The result of one part. A refusal is that step's note and the others go on; only an answer
    /// that Discord or the database did not give ends the planning.
    fn part<T>(
        &mut self,
        step: usize,
        what: &str,
        r: Result<T, ApiError>,
    ) -> Result<Option<T>, ApiError> {
        let why = match r {
            Ok(v) => return Ok(Some(v)),
            Err(e) if passing(&e) || halted(&e) => return Err(e),
            Err(ApiError::BadRequest(why)) => why,
            Err(e) => match status(&e) {
                Some(code) => plan::plain(code, &Value::Null),
                None => return Err(e),
            },
        };
        self.note(step, format!("{what}: {}.", why.trim_end_matches('.')));
        Ok(None)
    }

    async fn steps(&mut self) -> Result<(), ApiError> {
        let (st, guild, b) = (self.st, self.guild, self.b);
        // The picked settings first: the steps read them.
        self.apply_set().await?;
        let picked = self.out.config["lockdown"]["main_roles"].clone();
        let mut config = std::mem::take(&mut self.out.config);
        let r = self.roles(&mut config).await;
        self.out.config = config;
        let ids = r?;
        let mut config = std::mem::take(&mut self.out.config);
        let r = self.channels(&mut config, &ids).await;
        self.out.config = config;
        r?;
        // Discord's own settings.
        plan::at_step(DISCORD);
        let path = format!("/guilds/{guild}");
        let mut set = match b.discord {
            true => sections::weaker_settings(st, guild).await?,
            false => Default::default(),
        };
        let info = plan::so_far().info;
        if crate::greetings::twice(&self.out.config, &info) {
            let flags = info["system_channel_flags"].as_u64().unwrap_or(0);
            let flags = flags | crate::greetings::SUPPRESS_JOIN_NOTIFICATIONS;
            set.insert("system_channel_flags".into(), json!(flags));
        }
        if !set.is_empty() {
            let body = Some(Value::Object(set));
            st.discord.call(reqwest::Method::PATCH, &path, body).await?;
        }
        let now = plan::so_far();
        let img = crate::recovery::live_image(guild, &json!(now.roles), &json!(now.channels));
        self.out.says.extend(self.who_gets_it(&now.info).await?);
        let config = &self.out.config;
        let shut = channel_access::shut_out(st, guild, config, &img.roles, &img.channels).await?;
        let other =
            channel_access::other_way_in(st, guild, config, &img.roles, &img.channels).await?;
        let on = crate::overview::on(config, "verification");
        // The main role of this plan is Brim's own pick. One that was there can be on purpose.
        if other.is_some() && config["lockdown"]["main_roles"] != picked {
            let rooms = other
                .iter()
                .flat_map(|o| o.rooms.clone())
                .collect::<Vec<_>>();
            let mut why = "Your channels are open only to a role of yours, so your members get in with that role. Brim does not know which one.".to_string();
            if !rooms.is_empty() {
                why = format!("Members would see none of your channels, because only a role of yours opens this: {}. If your members get in with that role, pick it. If it is a private room, press Set up anyway.", names(&rooms));
            }
            if let Some(r) = other.as_ref().and_then(|o| o.ping.as_ref()) {
                why.push_str(&format!(" The role {r} may mention @everyone. Take that permission from it in Discord first, because Brim gives nobody such a role."));
            }
            self.asks_role(&why, !rooms.is_empty());
        } else if let Some(role) = shut
            .as_ref()
            .or(other.as_ref().map(|o| &o.role))
            .filter(|_| on)
        {
            self.out.says.push(format!("Members who verify get the role {role}, but it opens no channel. Pick the role that opens your channels, under Verification and as the main role."));
        }
        if let Some(role) = shut.filter(|_| !on) {
            self.out.says.push(format!("Verification is off, and your channels are open only to members with the role {role}. New members see no channels until you turn Verification on."));
        }
        Ok(())
    }

    /// Why the members here get a role, and about how many of them; nothing when nobody does.
    async fn who_gets_it(&self, server: &Value) -> Result<Option<String>, ApiError> {
        if !self.out.shuts {
            return Ok(None);
        }
        let (config, db) = (&self.out.config, &self.st.db);
        let roles = way_in::given(config);
        if !self.out.begins() && !roles.iter().any(|r| plan::is_temp(&r.to_string())) {
            let pass = brim_core::verify_pass::read(db, self.guild, &roles, 0).await?;
            if pass.state == brim_core::verify_pass::State::Done {
                return Ok(None);
            }
        }
        let n = way_in::losers(self.st, self.guild, server, &roles).await?;
        let now = plan::so_far();
        let l = now.roles.iter().filter(|r| id_in(&roles, r));
        let l: Vec<String> = l.filter_map(|r| Some(r["name"].as_str()?.into())).collect();
        let who = match n {
            0 => return Ok(None),
            1 => "1 person who is here now gets".to_string(),
            n => format!(
                "About {} people who are here now get",
                brim_automod::banner::grouped(n as i64)
            ),
        };
        Ok(Some(format!("{who} the role {} first, because your channels close to everyone without it. On a big server this takes longer.", names(&l))))
    }

    /// The Roles step, highest role first: Discord puts each new role under the ones before it, so a
    /// new server needs no order call. Returns the staff role ids.
    async fn roles(&mut self, config: &mut Value) -> Result<Vec<u64>, ApiError> {
        let (st, guild) = (self.st, self.guild);
        plan::at_step(0);
        self.turn_on(config, "protection").await?;
        let role = sections::quarantine_role(st, guild, config).await;
        if let Some(r) = self.part(0, "The quarantine role was not set up", role)? {
            config["antinuke"]["quarantine_role"] = json!(r);
        }
        let display = sections::bot_colour(st, guild).await;
        let display = self.part(0, "Brim did not get its own colour", display)?;
        let staff = sections::staff_setup(st, guild).await;
        if let Some(staff) = self.part(0, "The staff roles were not set up", staff)? {
            self.out.staff = staff;
        }
        let name = self.b.member_name.as_deref().map(str::trim);
        let name = name.filter(|n| !n.is_empty());
        let not: Vec<String> = self.out.staff.made.0.iter().flatten().cloned().collect();
        // While nobody is given the role, a lock must take writing from @everyone: a main role that
        // no member has would leave the lock with nothing to do.
        let gives = crate::overview::on(config, "verification");
        if gives || own(&config["lockdown"]["main_roles"][0]).is_some() {
            let member = sections::member_role_named(st, guild, config, name, &not).await;
            self.part(0, "The Member role was not set up", member)?;
        }
        let ours = made(&st.db, guild).await?;
        self.sees(
            config,
            way_in::emptied(&st.db, guild, &ours, self.out.every).await?,
        );
        let mine = ours.roles;
        let staff = &self.out.staff;
        let why = sections::order_roles(st, guild, staff, config, display.as_deref(), &mine).await;
        if let Some(why) = why {
            self.note(0, format!("The roles were not put in order: {why}."));
        }
        // Only now is there a Member role to give, which the rule for Website asks for.
        if let Some(why) = brim_automod::join::web_mode_error(config) {
            config["verification"] = self.out.start["verification"].clone();
            self.refused("verification", why.into());
        }
        sections::staff_ids(st, guild, &self.out.staff.made).await
    }

    /// A new Member role has only what @everyone has. Where @everyone cannot see channels, and no
    /// setup of Brim's took that from it, the server lets its members in by a role of its own: Brim
    /// cannot know which, and every new member would see nothing.
    fn sees(&mut self, config: &Value, emptied: bool) {
        let main = config["lockdown"]["main_roles"][0].as_str();
        let new = main.is_some_and(plan::is_temp);
        let sees = self.out.every & (VIEW_CHANNEL | ADMINISTRATOR) != 0;
        if new && !sees && !emptied {
            self.asks_role("On this server @everyone cannot see channels, so your members get in with a role of yours. Brim does not know which one.", false);
        }
    }

    /// Stops the setup until a person picked the main role, or said that none is needed (`may_skip`).
    fn asks_role(&mut self, why: &str, may_skip: bool) {
        if self.out.blocks.iter().any(|b| b["kind"] == "members") {
            return;
        }
        self.out.blocks.push(block(
            "members",
            why.into(),
            "Go back and press Choose myself. Under Verification, pick the role that lets your members in as the main role.",
            None,
            may_skip,
        ));
    }

    /// The module of a part that the setup sets up goes on, also where it was turned off, as on its
    /// own page: a switch the person may not change stays, and `left` says who can.
    async fn turn_on(&mut self, config: &mut Value, module: &str) -> Result<(), ApiError> {
        if config["modules"][module] != false {
            return Ok(());
        }
        let mut all = config["modules"].clone();
        all[module] = json!(true);
        std::mem::swap(&mut self.out.config, config);
        let r = self.section("modules", all).await;
        std::mem::swap(&mut self.out.config, config);
        r
    }

    async fn channels(&mut self, config: &mut Value, staff_ids: &[u64]) -> Result<(), ApiError> {
        let (st, guild, b) = (self.st, self.guild, self.b);
        let start = self.out.start.clone();
        let mut moves = vec![];
        // Logs.
        plan::at_step(1);
        let logs = sections::setup_logs(st, guild, config, b.logs.clone()).await;
        if self
            .part(1, "The log channels were not set up", logs)?
            .is_some()
        {
            self.turn_on(config, "logging").await?;
        }
        // The modules' own channels, before the steps that look for them.
        for (part, step) in [("tickets", TICKETS), ("voice", VOICE), ("antinuke", 5)] {
            plan::at_step(step);
            let kept = config.clone();
            let r = sections::module_part(st, guild, part, &start, config, &self.out.staff).await;
            if self.part(step, "It was not set up", r)?.is_none() {
                // Its section stays as it was; only for the quarantine channel the rest counts.
                *config = kept;
                match part {
                    "antinuke" => {
                        config[part]["quarantine_channel"] =
                            start[part]["quarantine_channel"].clone()
                    }
                    _ => config[part] = start[part].clone(),
                }
            }
        }
        // Staff channels.
        plan::at_step(2);
        let custom = b.logs.is_some();
        let staff = &self.out.staff.made;
        let pick = |on: bool, keys: &[&str]| -> Vec<u64> {
            keys.iter()
                .filter(|_| on)
                .filter_map(|k| staff.of(k)?.parse().ok())
                .collect()
        };
        let chats = [
            (
                "admin-chat",
                pick(
                    custom && b.admin_chat,
                    &["owner", "trusted_admin", "Admins"],
                ),
            ),
            ("owner-chat", pick(custom && b.owner_chat, &["owner"])),
        ];
        let r = channel_access::staff_chats(st, guild, config, chats).await;
        self.part(2, "The staff chats were not made", r)?;
        if !custom || b.staff_chat {
            let r = channel_access::staff_lounge(st, guild, config).await;
            self.part(2, "The staff chat and voice channels were not made", r)?;
        }
        // Information, with the golden channel at its bottom.
        plan::at_step(3);
        let r = channel_access::information(st, guild, config, staff_ids, &mut moves).await;
        self.part(3, "The Information category was not set up", r)?;
        self.out.loose = channel_access::loose(st, guild, config).await?;
        if b.move_loose == Some(true) {
            let r = channel_access::sort_loose(st, guild, config, &mut moves).await;
            let r = self.part(3, "The channels outside a category were not moved", r)?;
            let stay = r.map_or(vec![], |r| r.1);
            if !stay.is_empty() {
                self.left_on_overview("Channels", format!("These channels stay outside a category, because Text Channels or Voice Channels is full: {}. Discord allows 50 in one category. Move them into another category in Discord.", names(&stay)));
            }
        }
        let r = sections::logs_back(st, guild, config, &mut moves).await;
        self.part(3, "The log channels were not moved into their category", r)?;
        // Now that every step that can make the Staff or the Logs category is done.
        plan::at_step(2);
        let r = channel_access::staff_access(st, guild, config, staff_ids).await;
        self.part(2, "Not all staff channels let the staff roles in", r)?;
        plan::at_step(3);
        // One that lives or is turned off stays as it is; a deleted one is made again.
        if sections::catch_missing(st, guild, config, b.golden).await? {
            // The Roles step asked for its module already.
            let modules = config["modules"].clone();
            let r = sections::make_catch(st, guild, config).await;
            config["modules"] = modules;
            self.part(3, "The golden channel was not made", r)?;
        }
        // Verification channel.
        plan::at_step(4);
        let r = sections::verification_channel(st, guild, config).await;
        self.part(4, "The verification channel was not made", r)?;
        channel_access::verification_first(config, &mut moves);
        let now = plan::so_far();
        let img = crate::recovery::live_image(guild, &json!(now.roles), &json!(now.channels));
        if way_in::door_shut(&img, config) {
            let r = channel_access::open_door(st, guild, config).await;
            self.part(4, "New members do not see the verification channel", r)?;
        }
        let r = channel_access::verify_access(st, guild, config).await;
        self.part(4, "Verified members still see the verification channel", r)?;
        // Quarantine.
        plan::at_step(5);
        if let Some(role) = own(&config["antinuke"]["quarantine_role"]) {
            sections::quarantine_channels(st, guild, &role, config).await;
        }
        plan::at_step(3);
        // Off by choice: nothing is left to do about who sees the channels.
        let verifies = crate::overview::on(config, "verification");
        let r = channel_access::move_catch(st, guild, config, &mut moves).await;
        let why = self
            .part(3, "The golden channel was not moved", r)?
            .flatten();
        if let Some(why) = why.filter(|_| verifies) {
            self.note(
                3,
                format!("The golden channel is still visible to members without a role: {why}."),
            );
        }
        channel_access::send_moves(st, guild, moves).await;
        // Member-only channels.
        if !verifies {
            return Ok(());
        }
        plan::at_step(MEMBERS);
        let why = channel_access::blocked(st, guild, config).await;
        let Some(why) = self.part(MEMBERS, "The channels were not changed", why)? else {
            return Ok(());
        };
        if let Some(why) = why {
            self.note(MEMBERS, format!("Not changed: {why}."));
            return Ok(());
        }
        // The members' role first: what it may do says which channels its members see.
        let r = self.lock_holds(config, staff_ids).await;
        self.part(MEMBERS, "The permissions of @everyone were not moved", r)?;
        let now = plan::so_far();
        let img = crate::recovery::live_image(guild, &json!(now.roles), &Value::Null);
        for (id, perms) in channel_access::carried(st, guild, config, &img.roles).await? {
            let body = Some(json!({"permissions": perms.to_string()}));
            let path = format!("/guilds/{guild}/roles/{id}");
            let r = st.discord.call(reqwest::Method::PATCH, &path, body).await;
            let r = r.map_err(ApiError::from);
            self.part(MEMBERS, "The main role did not get its permissions", r)?;
        }
        let access = sections::open_channels(st, guild, config, staff_ids).await;
        self.out.shuts = access["failed"].is_number();
        if let Some(why) = access["skipped"].as_str() {
            self.note(MEMBERS, format!("Not changed: {why}."));
            return Ok(());
        }
        let channel_access::Stays {
            closed,
            shown,
            open,
        } = channel_access::stays(st, guild, config).await?;
        if !open.is_empty() {
            self.out.says.push(format!("These channels stay open to everyone, also to people who did not verify, because they have their own settings for a role or a member: {}. To close one, set who sees it in Channel Setup.", names(&open)));
        }
        if !closed.is_empty() {
            self.out.says.push(format!(
                "These channels stay closed to members, because members cannot see them now: {}.",
                names(&closed)
            ));
        }
        if !shown.is_empty() {
            self.out.says.push(format!("These channels stay open to everyone, because Discord Onboarding shows them to new members: {}. To close one, take it out in Discord: open Server Settings, then Onboarding, then Default Channels. Then run setup again.", names(&shown)));
        }
        Ok(())
    }

    /// Takes from an account without a role what it can do harm with: the Member role that Brim made
    /// gets the safe permissions of @everyone, which keeps
    /// nothing. Roles that hold Mention @everyone only because they copied it lose it too: it gave
    /// their members nothing extra, and it would make the role a dangerous one. Beside a main role
    /// the person picked @everyone keeps its own: a lock takes writing from both.
    async fn lock_holds(&mut self, config: &Value, staff_ids: &[u64]) -> Result<(), ApiError> {
        let (st, guild, g) = (self.st, self.guild, self.guild as u64);
        let (roles, bot_pos) = crate::ops::roles_and_bot_pos(st, guild).await?;
        let of = |id: &str| roles.iter().find(|r| r.id == id);
        let main: Vec<&crate::ops::Role> = config["lockdown"]["main_roles"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|r| of(r.as_str()?))
            .collect();
        if main.is_empty() {
            return Ok(());
        }
        let every = of(&guild.to_string()).map_or(0, |r| r.perms());
        let mine = made(&st.db, guild).await?.roles;
        if !main.iter().all(|r| mine.contains(&r.id)) {
            return Ok(());
        }
        let set = |id: u64, perms: u64| async move {
            let body = Some(json!({"permissions": perms.to_string()}));
            let path = format!("/guilds/{guild}/roles/{id}");
            st.discord.call(reqwest::Method::PATCH, &path, body).await
        };

        let id = |r: &crate::ops::Role| r.id.parse::<u64>().unwrap_or(0);
        let held: Vec<(u64, u64)> = main.iter().map(|r| (id(r), r.perms())).collect();
        // Other bots get no Member role: each keeps what @everyone gave it, on its own role.
        let now = plan::so_far();
        let img = crate::recovery::live_image(guild, &json!(now.roles), &Value::Null).roles;
        let (calls, lose) =
            crate::ops::everyone_to_main(g, every, &held, &img, &now.mine(), bot_pos);
        channel_access::open_door(st, guild, config).await?;
        for (r, perms) in calls {
            set(r, perms).await?;
        }
        if every == 0 {
            return Ok(());
        }
        self.out.says.push(
            "What @everyone may do moves to the Member role, so an account without it can do nothing."
                .into(),
        );
        if !lose.is_empty() {
            self.out.says.push(format!("These bots stand above Brim's role and can lose permissions that @everyone gave them: {}. Give their roles what they need.", names(&lose)));
        }
        let mut gone = brim_antinuke::dangerous_names(every);
        for (bit, name) in [(43, "Create Expressions"), (44, "Create Events")] {
            if every & (1 << bit) != 0 {
                gone.push(name);
            }
        }
        if !gone.is_empty() {
            self.out
                .says
                .push(format!("Members lose: {}.", gone.join("; ")));
        }
        const PING: u64 = brim_antinuke::MENTION_EVERYONE;
        if every & PING == 0 {
            return Ok(());
        }
        let permits = brim_core::permits::permit_roles(&st.db, guild).await?;
        for r in &roles {
            let staff = staff_ids.contains(&id(r)) || permits.contains(&(id(r) as i64));
            let only = r.perms() & brim_antinuke::DANGEROUS_PERMS == PING;
            if only && !staff && r.unfit(guild, bot_pos).is_none() {
                set(id(r), r.perms() & !PING).await?;
                self.out.copies.push(r.name.clone());
            }
        }
        if !self.out.copies.is_empty() {
            let l = names(&self.out.copies);
            self.out
                .says
                .push(format!("These roles can no longer mention @everyone: {l}."));
        }
        Ok(())
    }

    /// A section that keeps its old value, with why.
    fn refused(&mut self, sec: &str, why: String) {
        self.left_on_overview(&title(sec), format!("{}.", why.trim_end_matches('.')));
    }

    fn left_on_overview(&mut self, step: &str, text: String) {
        let one = on_overview(self.guild, step, text);
        if !self.out.left.contains(&one) {
            self.out.left.push(one);
        }
    }

    /// Puts the picked settings into the config, section by section, with the checks of a normal
    /// save. A refused section stays as it was and the others go on.
    async fn apply_set(&mut self) -> Result<(), ApiError> {
        let Some(set) = &self.b.set else {
            return Ok(());
        };
        let mut by: BTreeMap<(usize, &str), Vec<(&str, &Value)>> = BTreeMap::new();
        for (path, v) in set {
            let (sec, rest) = path.split_once('.').unwrap_or((path, ""));
            // The modules open the parts, and verification gives the lockdown's roles.
            let first = ["modules", "lockdown", "verification"];
            let at = first.iter().position(|f| *f == sec).unwrap_or(first.len());
            // Each module has a bar of its own: one that is refused keeps no other from its change.
            if sec == "modules" {
                let mut value = self.out.config[sec].clone();
                put_path(&mut value, rest, v.clone());
                self.section(sec, value).await?;
                continue;
            }
            by.entry((at, sec)).or_default().push((rest, v));
        }
        for ((_, sec), list) in by {
            if !access::SECTIONS.contains(&sec) {
                self.refused(sec, "Brim does not know this setting".into());
                continue;
            }
            let mut value = self.out.config[sec].clone();
            for (path, v) in list {
                put_path(&mut value, path, v.clone());
            }
            if sec == "verification" {
                let mut all = json!({ sec: value });
                crate::security_setup::website(&mut all);
                value = all[sec].take();
            }
            acts(sec, &mut value);
            self.section(sec, value).await?;
        }
        // A finished setup acts: also a part that was on already leaves its test mode.
        for sec in ["automod", "joingate", "catch", "joinraid"] {
            let mut value = self.out.config[sec].clone();
            if acts(sec, &mut value) {
                self.section(sec, value).await?;
            }
        }
        Ok(())
    }

    async fn section(&mut self, sec: &str, value: Value) -> Result<(), ApiError> {
        if self.out.config[sec] == value {
            return Ok(());
        }
        let off = crate::diff::diff(&self.out.config[sec], &value);
        let config = &mut self.out.config;
        match api::section_into(self.st, self.s, self.guild, sec, value, config).await {
            Ok(fixed) => {
                if !fixed.is_empty() {
                    let n = fixed.len();
                    self.refused(
                        sec,
                        format!("{n} values were not allowed, so they have their default now"),
                    );
                }
                Ok(())
            }
            Err(ApiError::BadRequest(why)) => {
                self.refused(sec, why);
                Ok(())
            }
            // Who starts a setup is a Trusted Admin at least, so only the level above is missing.
            Err(ApiError::Forbidden(_)) => {
                let who = "Only the server owner or an Extra Owner can change this";
                let module = off.first().map(|c| c.path.replace(['/', '_'], " "));
                let why = match module.filter(|_| sec == "modules") {
                    Some(m) => format!("{who}: the switch of {}", m.trim()),
                    None => who.into(),
                };
                self.refused(sec, why);
                Ok(())
            }
            Err(e) => Err(e),
        }
    }
}

/// Takes a part that is on out of its test mode, which for the golden channel and Join Raid is the
/// action Log. True when it changed.
fn acts(sec: &str, v: &mut Value) -> bool {
    if v["enabled"] != true {
        return false;
    }
    let (key, test, real) = match sec {
        "automod" | "joingate" => ("test_mode", json!(true), json!(false)),
        "catch" => ("action", json!("Log"), json!("Softban")),
        "joinraid" => ("action", json!("Log"), json!("Ban")),
        _ => return false,
    };
    let was = v[key] == test;
    if was {
        v[key] = real;
    }
    was
}

fn put_path(v: &mut Value, path: &str, new: Value) {
    let mut at = v;
    for k in path.split('.').filter(|k| !k.is_empty()) {
        if !at.is_object() {
            *at = json!({});
        }
        at = &mut at[k];
    }
    *at = new;
}

/// A section's name as its page shows it.
fn title(sec: &str) -> String {
    let all = crate::schema::schema();
    let found = all.iter().find(|s| s["name"] == *sec);
    let t = found.and_then(|s| s["title"].as_str());
    t.unwrap_or(sec).to_string()
}

fn block(kind: &str, text: String, fix: &str, url: Option<String>, may_skip: bool) -> Value {
    json!({"kind": kind, "text": text, "fix": fix, "url": url, "may_skip": may_skip})
}

pub(crate) fn names(l: &[String]) -> String {
    let (show, more) = l.split_at(l.len().min(5));
    match more.len() {
        0 => show.join(", "),
        n => format!("{} and {n} more", show.join(", ")),
    }
}

/// What stops this plan on this server: Brim's permissions, a role above Brim's, no room.
async fn blocks(
    st: &AppState,
    guild: i64,
    first: &Picture,
    end: &Picture,
    p: &Plan,
) -> Result<Vec<Value>, ApiError> {
    use brim_antinuke::{reach, ChannelImg};
    let g = guild as u64;
    let live =
        |x: &Picture| crate::recovery::live_image(guild, &json!(x.roles), &json!(x.channels));
    let (was, img) = (live(first), live(end));
    let mut out = vec![];
    // Permissions: what the plan sends, and what the protections need afterwards.
    let base = reach::bot_base(&was.roles, g, &first.mine());
    let mut lacks = reach::bot_missing(reach::BOT_NEEDS, &was.roles, g, &first.mine());
    if base & (1 << 3) == 0 {
        let had = |r: u64| {
            was.roles
                .iter()
                .find(|x| x.id == r)
                .map_or(0, |x| x.permissions)
        };
        let gives = img
            .roles
            .iter()
            .fold(0, |b, r| match was.roles.iter().any(|x| x.id == r.id) {
                true => b | (r.permissions & !had(r.id)),
                false => b,
            });
        // By the time of a change Brim can have lost what only @everyone gave it.
        let keeps = base & reach::bot_base(&img.roles, g, &first.mine());
        let sets = (p.changes.bits() | gives) & !keeps;
        if sets != 0 && lacks.is_empty() {
            lacks.push("Administrator");
        }
    }
    // What only @everyone gives Brim is gone after the setup.
    if lacks.is_empty() {
        lacks = reach::bot_missing(reach::BOT_NEEDS, &img.roles, g, &first.mine());
    }
    if !lacks.is_empty() {
        let l: Vec<String> = lacks.iter().map(|x| x.to_string()).collect();
        out.push(block(
            "permissions",
            format!("Brim does not have these permissions: {}.", l.join(", ")),
            "Add Brim again with the link and keep Administrator on. Nothing is lost. Then press Check again.",
            Some(format!("/invite?guild_id={guild}")),
            false,
        ));
    }
    if channel_access::config_gate(&p.config).is_none() {
        if let Some((text, fix)) = channel_access::held_channels(st, guild, &was.channels).await? {
            out.push(block("locked", text, fix, None, false));
        }
    }
    // Roles above Brim's: Discord lets no bot act on who holds one.
    let of = |roles: &[brim_antinuke::RoleImg]| {
        brim_core::roles::ranks(roles.iter().map(|r| (r.id, r.position)), g)
    };
    let rank = of(&was.roles);
    let top = |m: Vec<u64>, rank: &std::collections::HashMap<u64, i64>| {
        m.iter()
            .filter_map(|r| rank.get(r).copied())
            .max()
            .unwrap_or(0)
    };
    let bot = top(first.mine(), &rank);
    let above: Vec<String> = was
        .roles
        .iter()
        .filter(|r| !r.managed && r.id != g && rank.get(&r.id).copied().unwrap_or(0) > bot)
        .map(|r| r.name.clone())
        .collect();
    if !above.is_empty() {
        out.push(block(
            "place",
            format!(
                "These roles are above Brim's role: {}. Brim cannot quarantine, time out, kick or ban who holds one, and cannot take the role away in an attack.",
                names(&above)
            ),
            "In Discord, open Server Settings, then Roles. Drag Brim's role to the top and save.",
            None,
            true,
        ));
    }
    if crate::overview::on(&p.config, "verification") {
        if p.config["verification"]["mode"] == "Web" && crate::verify::keys().is_none() {
            out.push(block(
                "website",
                "Verification is set to Website, but this Brim has no captcha keys. Nobody could get in.".into(),
                "Pick another way to verify: in Choose myself, under Advanced of the first step, or on the Verification page.",
                None,
                false,
            ));
        }
        // A role that Brim may not give: nobody would get in. The ones it makes itself are right.
        let know = crate::give_role::Know::of(st, guild, &p.config, &img, &end.mine()).await?;
        for id in brim_automod::join::verify_roles_of(&p.config) {
            let id = id.as_str().and_then(|x| x.parse::<u64>().ok());
            let Some(id) = id.filter(|id| was.roles.iter().any(|w| w.id == *id)) else {
                continue;
            };
            if let Some((why, todo)) = know.verified(id) {
                let text = format!("{why} Nobody could get in.");
                out.push(block("role", text, &todo, None, false));
            }
        }
    }
    // Room. The @everyone role counts too.
    let over = |have: usize, new: usize, most: usize| (have + new).saturating_sub(most);
    let new = p.changes.new_roles();
    let n = over(first.roles.len(), new, 250);
    if n > 0 {
        out.push(block(
            "roles_full",
            format!(
                "Setup makes {new} roles, and this server has room for {}. Discord allows 250.",
                new.saturating_sub(n)
            ),
            &format!("Delete at least {n} roles you do not use. Then press Check again."),
            None,
            false,
        ));
    }
    let new = p.changes.new_channels();
    let n = over(first.channels.len(), new, 500);
    if n > 0 {
        out.push(block(
            "channels_full",
            format!("Setup makes {new} channels and categories, and this server has room for {}. Discord allows 500.", new.saturating_sub(n)),
            &format!("Delete at least {n} channels you do not use. Then press Check again."),
            None,
            false,
        ));
    }
    let inside = |i: &[ChannelImg], c: u64| i.iter().filter(|x| x.parent == Some(c)).count();
    for c in img.channels.iter().filter(|c| c.kind == 4) {
        let (now, then) = (inside(&was.channels, c.id), inside(&img.channels, c.id));
        if then > 50 && then > now {
            out.push(block(
                "channels_full",
                format!("The category {} has no room for {} more channels. Discord allows 50 in one category.", c.name, then - now),
                &format!("Move or delete at least {} channels in it. Then press Check again.", then - 50),
                None,
                false,
            ));
        }
    }
    Ok(out)
}

/// What a run starts from.
struct Job {
    b: Setup,
    first: Option<Picture>,
    plan: Option<Plan>,
    p: Progress,
    held: Option<sections::Held>,
    /// It goes on after a restart.
    cut: bool,
    /// Cut too long ago: only what was made is saved.
    old: bool,
}

/// How a run ended.
enum Out {
    Done,
    /// [`Pace::halt`] says why.
    Halted,
    Failed(String),
}

impl From<ApiError> for Out {
    fn from(e: ApiError) -> Self {
        match (halted(&e), status(&e)) {
            (true, _) => Out::Halted,
            (_, Some(code)) => Out::Failed(format!("{}.", plan::plain(code, &Value::Null))),
            _ => Out::Failed(e.said()),
        }
    }
}

/// How long the pass may stand still: the bot is there, as it posted the Verify button, and may have
/// other work first.
const IN_LINE: Duration = Duration::from_secs(3600);

const STOP: u8 = 1;
const PROTECT: u8 = 2;
/// Another run has the row, or the database is gone: this one writes nothing more.
pub(crate) const LOST: u8 = 3;

/// The heartbeat of a run. It ends with the run, also when that panics: a row that stays fresh
/// would block every Fix and every new run.
struct Beat(tokio::task::JoinHandle<()>);

impl Drop for Beat {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct Run {
    st: AppState,
    s: Sess,
    guild: i64,
    /// This run's id in its row.
    run: i64,
    pace: Arc<Pace>,
    /// A protection only makes it wait: nothing was sent and no lock is held.
    patient: Arc<AtomicBool>,
    plan: Option<Plan>,
    p: Progress,
    /// The server as the run left it.
    at: Option<Picture>,
    /// One of [`SEATS`], while the run works.
    seat: Option<OwnedSemaphorePermit>,
}

impl Run {
    fn new(st: AppState, s: Sess, guild: i64, run: i64) -> Run {
        Run {
            st,
            s,
            guild,
            run,
            pace: Arc::default(),
            patient: Arc::default(),
            plan: None,
            p: Progress::default(),
            at: None,
            seat: None,
        }
    }

    async fn go(mut self, mut job: Job, seat: OwnedSemaphorePermit) {
        self.seat = Some(seat);
        self.p = std::mem::take(&mut job.p);
        self.plan = job.plan.take();
        self.patient.store(job.cut, SeqCst);
        let beat = heartbeat(
            self.st.clone(),
            self.guild,
            self.run,
            self.pace.clone(),
            self.patient.clone(),
        );
        let beat = Beat(tokio::spawn(beat));
        let (had, pace) = (self.p.touched.clone(), self.pace.clone());
        let mut held = job.held.take();
        let work = crate::discord::paced(pace, self.work(&job, &mut held));
        let (out, touched) = crate::discord::recording_on(had, work).await;
        self.p.touched = touched;
        self.end(&job, out).await;
        drop(beat);
        if let Some(h) = held {
            h.done().await;
        }
    }

    async fn work(&mut self, job: &Job, held: &mut Option<sections::Held>) -> Out {
        match self.try_work(job, held).await {
            Ok(out) => out,
            Err(e) => e.into(),
        }
    }

    async fn try_work(
        &mut self,
        job: &Job,
        held: &mut Option<sections::Held>,
    ) -> Result<Out, ApiError> {
        let (st, guild) = (self.st.clone(), self.guild);
        if job.old {
            return Ok(Out::Failed(
                "The setup was cut off a day ago or more.".into(),
            ));
        }
        if job.cut {
            self.calm().await?;
            let lvl = self.again(|| api::require(&st, &self.s, guild, Level::Admin, false));
            lvl.await?;
        }
        if held.is_none() {
            let version = self.plan.is_none().then_some(job.b.expected_version);
            // Another version is fine: only the run's own changes are put on it.
            let version = version.filter(|_| !job.cut);
            *held = Some(
                self.again(|| sections::run_locks(&st, guild, version))
                    .await?,
            );
            self.patient.store(false, SeqCst);
        }
        let first = match &job.first {
            Some(f) => f.clone(),
            None => self.again(|| Picture::read(&st, guild)).await?,
        };
        let plan = match self.plan.clone() {
            Some(p) => p,
            None => {
                let (_, config) = store::current(&st.db, guild).await?;
                let make = || design(&st, &self.s, guild, &job.b, first.clone(), config.clone());
                let p = self.again(make).await?;
                self.plan = Some(p.clone());
                if p.blocked(job.b.skip_above) {
                    return Ok(Out::Failed("The setup could not start.".into()));
                }
                self.store_plan(&p).await?;
                p
            }
        };
        let members = [
            &plan.config["lockdown"]["main_roles"],
            &plan.config["verification"]["roles"],
        ]
        .into_iter()
        .flat_map(|l| l.as_array().into_iter().flatten())
        .filter_map(|r| r.as_str()?.parse().ok())
        .collect();
        let mut maker = Maker {
            st: &st,
            guild,
            at: first,
            pace: self.pace.clone(),
            members,
            look: job.cut,
        };
        let mut p = self.p.clone();
        let out = async {
            if job.cut && !p.saved {
                self.take_over(&plan, &mut maker.at, &mut p).await?;
            }
            let end = maker
                .make(&plan.changes, false, &mut p, |p| self.keep(&plan, p))
                .await;
            if end != End::Done {
                return Ok(end);
            }
            self.take_over(&plan, &mut maker.at, &mut p).await?;
            self.save(&plan, &mut p).await?;
            // Only the draft lock is needed for the rest: Channel Setup's push waits until the end.
            let hold = || crate::channels::hold_shared(&st, guild);
            let now = whole(&plan, &p).0;
            let gate = channel_access::config_gate(&now);
            let on = crate::overview::on(&now, "verification");
            let waits = on && p.here.is_none();
            let mut drafts = if waits { None } else { hold().await.ok() };
            if let Some(h) = held.take() {
                h.done().await;
            }
            let since = Instant::now();
            if waits {
                self.bot_ready(&plan, &mut p).await?;
                drafts = self.again(hold).await.ok();
            }
            // The server can have changed in a long wait; after a restart nothing says how old it was.
            let old = waits && since.elapsed() > Duration::from_secs(10);
            if old || (job.cut && on) {
                maker.at = self.again(|| Picture::read(&st, guild)).await?;
            }
            let mut late = plan.changes.clone();
            if on && gate.is_none() && p.here == Some(Ok(())) && late.shuts(guild) {
                self.fits(&plan, &mut p, &mut late, &maker.at).await?;
            }
            if gate.is_some() || matches!(p.here, Some(Err(_))) {
                late.stay_open(guild);
            }
            let end = maker
                .make(&late, true, &mut p, |p| self.keep(&plan, p))
                .await;
            if let Some(tx) = drafts {
                crate::channels::release_pushes(tx).await;
            }
            Ok::<_, ApiError>(end)
        }
        .await;
        self.p = p;
        self.at = Some(maker.at);
        Ok(match out? {
            End::Done => Out::Done,
            End::Halted => Out::Halted,
            End::Refused(why) => Out::Failed(format!("Discord refused every change: {why}.")),
        })
    }

    /// Does `f` again while Discord or a lock is busy, with a rest between.
    async fn again<T, F: std::future::Future<Output = Result<T, ApiError>>>(
        &self,
        f: impl Fn() -> F,
    ) -> Result<T, ApiError> {
        let mut tries = 0;
        loop {
            match f().await {
                Err(e) if tries < 20 && (passing(&e) || matches!(e, ApiError::Busy(_))) => {
                    tries += 1;
                    let rest = match cfg!(test) {
                        true => Duration::from_millis(200),
                        false => Duration::from_secs(3 * tries),
                    };
                    self.pace.wait(Instant::now() + rest).await?;
                }
                r => return r,
            }
        }
    }

    /// Waits while Brim protects the server.
    async fn calm(&self) -> Result<(), ApiError> {
        let since = Instant::now();
        while let Some(why) = brim_core::protect::why(&self.st.db, self.guild).await? {
            if since.elapsed() > WAIT_MAX {
                return Err(ApiError::BadRequest(brim_core::protect::refusal(why)));
            }
            self.pace
                .wait(Instant::now() + Duration::from_secs(1))
                .await?;
        }
        Ok(())
    }

    async fn store_plan(&self, p: &Plan) -> Result<(), ApiError> {
        sqlx::query("UPDATE auto_setup_runs SET plan = $3 WHERE guild_id = $1 AND run = $2")
            .bind(self.guild)
            .bind(self.run)
            .bind(json!(p))
            .execute(&self.st.db)
            .await?;
        Ok(())
    }

    /// Saves how far the run is; false when the row is not its own any more.
    fn keep(&self, plan: &Plan, p: &Progress) -> impl std::future::Future<Output = bool> + use<> {
        let steps = results(plan, p);
        let q = sqlx::query(
            "UPDATE auto_setup_runs SET step = $3, steps = $4, progress = $5, updated_at = now()
             WHERE guild_id = $1 AND run = $2 AND state IN ('running', 'waiting')",
        )
        .bind(self.guild)
        .bind(self.run)
        .bind(current(plan, p) as i32)
        .bind(json!(steps))
        .bind(json!(p));
        let (db, pace) = (self.st.db.clone(), self.pace.clone());
        async move {
            match q.execute(&db).await {
                Ok(r) if r.rows_affected() == 0 => {
                    pace.halt.store(LOST, SeqCst);
                    false
                }
                Ok(_) => true,
                Err(e) => {
                    // The heartbeat ends the run when the database stays away.
                    tracing::warn!("saving the setup's progress failed: {e}");
                    true
                }
            }
        }
    }

    /// Saves all settings of the run at once onto the newest config (a save made meanwhile is
    /// kept), with the staff permits and one History line.
    async fn save(&self, plan: &Plan, p: &mut Progress) -> Result<(), ApiError> {
        let (st, guild) = (&self.st, self.guild);
        if p.saved {
            return Ok(());
        }
        // A permit taken away during the run saves nothing.
        let level = api::require(st, &self.s, guild, Level::Admin, false).await?;
        if (level as u8) < plan.level {
            return Err(ApiError::Forbidden("your access changed during the setup"));
        }
        let config = settings(plan, p);
        let picked = self.chosen().await;
        let mut tx = st.db.begin().await?;
        let (now, before) = store::locked(&mut tx, guild).await?;
        let mut latest = before.clone();
        sections::put_changes(&mut latest, &plan.start, &config);
        let staff = staff_of(plan, p)
            .save(&mut tx, guild, self.s.user_id)
            .await?;
        let version = match staff || latest != before {
            true => Some(store::commit(&mut tx, guild, now, &latest, self.s.user_id).await?),
            false => None,
        };
        let mut again = false;
        if config["verification"]["enabled"] == true {
            match plan.begins() {
                true => brim_core::verify_pass::begin(&mut tx, guild).await?,
                false => again = brim_core::verify_pass::begin_refused(&mut tx, guild).await?,
            }
        }
        keep_picked(&mut tx, guild, plan, &latest, &picked, level).await?;
        // `saved` is set after the commit: a failure before it leaves the save for `end`.
        let mut now_saved = p.clone();
        now_saved.saved = true;
        let mine = sqlx::query(
            "UPDATE auto_setup_runs SET progress = $3, updated_at = now() WHERE guild_id = $1 AND run = $2",
        )
        .bind(guild)
        .bind(self.run)
        .bind(json!(now_saved))
        .execute(&mut *tx)
        .await?;
        if mine.rows_affected() == 0 {
            self.pace.halt.store(LOST, SeqCst);
            return Err(ApiError::Internal(Halted.into()));
        }
        tx.commit().await?;
        *p = now_saved;
        if again {
            brim_core::verify_pass::ask(&st.db, guild).await?;
        }
        if version.is_some() || !p.done.is_empty() {
            let set = plan.changes.ops.iter().find_map(|o| match &o.what {
                What::Server { set } => Some(set.keys().cloned().collect::<Vec<_>>().join(", ")),
                _ => None,
            });
            let mut what = match set {
                Some(keys) => format!("ran auto-setup; it also sets Discord's {keys}"),
                None => "ran auto-setup".into(),
            };
            if !plan.copies.is_empty() {
                let l = names(&plan.copies);
                what =
                    format!("{what}; it takes Mention @everyone, copied from @everyone, off {l}");
            }
            api::log_by(st, &self.s, guild, &latest, version, &what).await;
        }
        Ok(())
    }

    /// The Advanced values picked at the start, every change asked for, and whether the channels
    /// outside a category stay there, from the row.
    async fn chosen(&self) -> Picked {
        let v: Option<Value> = sqlx::query_scalar(
            "SELECT choices FROM auto_setup_runs WHERE guild_id = $1 AND run = $2",
        )
        .bind(self.guild)
        .bind(self.run)
        .fetch_optional(&self.st.db)
        .await
        .unwrap_or_default()
        .flatten();
        let v = v.unwrap_or_default();
        let of = |k: &str| v[k].clone();
        (
            serde_json::from_value(of("chosen")).unwrap_or_default(),
            serde_json::from_value(of("set")).unwrap_or_default(),
            v["move_loose"] == false,
        )
    }

    /// Looks again right before members lose a thing, because the wait for the bot can take hours:
    /// the starter still has the access, verification still gives the same roles, and @everyone
    /// loses only what the plan takes from it. When a role did not get its permissions, @everyone
    /// keeps its own.
    async fn fits(
        &self,
        plan: &Plan,
        p: &mut Progress,
        late: &mut Changes,
        at: &Picture,
    ) -> Result<(), ApiError> {
        let (st, guild) = (&self.st, self.guild);
        let ask = || api::require(st, &self.s, guild, Level::Admin, false);
        if (self.again(ask).await? as u8) < plan.level {
            return Err(ApiError::Forbidden("your access changed during the setup"));
        }
        let (_, now) = store::current(&st.db, guild).await?;
        let ours = whole(plan, p).0;
        let same = |s: &str, k: &str| now[s][k] == ours[s][k];
        if !crate::overview::on(&now, "verification")
            || channel_access::config_gate(&now).is_some()
            || !same("lockdown", "main_roles")
            || !same("verification", "roles")
        {
            p.here = Some(Err("Your channels stay open to everyone. Verification was changed during the setup. Run setup again.".into()));
            return Ok(());
        }
        let ops = plan.changes.ops.iter().enumerate();
        let whole = !ops.into_iter().any(|(n, o)| {
            matches!(o.what, What::EditRole { .. }) && matches!(p.done.get(&n), Some(Some(_)))
        });
        late.everyone_loses(guild, plan.every, at.everyone(), whole);
        Ok(())
    }

    /// The bot's part of verification, in this order: it posts the Verify button in the channel that
    /// new members see; then verification goes on; then the members who are here already get the role
    /// that opens the channels, one call each, when this run hides channels and somebody here would
    /// lose them. This waits for each, and the page shows how far it is. Then `p.here` says whether
    /// no member can lose a channel now. The wait holds no lock and no seat, and goes on after a
    /// restart.
    async fn bot_ready(&mut self, plan: &Plan, p: &mut Progress) -> Result<(), ApiError> {
        let guild = self.guild;
        let shuts = plan.changes.shuts(guild);
        let (config, _) = whole(plan, p);
        self.seat = None;
        // Nothing is sent meanwhile: a protection makes the bot wait, so it makes this wait too.
        self.patient.store(true, SeqCst);
        let mut here = Ok(());
        if p.asked == 0 {
            // Also in a channel that had a button: someone can have deleted it.
            let channel = own(&config["verification"]["channel"]);
            let ask = || way_in::button(&self.st, guild, channel.as_deref(), &self.pace);
            here = match self.again(ask).await? {
                true => {
                    self.calm().await?;
                    let lose = match shuts {
                        true => Some(self.again(|| self.losers(&config)).await?),
                        false => None,
                    };
                    self.goes_on(plan, p, &config, lose).await?
                }
                false => Err(format!("{} Then run setup again.", way_in::NO_BUTTON_YET)),
            };
        }
        if here.is_ok() && shuts && !p.nobody {
            here = self.everyone_has_it(plan, p).await?.map_err(String::from);
        }
        self.calm().await?;
        if self.seat.is_none() {
            self.seat = SEATS.clone().acquire_owned().await.ok();
        }
        self.patient.store(false, SeqCst);
        p.here = Some(here.map_err(|why| {
            let on = match plan.turns_on() && !p.turned {
                true => "Verification is not on yet. ",
                false => "",
            };
            match shuts {
                true if plan.inside.is_empty() => {
                    format!("{on}Your channels stay open to everyone. {why}")
                }
                true => format!("{on}Your channels stay open to everyone. Only these new channels stay closed to members until the setup can go on: {}. {why}", names(&plan.inside)),
                false => format!("{on}{why}"),
            }
        }));
        self.keep(plan, p).await;
        Ok(())
    }

    /// How many people here lose the channels without the role.
    async fn losers(&self, config: &Value) -> Result<u64, ApiError> {
        let server = way_in::server(&self.st, self.guild).await?;
        way_in::losers(&self.st, self.guild, &server, &way_in::given(config)).await
    }

    /// The button is there: verification goes on, when this run turns it on, and the bot is asked to
    /// give the members here the role when `lose` of them would lose the channels. Kept at once with
    /// the progress, so a restart does neither twice.
    async fn goes_on(
        &self,
        plan: &Plan,
        p: &mut Progress,
        config: &Value,
        lose: Option<u64>,
    ) -> Result<Result<(), String>, ApiError> {
        let (st, guild) = (&self.st, self.guild);
        // The wait for the bot can be long. Asked before the transaction, which holds a connection.
        let ask = || api::require(st, &self.s, guild, Level::Admin, false);
        let level = self.again(ask).await?;
        if (level as u8) < plan.level {
            return Err(ApiError::Forbidden("your access changed during the setup"));
        }
        let picked = self.chosen().await;
        let mut now = p.clone();
        let mut tx = st.db.begin().await?;
        let mut on = None;
        if plan.turns_on() && !p.turned {
            on = way_in::turn_on(&mut tx, guild, self.s.user_id, config).await?;
            let Some((config, _)) = &on else {
                return Ok(Err(
                    "Its settings were changed during the setup. Run setup again.".into(),
                ));
            };
            // What was kept of a part ends when it goes on.
            keep_picked(&mut tx, guild, plan, config, &picked, level).await?;
            now.turned = true;
        }
        now.nobody = lose == Some(0);
        now.asked = sqlx::query_scalar("SELECT extract(epoch FROM now())::bigint")
            .fetch_one(&mut *tx)
            .await?;
        let mine = sqlx::query(
            "UPDATE auto_setup_runs SET progress = $3, updated_at = now() WHERE guild_id = $1 AND run = $2",
        )
        .bind(guild)
        .bind(self.run)
        .bind(json!(now))
        .execute(&mut *tx)
        .await?;
        if mine.rows_affected() == 0 {
            self.pace.halt.store(LOST, SeqCst);
            return Err(ApiError::Internal(Halted.into()));
        }
        tx.commit().await?;
        *p = now;
        let roles: Vec<i64> = way_in::given(config).iter().map(|r| *r as i64).collect();
        match lose {
            Some(0) => brim_core::verify_pass::nobody(&st.db, guild, &roles).await?,
            Some(_) => brim_core::verify_pass::ask(&st.db, guild).await?,
            None => {}
        }
        if let Some((on, version)) = on {
            api::log_by(
                st,
                &self.s,
                guild,
                &on,
                version,
                "turned on Verification, after the Verify button was there",
            )
            .await;
        }
        Ok(Ok(()))
    }

    /// The rest between two looks at what the bot did.
    async fn rest(&self) -> Result<(), ApiError> {
        let rest = if cfg!(test) { 50 } else { 1000 };
        let next = Instant::now() + Duration::from_millis(rest);
        self.pace.wait(next).await?;
        Ok(())
    }

    async fn everyone_has_it(&mut self, plan: &Plan, p: &mut Progress) -> Result<Here, ApiError> {
        use brim_core::verify_pass::{ask, read, State};
        let (st, guild) = (self.st.clone(), self.guild);
        let (config, _) = whole(plan, p);
        let roles = way_in::given(&config);
        let main = config["lockdown"]["main_roles"].as_array();
        let main = main.into_iter().flatten();
        let main: Vec<u64> = main.filter_map(|r| r.as_str()?.parse().ok()).collect();
        let (began, mut still, mut last) = (Instant::now(), way_in::Still::now(guild), None);
        let mut saved = false;
        loop {
            let now = read(&st.db, guild, &roles, p.asked).await?;
            p.missed = now.missed;
            p.raiders = now.raiders;
            match now.state {
                State::Done => return Ok(Ok(())),
                State::Refused(_) if now.given.iter().any(|r| main.contains(r)) => {
                    return Ok(Ok(()))
                }
                State::Refused(_) => {
                    return Ok(Err("Discord does not let Brim give the members here the role that opens the channels. In Discord, open Server Settings, then Roles, and drag Brim's role to the top. Then run setup again."))
                }
                State::Idle => ask(&st.db, guild).await?,
                State::Going => {}
            }
            let at = Some((now.done, now.total));
            if last != at {
                (last, still) = (at, way_in::Still::now(guild));
            }
            if still.longer_than(IN_LINE) {
                if brim_core::protect::why(&st.db, guild).await?.is_none() {
                    return Ok(Err("Brim had too much other work to give the members here the Member role. Run setup again later."));
                }
                still = way_in::Still::now(guild);
            }
            // Panic mode would delete what the run made so far, from a backup taken before it.
            if !saved && began.elapsed() > Duration::from_secs(60) {
                saved = true;
                if config["backups"]["enabled"] == true {
                    self.backup().await;
                }
            }
            self.rest().await?;
        }
    }

    /// Another verification channel can be saved since the plan was made (by the bot at a join, or
    /// by a person while the run was cut off): that one is used, and the one of this run goes, so
    /// there are never two.
    async fn take_over(
        &self,
        plan: &Plan,
        at: &mut Picture,
        p: &mut Progress,
    ) -> Result<(), ApiError> {
        let (st, guild) = (&self.st, self.guild);
        let Some(planned) = own(&plan.config["verification"]["channel"]) else {
            return Ok(());
        };
        let (_, now) = store::current(&st.db, guild).await?;
        let theirs = own(&now["verification"]["channel"]);
        let theirs =
            theirs.filter(|c| own(&plan.start["verification"]["channel"]).as_ref() != Some(c));
        let Some(theirs) = theirs.filter(|_| plan::is_temp(&planned)) else {
            return Ok(());
        };
        let known = p.ids.get(&planned) == Some(&theirs);
        if known || !sections::lives(st, guild, "channels", &theirs).await? {
            return Ok(());
        }
        if let Some(ours) = p.ids.insert(planned.clone(), theirs) {
            let path = format!("/channels/{ours}");
            st.discord
                .call(reqwest::Method::DELETE, &path, None)
                .await?;
            at.channels.retain(|c| c["id"] != ours);
        }
        let made = |o: &plan::Op| matches!(&o.what, What::MakeChannel { temp, .. } if temp.to_string() == planned);
        if let Some(n) = plan.changes.ops.iter().position(made) {
            p.done.entry(n).or_insert(None);
        }
        self.keep(plan, p).await;
        Ok(())
    }

    /// Saves what is not saved yet and how the run ended, and takes Brim's changes into the layout.
    async fn end(&mut self, job: &Job, out: Out) {
        let (st, guild) = (self.st.clone(), self.guild);
        let halt = self.pace.halt.load(SeqCst);
        if halt == LOST {
            return;
        }
        let (state, mut note) = match (&out, halt) {
            (Out::Done, _) => ("done", None),
            (Out::Halted, STOP) => ("stopped", Some(STOPPED.to_string())),
            (Out::Halted, _) => ("failed", Some(PROTECTS.to_string())),
            (Out::Failed(why), _) => ("failed", Some(why.clone())),
        };
        let plan = self.plan.clone().unwrap_or_default();
        let blocked = self.p.done.is_empty() && plan.blocked(job.b.skip_above);
        let mut p = self.p.clone();
        // It ended early: what was made and chosen is saved all the same.
        if !p.saved && self.plan.is_some() && !blocked {
            if let Err(e) = self.save(&plan, &mut p).await {
                if self.pace.halt.load(SeqCst) == LOST {
                    return;
                }
                note = Some(format!("The settings could not be saved: {}.", e.said()));
            }
        }
        if p.raiders > 0 && note.is_none() {
            note = Some(format!("{} of the members here came in a raid in the last 30 days, so Brim did not give them the Member role. They can still press Verify.", p.raiders));
        }
        let t = p.touched.clone();
        let (_, config) = store::current(&st.db, guild).await.unwrap_or_default();
        if state == "done" {
            if let Err(e) = sections::mark_setup_done(&st.db, guild, self.s.user_id).await {
                tracing::warn!(?e, guild, "marking the setup done failed");
            }
            let open = matches!(p.here, Some(Err(_)));
            if plan.shuts && !open && !p.nobody && channel_access::config_gate(&config).is_none() {
                sections::start_limits(&st, guild).await;
            }
        }
        crate::layout::record_own(&st, guild, self.s.user_id, "Auto Setup", &t).await;
        if !p.done.is_empty() && config["backups"]["enabled"] == true {
            self.backup().await;
        }
        let mut todo = match blocked {
            true => blocked_left(&plan),
            false => left(&plan, &p, state == "done", self.plan.is_none()),
        };
        let open_log = self
            .at
            .as_ref()
            .and_then(|at| open_log(&config, at, guild))
            .filter(|_| p.saved && crate::overview::on(&config, "logging"));
        if let Some(name) = open_log {
            todo.push(on_overview(guild, "Logs", format!("Members can read the log channel {name}, so Brim posts no logs in it. Make its category private in Discord, or pick another channel.")));
        }
        let works = match (&self.at, p.saved) {
            (Some(at), true) => {
                let shut = opens_nothing(&st, &config, at, guild).await;
                works(&config, at, shut || !verifies(&plan, &p, guild), guild)
            }
            _ => vec![],
        };
        let ids = |v: &[u64]| v.iter().map(u64::to_string).collect::<Vec<_>>();
        let before = made(&st.db, guild).await.ok();
        let open = self.at.as_ref().zip(before);
        let open = open.map(|(at, before)| json!(open_to(&config, at, before, &t)));
        let r = sqlx::query(
            "UPDATE auto_setup_runs SET state = $2, step = $8, steps = $3, note = $4, stop = false, updated_at = now(),
                 choices = NULL, plan = NULL, progress = NULL, wait_until = NULL, works = $9, todo = $10,
                 made = jsonb_build_object(
                   'roles', (SELECT coalesce(jsonb_agg(DISTINCT x), '[]') FROM jsonb_array_elements(coalesce(made->'roles', '[]') || $5) x),
                   'channels', (SELECT coalesce(jsonb_agg(DISTINCT x), '[]') FROM jsonb_array_elements(coalesce(made->'channels', '[]') || $6) x),
                   'open', coalesce($11, made->'open', '{}'))
             WHERE guild_id = $1 AND run = $7",
        )
        .bind(guild)
        .bind(state)
        .bind(json!(results(&plan, &p)))
        .bind(note)
        .bind(json!(ids(&t.made_roles)))
        .bind(json!(ids(&t.made_channels)))
        .bind(self.run)
        .bind(current(&plan, &p) as i32)
        .bind(json!(works))
        .bind(json!(todo))
        .bind(open)
        .execute(&st.db)
        .await;
        if let Err(e) = r {
            tracing::warn!(guild, "saving the end of Auto Setup failed: {e}");
        }
    }

    /// A backup with what the setup made: panic mode puts the newest backup back, and would delete
    /// it all from one taken before the run.
    async fn backup(&self) {
        let now = chrono::Utc::now().timestamp();
        // Its own work, not a person's: who may start a setup may not always ask for a backup.
        let by = json!({"setup": true});
        let q = brim_core::jobs::enqueue(&self.st.db, self.guild, "backup_create", by, now);
        if let Err(e) = q.await {
            tracing::warn!(guild = self.guild, "queueing the backup failed: {e}");
        }
    }
}

/// What the person picked is no fault on the Overview.
async fn keep_picked(
    tx: &mut sqlx::PgConnection,
    guild: i64,
    plan: &Plan,
    config: &Value,
    (chosen, set, leave): &Picked,
    level: Level,
) -> Result<(), ApiError> {
    let mut keeps = crate::security_setup::keep_lines(config, chosen, level);
    keeps.extend(crate::rowmodel::keep_off(config, set, level));
    if *leave {
        keeps.extend(crate::rowmodel::keep_loose(plan.loose));
    }
    for (id, shown) in keeps {
        crate::rowmodel::store_keep(&mut *tx, guild, &id, &shown).await?;
    }
    Ok(())
}

/// [`Made::open`] after a run: the channels that Brim made or edited and that every main role sees,
/// one of them by its own allow there. A note whose role is gone stays until a new main role has the channel; one that
/// somebody closed while the role lived goes. The golden channel has a rule of its own.
fn open_to(
    config: &Value,
    at: &Picture,
    before: Made,
    now: &crate::discord::Touched,
) -> BTreeMap<String, String> {
    let main = config["lockdown"]["main_roles"].as_array();
    let main: Vec<&Value> = main.into_iter().flatten().collect();
    let num = |v: &Value| v.as_str().and_then(|x| x.parse::<u64>().ok());
    let ours = |id: &str| {
        let touched = |n| now.made_channels.contains(&n) || now.channel_fields.contains_key(&n);
        before.channels.contains(id)
            || id
                .parse()
                .is_ok_and(|n| touched(n) || before.open.contains_key(&n))
    };
    let img = crate::recovery::live_image(at.guild as i64, &json!(at.roles), &json!(at.channels));
    // Not one that only some of them see: it is not for all members.
    let all_see = |id: &str| {
        let c = img.channels.iter().find(|c| c.id.to_string() == id);
        let sees = |r: &RoleImg| {
            c.is_some_and(|c| perms_in(c, &img.roles, img.guild, &[r.id], None) & VIEW_CHANNEL != 0)
        };
        let mut l = img
            .roles
            .iter()
            .filter(|r| main.iter().any(|m| **m == *r.id.to_string()));
        l.all(sees)
    };
    let l = at.channels.iter().filter_map(|c| {
        let id = c["id"].as_str().filter(|i| ours(i) && all_see(i))?;
        let ows = c["permission_overwrites"].as_array()?;
        let of = |o: &&Value| main.contains(&&o["id"]) && plan::sees(o);
        let o = ows.iter().find(of)?;
        let deny = num(&o["deny"]).unwrap_or(0);
        Some((id.to_string(), open_entry((num(&o["id"])?, deny))))
    });
    let alive = |r: u64| at.roles.iter().any(|x| num(&x["id"]) == Some(r));
    let old = before.open.iter().filter(|(_, o)| !alive(o.0));
    let mut l: BTreeMap<_, _> = old
        .map(|(c, o)| (c.to_string(), open_entry(*o)))
        .chain(l)
        .collect();
    if let Some(golden) = own(&config["catch"]["channel"]) {
        l.remove(&golden);
    }
    l
}

/// The name of the log channel that members can read: Brim posts no logs there.
fn open_log(config: &Value, at: &Picture, guild: i64) -> Option<String> {
    let id: u64 = own(&config["logging"]["fallback"])?.parse().ok()?;
    let img = crate::recovery::live_image(guild, &json!(at.roles), &json!(at.channels));
    let main = config["lockdown"]["main_roles"].as_array();
    let main = main.into_iter().flatten();
    let main: Vec<u64> = main.filter_map(|r| r.as_str()?.parse().ok()).collect();
    let c = img.channels.iter().find(|c| c.id == id)?;
    let open = brim_antinuke::security::is_public(c, &img.roles, guild as u64, &main);
    open.then(|| c.name.clone())
}

fn on_overview(guild: i64, step: &str, text: String) -> Value {
    json!({"step": step, "text": text, "action": {"kind": "overview", "label": "Open the Overview", "url": format!("#/{guild}/overview")}})
}

/// The settings as they are saved now: verification goes on later, when its button is there.
fn settings(plan: &Plan, p: &Progress) -> Value {
    let mut config = whole(plan, p).0;
    if plan.turns_on() && !p.turned {
        config["verification"]["enabled"] = json!(false);
    }
    config
}

/// The settings as they are when all went well: with real ids. A part whose role or channel was not
/// made stays as it was, so nothing is on that cannot work. Also returns what to say about it, by step.
fn whole(plan: &Plan, p: &Progress) -> (Value, Vec<(usize, &'static str)>) {
    let (planned, start) = (&plan.config, &plan.start);
    let mut config = p.real(planned, start);
    let mut said = vec![];
    let turned = |sec: &str| planned[sec]["enabled"] == true && start[sec]["enabled"] != true;
    let role =
        p.lacks(&planned["lockdown"]["main_roles"]) || p.lacks(&planned["verification"]["roles"]);
    if turned("verification") && (role || p.lacks(&planned["verification"]["channel"])) {
        config["verification"]["enabled"] = json!(false);
        said.push((
            4,
            "Verification stays off until its channel and role are there.",
        ));
    }
    for (sec, step, text) in [
        (
            "tickets",
            TICKETS,
            "Tickets stays as it was until its channels are there.",
        ),
        (
            "voice",
            VOICE,
            "Temporary voice stays as it was until its channels are there.",
        ),
    ] {
        if p.lacks(&planned[sec]) {
            config[sec] = start[sec].clone();
            said.push((step, text));
        }
    }
    if turned("catch") && p.lacks(&planned["catch"]["channel"]) {
        config["catch"]["enabled"] = json!(false);
    }
    (config, said)
}

/// Whether verification works after the run: the members here were waited for and nothing refused
/// the closing of the channels. A run that had nothing to close and ended early changed nothing in
/// a verification that was on before it.
fn verifies(plan: &Plan, p: &Progress, guild: i64) -> bool {
    let refused = plan.notes.contains_key(&MEMBERS)
        || plan
            .changes
            .ops
            .iter()
            .enumerate()
            .any(|(n, o)| o.by.contains(&MEMBERS) && matches!(p.done.get(&n), Some(Some(_))));
    let as_before = !plan.begins() && !plan.changes.shuts(guild);
    !refused
        && match p.here {
            Some(Ok(())) => !open(plan, p, MEMBERS),
            Some(Err(_)) => false,
            None => as_before,
        }
}

fn staff_of(plan: &Plan, p: &Progress) -> Staff {
    let mut staff = plan.staff.clone();
    for r in &mut staff.made.0 {
        *r = r
            .take()
            .and_then(|r| p.real(&json!(r), &Value::Null).as_str().map(String::from));
    }
    staff
}

/// Whether step `i` has a change that is not done. The changes after the save are all in the last
/// step, which waits for the members: the steps before it are done by then.
fn open(plan: &Plan, p: &Progress, i: usize) -> bool {
    let ops = plan.changes.ops.iter().enumerate();
    let mine = |o: &plan::Op| match o.late {
        true => i == MEMBERS,
        false => o.by.contains(&i),
    };
    ops.filter(|(_, o)| mine(o))
        .any(|(n, _)| !p.done.contains_key(&n))
}

/// The step the page shows as running.
fn current(plan: &Plan, p: &Progress) -> usize {
    let n = STEPS.len();
    (0..n).find(|i| open(plan, p, *i)).unwrap_or(n - 1)
}

/// What step `i` could not do.
fn notes(plan: &Plan, p: &Progress, i: usize) -> Vec<String> {
    let mut out = plan.notes.get(&i).cloned().unwrap_or_default();
    for (n, o) in plan.changes.ops.iter().enumerate() {
        if let (true, Some(Some(why))) = (o.by.contains(&i), p.done.get(&n)) {
            out.push(why.clone());
        }
    }
    if let (MEMBERS, Some(Err(why))) = (i, &p.here) {
        out.push(why.clone());
    }
    if let (MEMBERS, 1.., Some(Ok(()))) = (i, p.missed, &p.here) {
        out.push(format!("{} of the members here did not get the Member role and see only the verification channel. Brim tries again within the hour.", p.missed));
    }
    let ends = whole(plan, p).1.into_iter().filter(|x| x.0 == i);
    if !open(plan, p, i) {
        out.extend(ends.map(|x| x.1.to_string()));
    }
    out
}

fn said(notes: &[String]) -> Option<String> {
    let (show, more) = notes.split_at(notes.len().min(4));
    match (show.is_empty(), more.len()) {
        (true, _) => None,
        (_, 0) => Some(show.join(" ")),
        (_, n) => Some(format!("{} And {n} more like this.", show.join(" "))),
    }
}

/// One entry per finished step: `{"step", "ok", "note"}`.
fn results(plan: &Plan, p: &Progress) -> Vec<Value> {
    (0..STEPS.len())
        .filter(|i| !plan.start.is_null() && !open(plan, p, *i))
        .map(|i| {
            let note = said(&notes(plan, p, i));
            json!({"step": STEPS[i], "ok": note.is_none(), "note": note})
        })
        .collect()
}

fn again(step: &str, text: String) -> Value {
    json!({"step": step, "text": text,
           "action": {"kind": "again", "label": "Run setup again", "url": null}})
}

/// What is left to do after the run, one entry for each step with a fault or that did not run.
fn left(plan: &Plan, p: &Progress, done: bool, no_plan: bool) -> Vec<Value> {
    if no_plan {
        return vec![again("Setup", "Nothing was changed yet.".into())];
    }
    let mut out = plan.left.clone();
    for i in 0..STEPS.len() + MORE.len() {
        let mut l = notes(plan, p, i);
        if !done && open(plan, p, i) {
            l.push("Not finished.".into());
        }
        if let Some(text) = said(&l) {
            out.push(again(step_name(i), text));
        }
    }
    out
}

fn blocked_left(plan: &Plan) -> Vec<Value> {
    let l = plan.blocks.iter().map(|b| {
        let mut v = again(
            "Before setup",
            format!(
                "{} {}",
                b["text"].as_str().unwrap_or_default(),
                b["fix"].as_str().unwrap_or_default()
            ),
        );
        if b["url"].is_string() {
            v["action"] =
                json!({"kind": "url", "label": "Give Brim its permissions", "url": b["url"]});
        }
        v
    });
    l.collect()
}

/// Whether verification is on and the role it gives opens no channel, or none of the server's own.
pub(crate) async fn opens_nothing(st: &AppState, config: &Value, at: &Picture, guild: i64) -> bool {
    let img = crate::recovery::live_image(guild, &json!(at.roles), &json!(at.channels));
    let (roles, chans) = (&img.roles, &img.channels);
    let shut = channel_access::shut_out(st, guild, config, roles, chans).await;
    let other = channel_access::other_way_in(st, guild, config, roles, chans).await;
    crate::overview::on(config, "verification") && !matches!((shut, other), (Ok(None), Ok(None)))
}

/// The sections that are on and have what they need on the server: a part with a red Overview row, or
/// one that does nothing, is not one of them. `open`: the members here did not get the role, or
/// there is no Verify button, so verification does not work.
pub(crate) fn works(config: &Value, at: &Picture, open: bool, guild: i64) -> Vec<&'static str> {
    let has = |v: &Value| {
        let there = |l: &[Value]| l.iter().any(|x| v.is_string() && x["id"] == *v);
        there(&at.roles) || there(&at.channels)
    };
    let one = |sec: &str, path: &str| has(path.split('.').fold(&config[sec], |v, k| &v[k]));
    access::SECTIONS
        .iter()
        .copied()
        .filter(|sec| {
            ![
                "wizard",
                "whitelist",
                "misc",
                "modules",
                "commands",
                "retention",
            ]
            .contains(sec)
        })
        .filter(|sec| crate::overview::on(config, sec))
        .filter(|sec| match *sec {
            "verification" => {
                let roles = brim_automod::join::verify_roles_of(config);
                let web = config[*sec]["mode"] == "Web";
                let can = !open && (!web || crate::verify::keys().is_some());
                can && one(sec, "channel") && !roles.is_empty() && roles.iter().all(has)
            }
            "voice" => {
                let l = config[*sec]["creators"].as_array();
                l.is_some_and(|l| l.iter().any(|c| has(&c["channel"])))
            }
            // Without a channel of its own it greets in Discord's System Messages channel.
            "greetings" => match own(&config[*sec]["channel"]) {
                Some(_) => one(sec, "channel"),
                None => has(&at.info["system_channel_id"]),
            },
            "catch" => one(sec, "channel"),
            "antinuke" => one(sec, "quarantine_role"),
            "tickets" => one(sec, "category"),
            "logging" => one(sec, "fallback") && open_log(config, at, guild).is_none(),
            "appeals" => one(sec, "channel"),
            "lockdown" => {
                one(sec, "main_roles.0")
                    || config[*sec]["main_roles"]
                        .as_array()
                        .is_some_and(|l| l.iter().any(has))
            }
            _ => true,
        })
        .collect()
}

/// While a run goes on: keeps its row fresh with how long Discord makes it wait, and tells it to
/// stop when someone pressed Stop, when Brim protects the server, or when the row is not its own.
async fn heartbeat(st: AppState, guild: i64, run: i64, pace: Arc<Pace>, patient: Arc<AtomicBool>) {
    let (mut tick, mut wrote, mut seen) = (0u32, None, Instant::now());
    let mut protects = None;
    loop {
        let row: sqlx::Result<Option<bool>> =
            sqlx::query_scalar("SELECT stop FROM auto_setup_runs WHERE guild_id = $1 AND run = $2")
                .bind(guild)
                .bind(run)
                .fetch_optional(&st.db)
                .await;
        let halt = |why: u8| pace.halt.fetch_max(why, SeqCst);
        match row {
            Ok(Some(stop)) => {
                seen = Instant::now();
                if stop {
                    halt(STOP);
                }
            }
            Ok(None) => {
                halt(LOST);
                return;
            }
            // Before another dashboard may take the row.
            Err(_) if seen.elapsed() > Duration::from_secs(40) => {
                halt(LOST);
                return;
            }
            Err(_) => {}
        }
        if tick.is_multiple_of(3) || patient.load(SeqCst) {
            if let Ok(why) = brim_core::protect::why(&st.db, guild).await {
                protects = why.map(|w| {
                    let why = w.text();
                    format!("Brim is protecting the server now ({why}). Setup goes on by itself when that ends.")
                });
            }
            if protects.is_some() && !patient.load(SeqCst) {
                halt(PROTECT);
            }
        }
        let mut until = pace.until.load(SeqCst);
        let mut note = protects.clone();
        // The page counts down a short wait; for a long one it says the time.
        if until > chrono::Utc::now().timestamp() + 3600 && note.is_none() {
            let at = chrono::DateTime::from_timestamp(until, 0).unwrap_or_default();
            let at = at.format("%H:%M UTC on %-d %B");
            note = Some(format!(
                "Discord lets Brim make no more changes until {at}. Setup goes on by itself then."
            ));
            until = 0;
        }
        let now = (until, note.is_some());
        if wrote != Some(now) || tick.is_multiple_of(5) {
            let r = sqlx::query(
                "UPDATE auto_setup_runs SET updated_at = now(),
                     wait_until = CASE WHEN $3 = 0 THEN NULL ELSE to_timestamp($3) END,
                     state = CASE WHEN $4::text IS NULL THEN 'running' ELSE 'waiting' END, note = $4
                 WHERE guild_id = $1 AND run = $2 AND state IN ('running', 'waiting')",
            )
            .bind(guild)
            .bind(run)
            .bind(until)
            .bind(&note)
            .execute(&st.db)
            .await;
            if r.is_ok() {
                wrote = Some(now);
            }
        }
        tick = tick.wrapping_add(1);
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[cfg(test)]
mod runs;

#[cfg(test)]
mod tests {
    use super::*;

    /// A channel outside a category makes the run ask first; a run going on blocks a second one; a
    /// run that stopped moving (a restart) shows as cut off.
    #[tokio::test]
    async fn one_run_at_a_time_and_loose_channels_are_asked_first() {
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_950_000_000).await else {
            return;
        };
        let app = axum::Router::new().fallback(|uri: axum::http::Uri| async move {
            match uri.path().rsplit('/').next() {
                Some("@me") => r#"{"id": "1"}"#,
                Some("roles") => r#"[{"id": "9", "position": 1, "managed": true, "permissions": "8"}]"#,
                Some(id) if id.parse::<u64>().is_ok() => r#"{"roles": ["9"]}"#,
                Some("channels") => {
                    r#"[{"id": "5", "type": 0, "name": "chat", "position": 0, "permission_overwrites": []}]"#
                }
                _ => "[]",
            }
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        st.discord.client_id = "1".into();
        tokio::spawn(async move { axum::serve(l, app).await });
        let wipe = |st: AppState| async move {
            for q in [
                "delete from guild_config where guild_id = $1",
                "delete from auto_setup_runs where guild_id = $1",
            ] {
                sqlx::query(q).bind(g).execute(&st.db).await.unwrap();
            }
        };
        wipe(st.clone()).await;
        sqlx::query("insert into guild_config (guild_id, version, config) values ($1, 1, '{}')")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        let body = |loose: Option<bool>| {
            Json(
                serde_json::from_value::<Setup>(
                    json!({"expected_version": 1, "move_loose": loose}),
                )
                .unwrap(),
            )
        };
        let r = start(State(st.clone()), s.clone(), Path(g), body(None))
            .await
            .unwrap();
        assert_eq!(r.0, json!({"ask_loose": 1}));
        sqlx::query(
            "insert into auto_setup_runs (guild_id, state, started_by) values ($1, 'running', 7)",
        )
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
        let r = start(State(st.clone()), s.clone(), Path(g), body(Some(false))).await;
        assert!(matches!(r, Err(ApiError::Busy(_))));
        let _ = stop(State(st.clone()), s.clone(), Path(g)).await.unwrap();
        let r = state(State(st.clone()), s.clone(), Path(g)).await.unwrap();
        assert_eq!(
            (r.0["state"].clone(), r.0["stopping"].clone()),
            (json!("running"), json!(true))
        );
        assert_eq!(r.0["names"][0], "Roles");
        sqlx::query(
            "update auto_setup_runs set updated_at = now() - interval '1 hour' where guild_id = $1",
        )
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
        let r = state(State(st.clone()), s.clone(), Path(g)).await.unwrap();
        assert_eq!(r.0["state"], "cut");
        wipe(st).await;
    }
}
