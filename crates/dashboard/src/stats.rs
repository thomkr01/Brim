//! The counts of `brim_core::stats` (migration 4100) for the stats pages: one server's counts,
//! its recent events, and the bot owner's counts for all servers. Reads only; no member data.
use crate::{
    access::Level,
    api::{self, Res},
    auth::Sess,
    update::is_bot_owner,
    ApiError, AppState,
};
use axum::{
    extract::{Path, Query, State},
    routing::{get, post},
    Json, Router,
};
use chrono::{DateTime, Datelike, Duration, NaiveDate, TimeZone, Timelike, Utc};
use serde::Deserialize;
use serde_json::json;
use std::collections::BTreeMap;

/// Counts that are a level on a day (set, not added): the page shows the last value, not a sum.
const GAUGES: [&str; 4] = [
    "members_total",
    "servers_total",
    "servers_ever",
    "servers_active_30d",
];
/// Most servers in the owner's "most active" list.
const TOP: i64 = 20;
/// Days the "most active" list looks back at most: a year over every server would be slow.
const TOP_DAYS: i64 = 30;
/// Most months in the "All" range.
const MAX_MONTHS: usize = 240;
/// Events in the recent list.
const RECENT: i64 = 50;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/guilds/{guild}/stats", get(server))
        .route("/api/guilds/{guild}/stats/recent", get(recent))
        .route("/api/guilds/{guild}/stats/batch", post(batch))
        .route(
            "/api/guilds/{guild}/stats/layout",
            get(layout).put(save_layout).delete(reset_layout),
        )
        .route("/api/badge/servers", get(servers_badge))
        .route("/api/stats", get(owner))
        .route("/api/stats/batch", post(owner_batch))
        .route(
            "/api/stats/layout",
            get(owner_layout)
                .put(owner_save_layout)
                .delete(owner_reset_layout),
        )
}

#[derive(Deserialize)]
struct Q {
    range: Option<String>,
    /// Owner route only: show this one server, as its staff see it.
    guild: Option<i64>,
    /// Only this kind, split by its cause (`feature`) instead of by kind: bans by who banned.
    kind: Option<String>,
    /// Only this cause (`automod`), split by kind: Auto Mod actions by type. A cause holds its parts:
    /// `automod` also counts `automod_heat`.
    feature: Option<String>,
}

/// What the counts are narrowed to: one kind (split by cause), one cause (split by kind), both
/// (one plain sum), or neither (everything, split by kind).
#[derive(Clone, Copy, Default)]
struct Pick<'a> {
    kind: Option<&'a str>,
    feature: Option<&'a str>,
}

