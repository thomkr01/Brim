//! Raider List: the bot owner's review (queue, listed entries, appeals and the decisions), the server
//! owner's Report button on a case, and a listed user's own appeal page. Nothing here bans or unbans:
//! a decision queues a `raider_check` or `raider_lift` job for the bot in the same transaction as the
//! status change, so the bot's exemptions and checks apply to dashboard decisions too.
use crate::{api::Res, auth::Sess, ApiError, AppState};
use axum::{
    extract::{Path, Query, State},
    routing::{get, post},
    Json, Router,
};
use brim_core::{jobs, limits};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::HashMap;

type At = chrono::DateTime<chrono::Utc>;

const NOTE_MAX: usize = 200;
const APPEAL_MAX: usize = 1000;
const APPEAL_WAIT_DAYS: i32 = 30;
/// Evidence rows shown per entry; the newest ones.
const EVIDENCE_SHOWN: i64 = 25;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/raiders/queue", get(queue))
        .route("/api/raiders/listed", get(listed))
        .route("/api/raiders/appeals", get(appeals))
        .route("/api/raiders/appeals/{id}/{decision}", post(appeal::decide))
        .route("/api/raiders/{user}/{decision}", post(decide))
        .route(
            "/api/raider-appeal",
            get(appeal::my_entry).post(appeal::my_appeal),
        )
        .route(
            "/api/guilds/{guild}/cases/{no}/raider_report",
            post(report::report),
        )
}

/// Every review route: the bot owner only, and a fresh 2FA step-up for every write.
async fn bot_owner(st: &AppState, s: &Sess, step_up: bool) -> Result<(), ApiError> {
    if !crate::update::is_bot_owner(st, s).await {
        return Err(ApiError::Forbidden(
            "only the bot owner can review the Raider List",
        ));
    }
    if step_up && !s.stepped_up {
        return Err(ApiError::StepUp);
    }
    Ok(())
}

fn bad(m: impl Into<String>) -> ApiError {
    ApiError::BadRequest(m.into())
}

fn category(c: &str) -> Result<(), ApiError> {
    if ["nuke", "raid", "scam", "spam"].contains(&c) {
        Ok(())
    } else {
        Err(bad("category must be nuke, raid, scam or spam"))
    }
}

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    page: i64,
    #[serde(default)]
    q: String,
}

/// When a Discord id was made (its snowflake time), as RFC 3339.
fn id_time(id: i64) -> Option<String> {
    let ms = (id >> 22) + 1_420_070_400_000;
    chrono::DateTime::from_timestamp_millis(ms).map(|t| t.to_rfc3339())
}

/// Discord reads of one page that run at once.
const READS: usize = 8;