impl<'a> Pick<'a> {
    fn of(kind: Option<&'a str>, feature: Option<&'a str>) -> Self {
        Pick { kind, feature }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Step {
    Hour,
    Day,
    Week,
    Month,
}

impl Step {
    fn name(self) -> &'static str {
        match self {
            Step::Hour => "hour",
            Step::Day => "day",
            Step::Week => "week",
            Step::Month => "month",
        }
    }
}

/// The bars of a range: the step and how many. The last bar holds now. `first` is the first day
/// with a count, for "all". Hours come from the detail rows (kept 90 days), so only 24 hours (and
/// 7 days for one server) use them; the rest reads the daily counts.
fn plan(
    range: &str,
    owner: bool,
    first: Option<NaiveDate>,
    today: NaiveDate,
) -> Result<(Step, usize), ApiError> {
    Ok(match range {
        "24h" => (Step::Hour, 24),
        // Hourly rows of every server over a week are too many at 100,000 servers.
        "7d" if owner => (Step::Day, 7),
        "7d" => (Step::Hour, 168),
        "30d" => (Step::Day, 30),
        "90d" => (Step::Day, 90),
        "365d" => (Step::Week, 52),
        "all" => {
            let f = first.unwrap_or(today);
            let n = (today.year() - f.year()) * 12 + today.month() as i32 - f.month() as i32 + 1;
            (Step::Month, (n.max(1) as usize).min(MAX_MONTHS))
        }
        _ => {
            return Err(ApiError::BadRequest(
                "range must be 24h, 7d, 30d, 90d, 365d or all".into(),
            ))
        }
    })
}

fn month_index(d: NaiveDate) -> i32 {
    d.year() * 12 + d.month0() as i32
}

/// The first day of the first bar, for the daily steps and months.
fn first_day(step: Step, n: usize, today: NaiveDate) -> NaiveDate {
    match step {
        Step::Week => today - Duration::days(7 * n as i64 - 1),
        Step::Month => {
            let m = month_index(today) - (n as i32 - 1);
            NaiveDate::from_ymd_opt(m.div_euclid(12), m.rem_euclid(12) as u32 + 1, 1).unwrap()
        }
        _ => today - Duration::days(n as i64 - 1),
    }
}

/// The bar a day falls in, or None before the first bar.
fn day_bar(step: Step, n: usize, today: NaiveDate, day: NaiveDate) -> Option<usize> {
    let back = match step {
        Step::Week => (today - day).num_days().div_euclid(7),
        Step::Month => (month_index(today) - month_index(day)) as i64,
        _ => (today - day).num_days(),
    };
    (back >= 0 && (back as usize) < n).then(|| n - 1 - back as usize)
}

/// One kind over the range.
#[derive(Default, serde::Serialize)]
struct Kind {
    /// Sum over the range; for a level the last value.
    total: i64,
    gauge: bool,
    /// Per bar, oldest first. Empty for a level in hourly bars.
    series: Vec<i64>,
    /// Sum per cause. Empty for a level.
    features: BTreeMap<String, i64>,
}

/// Rows of `(bar, kind, feature, n)` into the answer.
fn build(
    step: Step,
    n: usize,
    from: i64,
    rows: Vec<(usize, String, String, i64)>,
) -> serde_json::Value {
    let mut kinds: BTreeMap<String, Kind> = BTreeMap::new();
    for (i, kind, feature, c) in rows {
        let gauge = GAUGES.contains(&kind.as_str());
        let k = kinds.entry(kind).or_default();
        k.gauge = gauge;
        if gauge {
            // A level is one value per day: keep the last day of each bar (rows come oldest first).
            if k.series.is_empty() {
                k.series = vec![0; n];
            }
            k.series[i] = c;
            continue;
        }
        if k.series.is_empty() {
            k.series = vec![0; n];
        }
        k.series[i] += c;
        k.total += c;
        *k.features.entry(feature).or_default() += c;
    }
    for k in kinds.values_mut().filter(|k| k.gauge) {
        // A bar with no value holds the one before it.
        let mut last = 0;
        for v in k.series.iter_mut() {
            if *v == 0 {
                *v = last;
            }
            last = *v;
        }
        k.total = last;
    }
    json!({"step": step.name(), "bars": n, "from": from, "kinds": kinds})
}

fn range_of(q: &Q) -> &str {
    q.range.as_deref().unwrap_or("30d")
}

/// One server's counts, for everyone who can open the server's dashboard (owner decision
/// 2026-11-29); the server is the one in the path, checked against the login.
async fn server(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Query(q): Query<Q>,
) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    counts(
        &st,
        Some(guild),
        range_of(&q),
        Pick::of(q.kind.as_deref(), q.feature.as_deref()),
    )
    .await
    .map(Json)
}

/// The last events of one server, newest first, with the case they belong to.
async fn recent(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    type Event = (DateTime<Utc>, String, String, i64, Option<i32>);
    let rows: Vec<Event> = sqlx::query_as(
        "select at, kind, feature, n, case_no from stat_events
         where guild_id = $1 order by at desc, id desc limit $2",
    )
    .bind(guild)
    .bind(RECENT)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(at, kind, feature, n, case_no)| json!({
            "at": at, "kind": kind, "feature": feature, "n": n, "case_no": case_no,
        }))
        .collect::<Vec<_>>())))
}

/// The number of servers Brim is in, for a README badge: shields.io endpoint JSON, no login.
/// Only the number goes out. It is the last `servers_total` of the hourly fold, and the answer is
/// kept for a minute, so a visitor never makes a Discord call and makes at most one small read.
async fn servers_badge(State(st): State<AppState>) -> Res {
    let v = cached("badge:servers".into(), async {
        let n: Option<i64> = sqlx::query_scalar(
            "SELECT n FROM stat_daily_all WHERE kind = 'servers_total'
               AND day <= (now() AT TIME ZONE 'UTC')::date ORDER BY day DESC LIMIT 1",
        )
        .fetch_optional(&st.db)
        .await?;
        Ok(badge("servers", n))
    })
    .await?;
    Ok(Json(v))
}

/// A shields.io endpoint badge in the README colours: a dark label, the value in the Brim orange.
fn badge(label: &str, n: Option<i64>) -> serde_json::Value {
    json!({
        "schemaVersion": 1,
        "label": label,
        "message": n.map_or_else(|| "unknown".to_string(), |n| n.to_string()),
        "color": "f07f22",
        "labelColor": "232326",
    })
}

/// All servers over a range is a big read: the same answer is kept for a minute, whoever asks
/// (only the bot owner reads it). A bad range is refused before the cache, so the keys are few;
/// the guild ones are bounded by the size cap.
async fn cached(
    key: String,
    read: impl std::future::Future<Output = Result<serde_json::Value, ApiError>>,
) -> Result<serde_json::Value, ApiError> {
    static CACHE: std::sync::Mutex<
        Option<BTreeMap<String, (std::time::Instant, serde_json::Value)>>,
    > = std::sync::Mutex::new(None);
    let kept = CACHE
        .lock()
        .unwrap()
        .as_ref()
        .and_then(|m| m.get(&key))
        .filter(|(at, _)| at.elapsed().as_secs() < 60)
        .map(|(_, v)| v.clone());
    if let Some(v) = kept {
        return Ok(v);
    }
    let out = read.await?;
    let mut c = CACHE.lock().unwrap();
    let m = c.get_or_insert_with(Default::default);
    if m.len() > 256 {
        m.clear();
    }
    m.insert(key, (std::time::Instant::now(), out.clone()));
    Ok(out)
}

/// All servers together, only for the bot owner; with `guild`, one server as its staff see it.
/// Counts and server names only, never members.
async fn owner(State(st): State<AppState>, s: Sess, Query(q): Query<Q>) -> Res {
    only_bot_owner(&st, &s).await?;
    let key = format!(
        "get/{}/{:?}/{:?}/{:?}",
        range_of(&q),
        q.guild,
        q.kind,
        q.feature
    );
    let read = async {
        let mut out = counts(
            &st,
            q.guild,
            range_of(&q),
            Pick::of(q.kind.as_deref(), q.feature.as_deref()),
        )
        .await?;
        if q.guild.is_none() {
            out["top"] = top(&st, range_of(&q)).await?;
        }
        Ok(out)
    };
    cached(key, read).await.map(Json)
}

#[derive(Deserialize)]
struct OwnerAsk {
    /// One server as its staff see it; none is all servers.
    guild: Option<i64>,
    cards: Vec<Card>,
}