/// The user (name, avatar, account age), every shown evidence row with its server's name and size,
/// and the number of distinct server owners, for each of `users`.
async fn describe(st: &AppState, users: &[i64]) -> Result<HashMap<i64, Value>, ApiError> {
    type Ev = (i64, i64, i64, String, String, Value, At, Option<String>);
    let rows: Vec<Ev> = sqlx::query_as(
        "select user_id, source_guild, source_owner, kind, ref, detail, created_at, note from (
            select *, row_number() over (partition by user_id order by created_at desc, id desc) n
            from raider_evidence where user_id = any($1)) e
         where n <= $2 order by user_id, created_at desc, id desc",
    )
    .bind(users)
    .bind(EVIDENCE_SHOWN)
    .fetch_all(&st.db)
    .await?;
    let counts: Vec<(i64, i64, i64)> = sqlx::query_as(
        "select user_id, count(distinct source_owner), count(*) from raider_evidence
         where user_id = any($1) group by user_id",
    )
    .bind(users)
    .fetch_all(&st.db)
    .await?;
    // Reads go side by side, a few at a time: the page waits for the slowest, not for the sum.
    let mut guilds: Vec<i64> = rows.iter().map(|r| r.1).collect();
    guilds.sort_unstable();
    guilds.dedup();
    let mut servers = HashMap::new();
    for chunk in guilds.chunks(READS) {
        let mut set = tokio::task::JoinSet::new();
        for &g in chunk {
            let st = st.clone();
            set.spawn(async move { (g, st.discord.guild_size(g).await) });
        }
        for (g, size) in set.join_all().await {
            servers.insert(g, size?.unwrap_or_else(|| (g.to_string(), 0)));
        }
    }
    let mut who_is = HashMap::new();
    for chunk in users.chunks(READS) {
        let mut set = tokio::task::JoinSet::new();
        for &u in chunk {
            let st = st.clone();
            set.spawn(async move { (u, st.discord.user(u).await) });
        }
        for (u, who) in set.join_all().await {
            who_is.insert(u, who?.unwrap_or(Value::Null));
        }
    }
    let mut out = HashMap::new();
    for &u in users {
        let who = &who_is[&u];
        let evidence: Vec<Value> = rows
            .iter()
            .filter(|r| r.0 == u)
            .map(|(_, g, _, kind, r, detail, at, note)| {
                let (name, members) = &servers[g];
                // The reporter's raw words: the page shows them as text, never as HTML.
                json!({"server_id": g.to_string(), "server": name, "members": members, "kind": kind,
                    "case_no": detail["case_no"], "ref": r, "detail": detail, "at": at, "note": note})
            })
            .collect();
        let (owners, total) = counts
            .iter()
            .find(|c| c.0 == u)
            .map_or((0, 0), |c| (c.1, c.2));
        out.insert(
            u,
            json!({
                "name": who["global_name"].as_str().or(who["username"].as_str()),
                "username": who["username"], "avatar": who["avatar"], "bot": who["bot"] == true,
                "created_at": id_time(u), "evidence": evidence, "evidence_total": total, "owners": owners,
            }),
        );
    }
    Ok(out)
}

/// Pending entries and automatic listings the bot owner has not verified yet (these first), then by
/// the number of distinct owners and the newest evidence.
async fn queue(State(st): State<AppState>, s: Sess, Query(p): Query<Page>) -> Res {
    bot_owner(&st, &s, false).await?;
    let rows: Vec<(i64, String, String, bool, At)> = sqlx::query_as(
        "select r.user_id, r.status, r.category, r.verified, r.created_at from raiders r
         where r.status = 'pending' or (r.status = 'confirmed' and not r.verified)
         order by r.status = 'confirmed' desc,
            (select count(distinct source_owner) from raider_evidence e where e.user_id = r.user_id) desc,
            (select max(created_at) from raider_evidence e where e.user_id = r.user_id) desc nulls last,
            r.user_id
         limit 50 offset $1",
    )
    .bind(crate::records::offset(p.page))
    .fetch_all(&st.db)
    .await?;
    let ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
    let mut info = describe(&st, &ids).await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(u, status, category, verified, at)| {
            let mut v = info.remove(&u).unwrap_or_default();
            v["user_id"] = json!(u.to_string());
            v["status"] = json!(status);
            v["category"] = json!(category);
            v["verified"] = json!(verified);
            v["listed_at"] = json!(at);
            v
        })
        .collect::<Vec<_>>())))
}

/// Confirmed entries, newest change first; `q` matches the user id or the public note.
async fn listed(State(st): State<AppState>, s: Sess, Query(p): Query<Page>) -> Res {
    bot_owner(&st, &s, false).await?;
    type Row = (
        String,
        String,
        bool,
        String,
        Option<At>,
        Option<At>,
        At,
        i64,
        i64,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "select r.user_id::text, r.category, r.verified, r.public_note, r.reviewed_at, r.expires_at, r.updated_at,
            (select count(*) from raider_evidence e where e.user_id = r.user_id),
            (select count(distinct source_owner) from raider_evidence e where e.user_id = r.user_id)
         from raiders r
         where r.status = 'confirmed'
           and ($1 = '' or r.user_id::text = $1 or r.public_note ilike '%' || $1 || '%')
         order by r.updated_at desc, r.user_id limit 50 offset $2",
    )
    .bind(p.q.trim())
    .bind(crate::records::offset(p.page))
    .fetch_all(&st.db)
    .await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(u, category, verified, note, reviewed, expires, at, evidence, owners)| json!({
            "user_id": u, "category": category, "verified": verified, "public_note": note,
            "reviewed_at": reviewed, "expires_at": expires, "updated_at": at, "evidence": evidence, "owners": owners
        }))
        .collect::<Vec<_>>())))
}

/// Open appeals, oldest first, next to the entry and its evidence.
async fn appeals(State(st): State<AppState>, s: Sess, Query(p): Query<Page>) -> Res {
    bot_owner(&st, &s, false).await?;
    type Row = (
        i64,
        i64,
        String,
        At,
        Option<String>,
        Option<String>,
        Option<String>,
    );
    let rows: Vec<Row> = sqlx::query_as(
        "select a.id, a.user_id, a.text, a.created_at, r.status, r.category, r.public_note
         from raider_appeals a left join raiders r on r.user_id = a.user_id
         where a.status = 'open' order by a.created_at, a.id limit 50 offset $1",
    )
    .bind(crate::records::offset(p.page))
    .fetch_all(&st.db)
    .await?;
    let ids: Vec<i64> = rows.iter().map(|r| r.1).collect();
    let info = describe(&st, &ids).await?;
    Ok(Json(json!(rows
        .into_iter()
        .map(|(id, u, text, at, status, category, note)| {
            let mut v = info.get(&u).cloned().unwrap_or_default();
            v["id"] = json!(id);
            v["user_id"] = json!(u.to_string());
            v["text"] = json!(text);
            v["at"] = json!(at);
            v["status"] = json!(status);
            v["category"] = json!(category);
            v["public_note"] = json!(note);
            v
        })
        .collect::<Vec<_>>())))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Decision {
    category: String,
    note: String,
}

/// A fan-out job of a decision; `by` is the bot owner who made it, checked again when it runs.
fn job(user: i64, by: i64) -> Value {
    json!({"user": user.to_string(), "by": by.to_string()})
}

/// The bot DMs `to` this text (`raider_notify`), queued with the decision so it is sent only if the
/// decision commits.
async fn notify(tx: &mut sqlx::PgConnection, to: i64, text: String) -> Result<(), ApiError> {
    let p = json!({"user": to.to_string(), "text": text});
    jobs::enqueue(&mut *tx, 0, "raider_notify", p, now()).await?;
    Ok(())
}

/// Ends each security alert to the bot owner (owner decision 2026-11-17) when the dashboard has no public
/// https address for the Secure my account button (a local run).
const NOT_YOU: &str =
    "Not you? Someone may have your Discord account or dashboard login: follow \"Stolen Discord account\" in DEPLOY.md now.";
/// The same line above the Secure my account button (owner decision 2026-11-20).
const NOT_YOU_PRESS: &str =
    "Not you? Someone may have your Discord account or dashboard login. Press Secure my account now.";

/// The Secure my account page, for the button on each security alert. None on a local http run:
/// Discord needs a public link.
fn secure_url() -> Option<String> {
    let base = std::env::var("DASHBOARD_URL").ok()?;
    let url = format!("{}/#/secure-account", base.trim_end_matches('/'));
    // A link Discord refuses would drop the whole alert DM (a 4xx is not retried).
    let ok = base.starts_with("https://") && url.len() <= 512 && reqwest::Url::parse(&url).is_ok();
    ok.then_some(url)
}

/// The `raider_notify` job of a security alert: `what`, a blank line, then the stolen account line
/// as Discord subtext (`-# `: small and grey, works in an embed description), and the button's
/// link (`secure_url`) for the bot.
fn alert_job(to: i64, what: &str, fixed: Option<&str>) -> Value {
    let url = secure_url();
    let line = if url.is_some() {
        NOT_YOU_PRESS
    } else {
        NOT_YOU
    };
    json!({"user": to.to_string(), "text": format!("{what}\n\n-# {} {line}", brim_logging::emoji::FINGERPRINT), "fixed": fixed, "secure_url": url})
}

/// A security alert DM to the bot owner (owner decision 2026-11-17): `what` plus the stolen account line,
/// fixed in code in its own embed (`fixed` names its title on the bot). Never an editable entry and
/// not on the Bot messages page (owner decision 2026-11-20), so nobody can blank or rewrite it. A bot build
/// without `fixed` sends `text` in the Raider List entry. Queued like `notify`, so it outlives the
/// restart an update causes.
pub(crate) async fn alert_owner(
    db: impl sqlx::PgExecutor<'_>,
    owner: i64,
    fixed: &str,
    what: &str,
) -> Result<(), ApiError> {
    jobs::enqueue(
        db,
        0,
        "raider_notify",
        alert_job(owner, what, Some(fixed)),
        now(),
    )
    .await?;
    Ok(())
}

/// The update alert: build, who started it (mention and user ID), back in about a minute.
pub(crate) async fn alert_update(
    db: impl sqlx::PgExecutor<'_>,
    owner: i64,
    build: &str,
) -> Result<(), ApiError> {
    let what = format!(
        "{} Brim is updating to build **{build}**, started on the dashboard by <@{owner}> ({owner}). It is back in about a minute.",
        brim_logging::emoji::REFRESH
    );
    alert_owner(db, owner, "update", &what).await
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

async fn review(
    tx: &mut sqlx::PgConnection,
    actor: i64,
    user: i64,
    from: Option<&str>,
    to: &str,
    note: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "insert into raider_reviews (actor, user_id, from_status, to_status, note) values ($1, $2, $3, $4, $5)",
    )
    .bind(actor)
    .bind(user)
    .bind(from)
    .bind(to)
    .bind(note)
    .execute(tx)
    .await?;
    Ok(())
}

const CHANGED: ApiError = ApiError::Busy("this entry changed since the page loaded; reload it");

/// Confirm, Verify, Reject or Remove one entry. The status change, its review row and the bot's job
/// commit together, or not at all.
async fn decide(
    State(st): State<AppState>,
    s: Sess,
    Path((user, what)): Path<(i64, String)>,
    Json(b): Json<Decision>,
) -> Res {
    bot_owner(&st, &s, true).await?;
    // Staff typed or picked this ID: a kept entry of a deleted person matches it again.
    brim_core::persondata::return_person(&st.db, user).await?;
    let mut tx = st.db.begin().await?;
    let cur: Option<(String, bool)> =
        sqlx::query_as("select status, verified from raiders where user_id = $1 for update")
            .bind(user)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((from, verified)) = cur else {
        return Err(ApiError::NotFound);
    };
    let ok = |want: bool| if want { Ok(()) } else { Err(CHANGED) };
    let set = |to: &'static str| {
        sqlx::query(
            "update raiders set status = $2, reviewed_by = $3, reviewed_at = now(), updated_at = now() where user_id = $1",
        )
        .bind(user)
        .bind(to)
        .bind(s.user_id)
    };
    let (to, note) = match what.as_str() {
        // An automatic listing can be confirmed too, to set its category and note.
        "confirm" => {
            ok(from == "pending" || (from == "confirmed" && !verified))?;
            category(&b.category)?;
            let note = b.note.trim();
            if note.chars().count() > NOTE_MAX {
                return Err(bad(format!(
                    "the public note is longer than {NOTE_MAX} characters"
                )));
            }
            // A scam listing ends by itself after its last evidence (often a hacked account).
            sqlx::query(
                "update raiders set status = 'confirmed', verified = true, category = $2, public_note = $3,
                    reviewed_by = $4, reviewed_at = now(), updated_at = now(),
                    expires_at = case when $2 = 'scam' then greatest(
                        (select max(created_at) from raider_evidence where user_id = $1), now()) + make_interval(days => $5) end
                 where user_id = $1",
            )
            .bind(user)
            .bind(&b.category)
            .bind(note)
            .bind(s.user_id)
            .bind(limits::RAIDER_SCAM_DAYS as i32)
            .execute(&mut *tx)
            .await?;
            jobs::enqueue(&mut *tx, 0, "raider_check", job(user, s.user_id), now()).await?;
            ("confirmed", note.to_string())
        }
        "verify" => {
            ok(from == "confirmed" && !verified)?;
            sqlx::query(
                "update raiders set verified = true, reviewed_by = $2, reviewed_at = now(), updated_at = now() where user_id = $1",
            )
            .bind(user)
            .bind(s.user_id)
            .execute(&mut *tx)
            .await?;
            ("confirmed", "verified".to_string())
        }
        "reject" => {
            ok(from == "pending")?;
            set("rejected").execute(&mut *tx).await?;
            ("rejected", String::new())
        }
        "remove" => {
            ok(from == "confirmed")?;
            set("removed").execute(&mut *tx).await?;
            brim_core::raiders::close_appeals(&mut *tx, user, s.user_id).await?;
            jobs::enqueue(&mut *tx, 0, "raider_lift", job(user, s.user_id), now()).await?;
            ("removed", String::new())
        }
        _ => return Err(ApiError::NotFound),
    };
    review(&mut tx, s.user_id, user, Some(&from), to, &note).await?;
    // The bot owner's log of the decisions that change who is enforced.
    // Verify makes an automatic listing act like a confirmed one, so it is logged and alerted too.
    if matches!(what.as_str(), "confirm" | "verify" | "remove") {
        let text = format!(
            "Raider List log: <@{user}> ({user}) is now {to}{}, by <@{}>.",
            if what == "verify" {
                " and verified"
            } else {
                ""
            },
            s.user_id
        );
        // A confirm or verify acts in every server that uses the list, so it is also a security
        // alert, still in the editable Raider List entry (no `fixed`, owner decision 11-20).
        if what == "remove" {
            notify(&mut tx, s.user_id, text).await?;
        } else {
            let p = alert_job(s.user_id, &text, None);
            jobs::enqueue(&mut *tx, 0, "raider_notify", p, now()).await?;
        }
    }
    tx.commit().await?;
    Ok(Json(json!({"ok": true, "status": to})))
}