/// The bot owner's page in one call: one answer per card (all servers, or `guild`), the kinds
/// ever counted there, and, for all servers, the most active servers of the last 30 days. Each
/// answer comes from the same one-minute cache as `/api/stats`.
async fn owner_batch(State(st): State<AppState>, s: Sess, Json(ask): Json<OwnerAsk>) -> Res {
    only_bot_owner(&st, &s).await?;
    if ask.cards.len() > BATCH {
        return Err(ApiError::BadRequest("too many cards in one call".into()));
    }
    let mut out = Vec::with_capacity(ask.cards.len());
    for c in &ask.cards {
        let range = c.range.as_deref().unwrap_or("30d");
        let key = format!("card/{range}/{:?}/{:?}/{:?}", ask.guild, c.kind, c.feature);
        let pick = Pick::of(c.kind.as_deref(), c.feature.as_deref());
        out.push(
            match cached(key, counts(&st, ask.guild, range, pick)).await {
                Ok(v) => v,
                Err(ApiError::BadRequest(m)) => json!({ "error": m }),
                Err(e) => return Err(e),
            },
        );
    }
    // Folded days only: a kind first counted today shows from tomorrow, which keeps this one
    // small read off the per-server table of every server.
    let ever = cached(format!("ever/{:?}", ask.guild), async {
        let kinds: Vec<String> = match ask.guild {
            Some(g) => {
                sqlx::query_scalar(
                    "select distinct kind from stat_daily where guild_id = $1 order by 1",
                )
                .bind(g)
                .fetch_all(&st.db)
                .await?
            }
            None => {
                sqlx::query_scalar("select distinct kind from stat_daily_all order by 1")
                    .fetch_all(&st.db)
                    .await?
            }
        };
        Ok(json!(kinds))
    })
    .await?;
    let top = match ask.guild {
        None => Some(cached("top/30d".into(), top(&st, "30d")).await?),
        Some(_) => None,
    };
    Ok(Json(json!({ "cards": out, "ever": ever, "top": top })))
}

/// The counts of one server (`Some`) or of all servers (`None`) over a range.
async fn counts(
    st: &AppState,
    guild: Option<i64>,
    range: &str,
    pick: Pick<'_>,
) -> Result<serde_json::Value, ApiError> {
    // A level has one value a day: it has no causes to split by.
    if pick.kind.is_some_and(|k| GAUGES.contains(&k)) {
        return Err(ApiError::BadRequest("a level cannot be split".into()));
    }
    // With a kind, each cause is a series: the kind field of a row becomes its feature.
    let split = |rows: Vec<(usize, String, String, i64)>| -> Vec<(usize, String, String, i64)> {
        if pick.kind.is_some() {
            rows.into_iter()
                .map(|(i, _, f, c)| (i, f.clone(), f, c))
                .collect()
        } else {
            rows
        }
    };
    let now = Utc::now();
    let today = now.date_naive();
    let first: Option<NaiveDate> = if range == "all" {
        match guild {
            Some(g) => {
                sqlx::query_scalar("select min(day) from stat_daily where guild_id = $1")
                    .bind(g)
                    .fetch_one(&st.db)
                    .await?
            }
            None => {
                sqlx::query_scalar("select min(day) from stat_daily_all")
                    .fetch_one(&st.db)
                    .await?
            }
        }
    } else {
        None
    };
    let (step, n) = plan(range, guild.is_none(), first, today)?;
    let gauges: Vec<String> = GAUGES.iter().map(|g| g.to_string()).collect();
    if step == Step::Hour {
        let top = now
            .date_naive()
            .and_hms_opt(now.hour(), 0, 0)
            .unwrap()
            .and_utc();
        let start = top - Duration::hours(n as i64 - 1);
        let hours: Vec<(DateTime<Utc>, String, String, i64)> = if let Some(g) = guild {
            sqlx::query_as(
                "select date_trunc('hour', at), kind, feature, sum(n)::bigint from stat_events
                 where guild_id = $1 and at >= $2 and kind <> all($3) and ($4::text is null or kind = $4)
                   and ($5::text is null or (feature = $5 or starts_with(feature, $5 || '_'))) group by 1, 2, 3",
            )
            .bind(g)
            .bind(start)
            .bind(&gauges)
            .bind(pick.kind)
            .bind(pick.feature)
            .fetch_all(&st.db)
            .await?
        } else {
            sqlx::query_as(
                "select date_trunc('hour', at), kind, feature, sum(n)::bigint from stat_events
                 where at >= $1 and kind <> all($2) and ($3::text is null or kind = $3)
                   and ($4::text is null or (feature = $4 or starts_with(feature, $4 || '_'))) group by 1, 2, 3",
            )
            .bind(start)
            .bind(&gauges)
            .bind(pick.kind)
            .bind(pick.feature)
            .fetch_all(&st.db)
            .await?
        };
        let mut rows: Vec<_> = hours
            .into_iter()
            .filter_map(|(h, k, f, c)| {
                let i = (h - start).num_hours();
                (0..n as i64).contains(&i).then_some((i as usize, k, f, c))
            })
            .collect();
        // The levels (members, servers) come from the days, one bar for the whole range.
        let lv = if pick.kind.is_some() || pick.feature.is_some() {
            vec![]
        } else {
            days(st, guild, today - Duration::days(1), true, Pick::default()).await?
        };
        rows.extend(lv.into_iter().map(|(day, k, f, c)| {
            (
                if day == today {
                    n - 1
                } else {
                    n.saturating_sub(2)
                },
                k,
                f,
                c,
            )
        }));
        let mut out = build(step, n, start.timestamp(), split(rows));
        // Hourly bars of a level say nothing: only its latest value stays.
        for k in out["kinds"]
            .as_object_mut()
            .into_iter()
            .flat_map(|m| m.values_mut())
        {
            if k["gauge"] == true {
                k["series"] = json!([]);
            }
        }
        return Ok(out);
    }
    let from = first_day(step, n, today);
    let rows = days(st, guild, from, false, pick)
        .await?
        .into_iter()
        .filter_map(|(day, k, f, c)| day_bar(step, n, today, day).map(|i| (i, k, f, c)))
        .collect();
    let at = Utc.from_utc_datetime(&from.and_hms_opt(0, 0, 0).unwrap());
    Ok(build(step, n, at.timestamp(), split(rows)))
}

/// Daily counts from `from` on, oldest day first: `(day, kind, feature, n)`. `levels_only` reads
/// just the levels. For all servers: the owner totals, plus the days the hourly fold has not
/// added yet (`stat_folded`).
async fn days(
    st: &AppState,
    guild: Option<i64>,
    from: NaiveDate,
    levels_only: bool,
    pick: Pick<'_>,
) -> Result<Vec<(NaiveDate, String, String, i64)>, ApiError> {
    let levels: Vec<String> = GAUGES.iter().map(|g| g.to_string()).collect();
    // `$3` false: every kind. True: only the levels.
    let rows = match guild {
        Some(g) => {
            sqlx::query_as(
                "select day, kind, feature, n from stat_daily
                 where guild_id = $1 and day >= $2 and (not $3 or kind = any($4))
                   and ($5::text is null or kind = $5) and ($6::text is null or (feature = $6 or starts_with(feature, $6 || '_')))
                 order by day",
            )
            .bind(g)
            .bind(from)
            .bind(levels_only)
            .bind(&levels)
            .bind(pick.kind)
            .bind(pick.feature)
            .fetch_all(&st.db)
            .await?
        }
        None => {
            sqlx::query_as(
                "select day, kind, feature, sum(n)::bigint from (
                     select day, kind, feature, n from stat_daily_all where day >= $1
                     union all
                     select d.day, d.kind, d.feature, d.n from stat_daily d, stat_folded f
                     where d.day >= $1 and d.day > f.day) t
                 where (not $2 or kind = any($3)) and ($4::text is null or kind = $4)
                   and ($5::text is null or (feature = $5 or starts_with(feature, $5 || '_')))
                 group by day, kind, feature order by day",
            )
            .bind(from)
            .bind(levels_only)
            .bind(&levels)
            .bind(pick.kind)
            .bind(pick.feature)
            .fetch_all(&st.db)
            .await?
        }
    };
    Ok(rows)
}