mod appeal;
mod report;
#[cfg(test)]
mod tests;

/// Speed: the raider review reads servers and users from Discord (run on request).
#[cfg(test)]
mod speed {
    use super::*;
    use crate::speed_tests::{discord, serve, state, Mock};
    use std::{
        sync::Arc,
        time::{Duration, Instant},
    };

    #[tokio::test]
    #[ignore]
    async fn review_of_50_users_in_20_servers() {
        let base = 9_720_000_000_000i64 + std::process::id() as i64 * 1000;
        let mock = Arc::new(Mock {
            delay: Duration::from_millis(30),
            slow: vec![],
            hits: Default::default(),
            user_guilds: vec![],
            bot_guilds: vec![],
            channel_guild: 0,
        });
        let api = serve(mock.clone()).await;
        let Some((mut st, _)) = state(api.clone()).await else {
            return;
        };
        st.discord = discord(api);
        let users: Vec<i64> = (0..50).map(|i| base + i).collect();
        sqlx::query("delete from raider_evidence where user_id between $1 and $1 + 99")
            .bind(base)
            .execute(&st.db)
            .await
            .unwrap();
        for (i, u) in users.iter().enumerate() {
            for k in 0..3i64 {
                let g = base + 500 + (i as i64 + k * 7) % 20;
                sqlx::query("insert into raider_evidence (user_id, source_guild, source_owner, kind, ref, detail) values ($1, $2, $3, 'auto_raid', $4, '{}')")
                    .bind(u).bind(g).bind(g + 9000).bind(format!("r{k}")).execute(&st.db).await.unwrap();
            }
        }
        let start = Instant::now();
        let out = describe(&st, &users).await.unwrap();
        eprintln!(
            "RAIDER REVIEW 50 users, 20 servers: {:?}; users described {}; Discord {:?}",
            start.elapsed(),
            out.len(),
            mock.hits.lock().unwrap()
        );
        sqlx::query("delete from raider_evidence where user_id between $1 and $1 + 99")
            .bind(base)
            .execute(&st.db)
            .await
            .unwrap();
    }
}