/// The most active servers of the last days (at most [`TOP_DAYS`]): name, members and count.
async fn top(st: &AppState, range: &str) -> Result<serde_json::Value, ApiError> {
    let days = match range {
        // Yesterday and today, so it is never just the minutes since midnight.
        "24h" => 2,
        "7d" => 7,
        _ => TOP_DAYS,
    };
    let from = Utc::now().date_naive() - Duration::days(days - 1);
    let levels: Vec<String> = GAUGES.iter().map(|g| g.to_string()).collect();
    let rows: Vec<(i64, i64, Option<i64>)> = sqlx::query_as(
        "select d.guild_id, sum(d.n)::bigint t, (select n from stat_members m where m.guild_id = d.guild_id)
         from stat_daily d where d.day >= $1 and d.kind <> all($2)
           and d.kind not like 'member\\_%' and d.kind not like 'server\\_%'
         group by d.guild_id order by t desc, d.guild_id limit $3",
    )
    .bind(from)
    .bind(&levels)
    .bind(TOP)
    .fetch_all(&st.db)
    .await?;
    // The names all at once: up to TOP Discord reads.
    let names: Vec<_> = rows
        .iter()
        .map(|&(g, ..)| {
            let st = st.clone();
            tokio::spawn(async move { st.discord.guild_name(g).await })
        })
        .collect();
    let mut out = vec![];
    for ((g, n, members), name) in rows.into_iter().zip(names) {
        // A server the bot has left has no name any more.
        let name = name.await?.ok().flatten();
        out.push(json!({"guild_id": g.to_string(), "name": name, "members": members, "n": n}));
    }
    Ok(json!({"days": days, "servers": out}))
}

/// Most cards one batch asks for (a page holds 24 of its own and the premade ones).
const BATCH: usize = 60;

#[derive(Deserialize)]
struct Ask {
    cards: Vec<Card>,
}

#[derive(Deserialize)]
struct Card {
    range: Option<String>,
    kind: Option<String>,
    feature: Option<String>,
}

/// All cards of a page in one call: one login check, and one answer per card in the same order
/// (a card that cannot be answered says why, it does not fail the others). `ever` lists the
/// kinds this server ever counted, so the page can hide a premade card that has nothing yet.
async fn batch(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(ask): Json<Ask>,
) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    if ask.cards.len() > BATCH {
        return Err(ApiError::BadRequest("too many cards in one call".into()));
    }
    let mut out = Vec::with_capacity(ask.cards.len());
    for c in &ask.cards {
        let range = c.range.as_deref().unwrap_or("30d");
        let pick = Pick::of(c.kind.as_deref(), c.feature.as_deref());
        out.push(match counts(&st, Some(guild), range, pick).await {
            Ok(v) => v,
            Err(ApiError::BadRequest(m)) => json!({ "error": m }),
            Err(e) => return Err(e),
        });
    }
    let ever: Vec<String> =
        sqlx::query_scalar("select distinct kind from stat_daily where guild_id = $1 order by 1")
            .bind(guild)
            .fetch_all(&st.db)
            .await?;
    Ok(Json(json!({ "cards": out, "ever": ever })))
}

/// The layout of a server's page: only the choices, never a count.
async fn layout(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    read_layout(&st, guild).await
}

/// Trusted Admins and above change the cards (owner decision 2026-11-29); a view change, so no
/// 2FA step-up.
async fn save_layout(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(v): Json<serde_json::Value>,
) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    write_layout(&st, guild, v).await
}

/// Back to the premade cards: the row goes.
async fn reset_layout(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Admin, false).await?;
    drop_layout(&st, guild).await
}

async fn owner_layout(State(st): State<AppState>, s: Sess) -> Res {
    only_bot_owner(&st, &s).await?;
    read_layout(&st, 0).await
}

async fn owner_save_layout(
    State(st): State<AppState>,
    s: Sess,
    Json(v): Json<serde_json::Value>,
) -> Res {
    only_bot_owner(&st, &s).await?;
    write_layout(&st, 0, v).await
}

async fn owner_reset_layout(State(st): State<AppState>, s: Sess) -> Res {
    only_bot_owner(&st, &s).await?;
    drop_layout(&st, 0).await
}

async fn only_bot_owner(st: &AppState, s: &Sess) -> Result<(), ApiError> {
    if is_bot_owner(st, s).await {
        Ok(())
    } else {
        Err(ApiError::Forbidden("only the bot owner sees all servers"))
    }
}

/// `{}` when nothing is saved: the page then shows the premade cards.
async fn read_layout(st: &AppState, scope: i64) -> Res {
    let row: Option<serde_json::Value> =
        sqlx::query_scalar("select cards from stat_layout where guild_id = $1")
            .bind(scope)
            .fetch_optional(&st.db)
            .await?;
    Ok(Json(row.unwrap_or_else(|| json!({}))))
}

async fn write_layout(st: &AppState, scope: i64, v: serde_json::Value) -> Res {
    check_layout(&v)?;
    sqlx::query(
        "insert into stat_layout (guild_id, cards) values ($1, $2)
         on conflict (guild_id) do update set cards = excluded.cards, changed_at = now()",
    )
    .bind(scope)
    .bind(&v)
    .execute(&st.db)
    .await?;
    Ok(Json(v))
}

async fn drop_layout(st: &AppState, scope: i64) -> Res {
    sqlx::query("delete from stat_layout where guild_id = $1")
        .bind(scope)
        .execute(&st.db)
        .await?;
    Ok(Json(json!({})))
}

/// Most cards a person adds, and the longest lists of ids and ranges, kept small on purpose.
const CUSTOM_CARDS: usize = 24;
const LAYOUT_BYTES: usize = 8000;
const TITLE_CHARS: usize = 60;
const RANGES: [&str; 6] = ["24h", "7d", "30d", "90d", "365d", "all"];

/// The shape of an id, a topic or a cause: a short lower-case name, as the counts use.
fn name_ok(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 40
        && s.starts_with(|c: char| c.is_ascii_lowercase())
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

fn bad(m: &str) -> ApiError {
    ApiError::BadRequest(format!("layout: {m}"))
}

/// `{custom: [card], order: [id], hidden: [id]}` and nothing else. The topics and graphs are the
/// page's own lists (a renamed kind shows "No longer counted"), so only the shapes are checked.
fn check_layout(v: &serde_json::Value) -> Result<(), ApiError> {
    let o = v.as_object().ok_or_else(|| bad("an object"))?;
    if o.keys()
        .any(|k| !["custom", "order", "hidden"].contains(&k.as_str()))
    {
        return Err(bad("unknown field"));
    }
    if v.to_string().len() > LAYOUT_BYTES {
        return Err(bad("too big"));
    }
    let list = |k: &str, max: usize| -> Result<Vec<&serde_json::Value>, ApiError> {
        match o.get(k) {
            None => Ok(vec![]),
            Some(a) => {
                let a = a.as_array().filter(|a| a.len() <= max);
                Ok(a.ok_or_else(|| bad(&format!("{k} is not a short list")))?
                    .iter()
                    .collect())
            }
        }
    };
    for k in ["order", "hidden"] {
        for id in list(k, 100)? {
            if !id.as_str().is_some_and(name_ok) {
                return Err(bad(&format!("{k} holds a bad id")));
            }
        }
    }
    let mut ids = vec![];
    for c in list("custom", CUSTOM_CARDS)? {
        let c = c.as_object().ok_or_else(|| bad("a card is an object"))?;
        const FIELDS: [&str; 7] = ["id", "title", "topic", "cause", "shown", "graph", "range"];
        if c.keys().any(|k| !FIELDS.contains(&k.as_str())) {
            return Err(bad("unknown card field"));
        }
        let text = |k: &str| c.get(k).and_then(|x| x.as_str());
        let one_of = |k: &str, ok: &[&str]| text(k).is_some_and(|x| ok.contains(&x));
        let id = text("id")
            .filter(|i| name_ok(i))
            .ok_or_else(|| bad("a card id"))?;
        if ids.contains(&id) {
            return Err(bad("a card id twice"));
        }
        ids.push(id);
        let title = text("title").ok_or_else(|| bad("a card title"))?;
        if title.trim().is_empty()
            || title.chars().count() > TITLE_CHARS
            || title.chars().any(|ch| ch.is_control())
        {
            return Err(bad("a card title"));
        }
        if !text("topic").is_some_and(name_ok)
            || c.get("cause")
                .is_some_and(|x| !x.is_null() && !x.as_str().is_some_and(name_ok))
            || !one_of("shown", &["sum", "split"])
            || !one_of("graph", &["bars", "line", "pie"])
            || !one_of("range", &RANGES)
        {
            return Err(bad("a card field"));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "stats/tests.rs"]
mod tests;
