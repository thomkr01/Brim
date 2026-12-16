//! Secure my account (owner decision 2026-11-20): the bot owner's emergency button. One press logs out
//! every dashboard session, cancels a queued update, revokes every MCP token, ends every MCP OAuth
//! login (`mcp_logout`) and closes the changes that wait for a code. It needs the owner's dashboard 2FA step-up AND the Rescue Key of a server
//! the owner holds Brim's Owner level in, with that key's own authenticator code. The key is
//! never used up; the code cannot be used again (`rescue_key.last_step`). It never removes 2FA: a
//! thief holding the Discord account could then set it up first (PITFALLS, data delete 11-19).
use crate::{api::Res, auth::Sess, ops, ApiError, AppState};
use axum::{
    extract::State,
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use axum_extra::extract::cookie::CookieJar;
use serde::Deserialize;
use serde_json::json;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/secure-account", get(status).post(press))
        .route("/api/totp/reset", post(reset_start))
        .route("/api/totp/reset/confirm", post(reset_confirm))
}

/// The checks before any key: bot owner (so nobody else can use up the owner's tries), then 2FA.
async fn owner(st: &AppState, s: &Sess) -> Result<(), ApiError> {
    if !crate::update::is_bot_owner(st, s).await {
        return Err(ApiError::Forbidden(
            "only the bot owner can use Secure my account",
        ));
    }
    Ok(())
}

/// A key that can press: it has an authenticator, it has not expired, and it was made after the
/// server's last change of owner (a rescue claim and a give-back are one too), so a previous
/// owner's key never works here, not even in its 7 days.
fn usable_sql() -> String {
    format!(
        "k.totp_secret is not null and not ({}) and not exists(select 1 from owner_handovers h
           where h.guild_id = k.guild_id and h.at > k.created_at)",
        brim_core::permits::rescue_expired_sql()
    )
}

/// Whether the press can work at all: the owner has dashboard 2FA and holds the Owner level of a
/// server whose Rescue Key can press. Never says which server.
async fn status(State(st): State<AppState>, s: Sess) -> Res {
    owner(&st, &s).await?;
    let guilds: Vec<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select guild_id from rescue_key k where {} and guild_id in (
           select guild_id from guild_owners where owner_id = $1
           union select server_id from rescue_owners where user_id = $1)",
        usable_sql()
    )))
    .bind(s.user_id)
    .fetch_all(&st.db)
    .await?;
    let mut has_key = false;
    for g in guilds {
        // Fail closed: a server Discord cannot answer for does not count.
        if matches!(crate::api::is_discord_owner(&st, &s, g).await, Ok(true)) {
            has_key = true;
            break;
        }
    }
    Ok(Json(
        json!({"has_key": has_key, "totp": totp_on(&st, &s).await?}),
    ))
}

async fn totp_on(st: &AppState, s: &Sess) -> Result<bool, ApiError> {
    Ok(
        sqlx::query_scalar::<_, bool>("select confirmed from dash_totp where user_id = $1")
            .bind(s.user_id)
            .fetch_optional(&st.db)
            .await?
            .unwrap_or(false),
    )
}

#[derive(Deserialize)]
pub(crate) struct Press {
    key: Option<String>,
    code: Option<String>,
}

const BAD: &str = "invalid rescue key or code";

async fn press(
    State(st): State<AppState>,
    s: Sess,
    jar: CookieJar,
    Json(b): Json<Press>,
) -> Result<impl IntoResponse, ApiError> {
    owner(&st, &s).await?;
    if !totp_on(&st, &s).await? {
        return Err(ApiError::Forbidden(
            "Secure my account needs dashboard 2FA: without it, use the SSH steps in DEPLOY.md section 9",
        ));
    }
    if !s.stepped_up {
        return Err(ApiError::StepUp);
    }
    // The claim's limit, counted apart: a claim needs no step-up, so whoever holds only the
    // Discord account could otherwise use up the owner's presses (security pass).
    if !ops::within_limit(&st.db, "press", s.user_id).await? {
        return Err(ApiError::Forbidden(
            "too many attempts, try again in 10 minutes",
        ));
    }
    let key = b.key.as_deref().unwrap_or_default().trim();
    let code = b.code.as_deref().unwrap_or_default().trim();
    let (guild, mut tx) = use_key(&st, &s, key, code).await?;
    let sessions = sqlx::query("delete from dash_session")
        .execute(&mut *tx)
        .await?
        .rows_affected();
    let updates = sqlx::query(
        "update update_runs set status = 'failed', error = 'Cancelled with Secure my account', finished_at = now()
         where status = 'queued'",
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    // A running update cannot be stopped safely; the page sends the owner to the Update page.
    let running: bool =
        sqlx::query_scalar("select exists(select 1 from update_runs where status = 'running')")
            .fetch_one(&mut *tx)
            .await?;
    let tokens = sqlx::query("update mcp_tokens set revoked_at = now() where revoked_at is null")
        .execute(&mut *tx)
        .await?
        .rows_affected();
    // OAuth logins are signed, not stored: the MCP server refuses every login from before this time.
    sqlx::query(
        "insert into mcp_logout (one, at) values (true, now()) on conflict (one) do update set at = now()",
    )
    .execute(&mut *tx)
    .await?;
    let writes = sqlx::query(
        "update mcp_writes set status = 'revoked', body = null where status = 'pending'",
    )
    .execute(&mut *tx)
    .await?
    .rows_affected();
    let by = s.user_id;
    let jobs = undo_jobs(&mut tx, by).await?;
    let mut what = format!(
        "{} Secure my account was pressed on the dashboard by <@{by}> ({by}), with the Rescue Key of server {guild}. It logged out {sessions} dashboard sessions, cancelled {updates} queued updates, revoked {tokens} MCP tokens, logged out every AI (OAuth) login and closed {writes} changes waiting for a code. Of the Discord work your account queued in the last {JOB_HOURS} hours, it cancelled {} jobs that had not started and stopped {} that had (a job that runs at this moment ends on its own, and is not tried again).",
        brim_logging::emoji::SHIELD, jobs.cancelled, jobs.stopped
    );
    if running {
        what.push_str(
            " An update was already running and could not be stopped: check the Update page.",
        );
    }
    crate::raiders::alert_owner(&mut *tx, by, "secure", &what).await?;
    tx.commit().await?;
    tracing::warn!(
        user = by,
        guild,
        sessions,
        updates,
        tokens,
        writes,
        running,
        "secure my account pressed"
    );
    Ok((
        crate::auth::drop_sid(jar, st.secure),
        Json(
            json!({"sessions": sessions, "updates": updates, "tokens": tokens, "writes": writes,
            "update_running": running, "guild": guild.to_string(), "jobs_cancelled": jobs.cancelled,
            "jobs_stopped": jobs.stopped}),
        ),
    ))
}

/// Uses a Rescue Key with a code of its own authenticator, for the account of `s`: the key of a server
/// where the account holds Brim's Owner level now, usable (`usable_sql`), within its tries, and a code
/// not used before, which is spent here. Returns the server and the open transaction, so the caller's
/// change commits with the spent code. One check for Secure my account and the 2FA reset.
pub(crate) async fn use_key(
    st: &AppState,
    s: &Sess,
    key: &str,
    code: &str,
) -> Result<(i64, sqlx::Transaction<'static, sqlx::Postgres>), ApiError> {
    // The key names its server; a wrong key touches no code counter.
    let guild: Option<i64> =
        sqlx::query_scalar("select guild_id from rescue_key where key_hash = $1")
            .bind(ops::hash(key))
            .fetch_optional(&st.db)
            .await?;
    let Some(guild) = guild else {
        return Err(ApiError::Forbidden(BAD));
    };
    // Brim's Owner level there now, as the rescue claim moves it (#412): the Discord owner, or
    // the account that claimed the key; never a previous or paused owner. Checked before the lock:
    // no Discord call under it.
    if !matches!(crate::api::is_discord_owner(st, s, guild).await, Ok(true)) {
        return Err(ApiError::Forbidden(
            "this rescue key is for a server where you do not hold Brim's Owner level",
        ));
    }
    let mut tx = st.db.begin().await?;
    // The config lock before the row, the order the claim and the bot's on_owner use.
    crate::store::locked(&mut tx, guild).await?;
    let row: Option<(Option<String>, bool, bool, Option<i64>)> =
        sqlx::query_as(sqlx::AssertSqlSafe(format!(
            "select totp_secret, {}, code_fails >= $3 and code_fails_since > now() - interval '1 hour', last_step
             from rescue_key k where guild_id = $1 and key_hash = $2 for update",
            usable_sql()
        )))
        .bind(guild)
        .bind(ops::hash(key))
        .bind(ops::MAX_CODE_FAILS)
        .fetch_optional(&mut *tx)
        .await?;
    // Replaced or claimed between the lookup and the lock.
    let Some((secret, usable, waiting, last_step)) = row else {
        return Err(ApiError::Forbidden(BAD));
    };
    let Some(secret) = secret.filter(|_| usable) else {
        return Err(ApiError::Forbidden(
            "this rescue key cannot be used here: it has no authenticator, it expired, or it was made before the server's last change of owner. Make a new one in Auto Setup, or use the SSH steps in DEPLOY.md section 9",
        ));
    };
    if waiting {
        return Err(ApiError::TooMany(
            "Too many wrong authenticator codes for this rescue key. Try again in an hour.".into(),
        ));
    }
    let step = crate::otp::step(&ops::unseal(key, &secret)?, code)?;
    // A code used before (by a press; a claim deletes the key) counts as wrong.
    let Some(step) = step.filter(|n| last_step.is_none_or(|l| (*n as i64) > l)) else {
        ops::count_code_fail(&mut tx, guild).await?;
        tx.commit().await?;
        return Err(ApiError::Forbidden(BAD));
    };
    // The precondition in the write: under the row lock, but kept for a reader who drops the lock.
    let fresh = sqlx::query(
        "update rescue_key set last_step = $2 where guild_id = $1 and (last_step is null or last_step < $2)",
    )
    .bind(guild)
    .bind(step as i64)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if fresh == 0 {
        return Err(ApiError::Forbidden(BAD));
    }
    Ok((guild, tx))
}

/// Dashboard 2FA resets one account may finish in a day: a reset is for a lost authenticator.
const RESETS_A_DAY: i32 = 3;
/// How long the new authenticator of step 1 waits for its first code.
const HOLD_MINUTES: i32 = 10;

/// What the new authenticator secret of a reset is sealed for: one user's held row.
fn reset_purpose(user: i64) -> String {
    format!("totp-reset:{user}")
}

/// Step 1 of a dashboard 2FA reset (lost authenticator): the Rescue Key
/// of a server where the account holds Brim's Owner level, with a code of the key's own authenticator
/// (`use_key`). Gives a new authenticator secret, held for this session for `HOLD_MINUTES`; the old
/// 2FA stays until step 2, so there is never a moment without 2FA (PITFALLS, data delete 11-19).
async fn reset_start(State(st): State<AppState>, s: Sess, Json(b): Json<Press>) -> Res {
    if !ops::within_limit(&st.db, "reset", s.user_id).await? {
        return Err(ApiError::TooMany(
            "Too many tries. Try again in 10 minutes.".into(),
        ));
    }
    let done: i32 = sqlx::query_scalar(
        "select coalesce((select resets from dash_totp_reset where user_id = $1 and day = current_date), 0)",
    )
    .bind(s.user_id)
    .fetch_one(&st.db)
    .await?;
    if done >= RESETS_A_DAY {
        return Err(ApiError::TooMany(format!(
            "Your dashboard 2FA was reset {RESETS_A_DAY} times today. Try again tomorrow, or ask the bot owner for the SSH steps in DEPLOY.md section 9."
        )));
    }
    let key = b.key.as_deref().unwrap_or_default().trim();
    let code = b.code.as_deref().unwrap_or_default().trim();
    // Any login can reach this route, so every key failure gives the same answer: it never tells
    // whether a guessed key exists.
    let (guild, mut tx) = use_key(&st, &s, key, code).await.map_err(|e| match e {
        ApiError::Forbidden(_) => ApiError::Forbidden(BAD),
        e => e,
    })?;
    let secret = crate::otp::new_secret();
    // Before the commit: a failure here must not spend the rescue code.
    let uri = crate::otp::uri(&secret, "Brim", &s.username)?;
    sqlx::query(
        "insert into dash_totp_reset (user_id, session_id, guild_id, secret, made_at) values ($1, $2, $3, $4, now())
         on conflict (user_id) do update set session_id = $2, guild_id = $3, secret = $4, made_at = now(),
           resets = case when dash_totp_reset.day = current_date then dash_totp_reset.resets else 0 end,
           day = current_date",
    )
    .bind(s.user_id)
    .bind(&s.id)
    .bind(guild)
    .bind(crate::auth::seal(&st, &reset_purpose(s.user_id), &secret))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"secret": secret, "uri": uri})))
}

#[derive(Deserialize)]
pub(crate) struct NewCode {
    code: Option<String>,
}

const RESET_WRONG: &str =
    "Wrong code. Enter the newest 6-digit code from the new Brim entry in your authenticator app.";

/// Step 2: a code of the new authenticator, from the session of step 1 within `HOLD_MINUTES`. In one
/// transaction the new authenticator replaces the old 2FA, the wrong-code lockouts end, and every
/// other dashboard login of the account is logged out. The account gets a DM (and the bot owner, when
/// it is someone else), and the server of the key a log line.
async fn reset_confirm(State(st): State<AppState>, s: Sess, Json(b): Json<NewCode>) -> Res {
    let held: Option<(String, i64)> = sqlx::query_as(
        "select secret, guild_id from dash_totp_reset where user_id = $1 and session_id = $2
           and secret is not null and made_at > now() - make_interval(mins => $3)",
    )
    .bind(s.user_id)
    .bind(&s.id)
    .bind(HOLD_MINUTES)
    .fetch_optional(&st.db)
    .await?;
    let Some((stored, guild)) = held else {
        sqlx::query("update dash_totp_reset set secret = null, session_id = null, made_at = null where user_id = $1 and made_at <= now() - make_interval(mins => $2)")
            .bind(s.user_id)
            .bind(HOLD_MINUTES)
            .execute(&st.db)
            .await?;
        return Err(ApiError::Forbidden(
            "This reset has ended: it waits 10 minutes and only in the tab where it started. Start again with the Rescue Key.",
        ));
    };
    let secret = crate::auth::open(&st, &reset_purpose(s.user_id), &stored).ok_or(
        ApiError::Forbidden("This reset can no longer be read. Start again with the Rescue Key."),
    )?;
    // Asked before the transaction: no Discord call while it holds rows.
    let owner = st
        .discord
        .bot_owner()
        .await
        .ok()
        .and_then(|o| o.parse::<i64>().ok());
    let lock = ("totp", s.user_id);
    let mut tx = st.db.begin().await?;
    if crate::auth::tries(&mut tx, lock, crate::auth::TOTP_WINDOW_MINUTES, false).await?
        >= crate::auth::TOTP_FAILS
    {
        return Err(ApiError::TooMany(format!(
            "Too many wrong codes. You are locked out for up to {} minutes.",
            crate::auth::TOTP_WINDOW_MINUTES
        )));
    }
    let Some(step) = crate::otp::step(&secret, b.code.as_deref().unwrap_or_default().trim())?
    else {
        crate::auth::tries(&mut tx, lock, crate::auth::TOTP_WINDOW_MINUTES, true).await?;
        tx.commit().await?;
        return Err(ApiError::Forbidden(RESET_WRONG));
    };
    // Only the secret just checked: a new step 1 in between must not be confirmed by this code.
    let taken = sqlx::query(
        "update dash_totp_reset set secret = null, session_id = null, made_at = null,
           resets = case when day = current_date then resets + 1 else 1 end, day = current_date
         where user_id = $1 and secret = $2",
    )
    .bind(s.user_id)
    .bind(&stored)
    .execute(&mut *tx)
    .await?
    .rows_affected();
    if taken == 0 {
        return Err(ApiError::Busy(
            "the reset was started again meanwhile; scan the new code and try again",
        ));
    }
    sqlx::query(
        "insert into dash_totp (user_id, secret, confirmed, last_step) values ($1, $2, true, $3)
         on conflict (user_id) do update set secret = $2, confirmed = true, dm_code = null, last_step = $3",
    )
    .bind(s.user_id)
    .bind(crate::auth::seal(&st, &crate::auth::totp_purpose(s.user_id), &secret))
    .bind(step as i64)
    .execute(&mut *tx)
    .await?;
    // The wrong-code lockouts of the 2FA only: the rate limits of the key routes stay.
    sqlx::query("delete from dash_fails where user_id = $1 and kind in ('totp', 'totp-mcp')")
        .bind(s.user_id)
        .execute(&mut *tx)
        .await?;
    let others = sqlx::query("delete from dash_session where user_id = $1 and id <> $2")
        .bind(s.user_id)
        .bind(&s.id)
        .execute(&mut *tx)
        .await?
        .rows_affected();
    let who = crate::api::who(&s);
    let what = format!(
        "{} The dashboard 2FA of {who} was reset with the Rescue Key of server {guild}. A new authenticator replaced the old one, and {others} other dashboard logins of the account were logged out.",
        brim_logging::emoji::SHIELD
    );
    crate::raiders::alert_owner(&mut *tx, s.user_id, "totp_reset", &what).await?;
    if let Some(owner) = owner.filter(|o| *o != s.user_id) {
        crate::raiders::alert_owner(&mut *tx, owner, "totp_reset", &what).await?;
    }
    tx.commit().await?;
    tracing::warn!(
        user = s.user_id,
        guild,
        others,
        "dashboard 2FA reset with a rescue key"
    );
    if let Ok((_, config)) = crate::store::current(&st.db, guild).await {
        crate::api::log_change(
            &st,
            guild,
            s.user_id,
            &config,
            None,
            format!("{who} reset their dashboard 2FA with this server's Rescue Key"),
        )
        .await;
    }
    Ok(Json(json!({"ok": true, "logged_out": others})))
}

/// How far back the press undoes the account's Discord work: the dashboard's idle logout, so all the
/// time a stolen login could have been used.
const JOB_HOURS: i32 = 24;

/// Kinds of the account's Discord work the press cancels while they wait. Each carries `by`, set by
/// the dashboard from the session (never from the request). Not here: work that turns protection on
/// (lock, panic start, raid jobs, backups) and log and alert jobs, which are the trace. A dashboard
/// "end panic now" moves the bot's own `panic_end` to now (`ended_by`, no `by`), so it has run already.
const UNDO: [&str; 8] = [
    "revert_rows",
    "backup_load",
    "rr_strip",
    "staff_role_off",
    brim_core::giveaways::ACTION_JOB,
    "appeal_accept",
    "staff_lift",
    "unlock",
];

struct Undone {
    /// Jobs that had not started, and the account's waiting push.
    cancelled: i64,
    /// Started work: the account's running push and give-to-everyone run (their own Stop), and
    /// claimed jobs (running, or waiting for their next try), which are never tried again.
    stopped: i64,
}

/// Undoes the Discord work `user` queued in the last [`JOB_HOURS`], and only theirs: jobs of
/// [`UNDO`] kinds with their `by`, the Channel Setup push they pressed (a waiting one is cancelled;
/// a running one gets the page's Stop: what was sent stays, the rest stays as changes, and the
/// next waiting push goes with it as on the page), and the "Give a role to everyone" run they
/// started (its own Stop).
async fn undo_jobs(tx: &mut sqlx::PgConnection, user: i64) -> Result<Undone, ApiError> {
    let me = user.to_string();
    // A claimed row may run now or wait for its next try (a retry holds the lease too): it is
    // marked, so no claim takes it again (`jobs::claim_in`).
    let (mut cancelled, mut stopped): (i64, i64) = sqlx::query_as(
        "with mine as (
           select id, coalesce(locked_until >= now(), false) as claimed from scheduled_jobs
           where kind = any($2) and payload->>'by' = $1 and not undone
             and queued_at > now() - make_interval(hours => $3)
           for update),
         gone as (delete from scheduled_jobs where id in (select id from mine where not claimed) returning 1),
         marked as (update scheduled_jobs set undone = true where id in (select id from mine where claimed) returning 1)
         select (select count(*) from gone), (select count(*) from marked)",
    )
    .bind(&me)
    .bind(&UNDO[..])
    .bind(JOB_HOURS)
    .fetch_one(&mut *tx)
    .await?;
    let guilds: Vec<i64> = sqlx::query_scalar(
        "select distinct guild_id from scheduled_jobs where kind = $1 and payload->>'by' = $2
           and queued_at > now() - make_interval(hours => $3)",
    )
    .bind(brim_core::push::run::KIND)
    .bind(&me)
    .bind(JOB_HOURS)
    .fetch_all(&mut *tx)
    .await?;
    for guild in guilds {
        let q = crate::push_queue::locked(&mut *tx, guild).await?;
        // The running push is the job the draft names; a lease alone also marks a push that waits.
        let job = q.state["job"]
            .as_i64()
            .or_else(|| q.state["job"].as_str()?.parse().ok());
        let runs_mine = q.sending.is_some()
            && sqlx::query_scalar::<_, bool>(
                "select exists(select 1 from scheduled_jobs where id = $1 and payload->>'by' = $2)",
            )
            .bind(job.unwrap_or(0))
            .bind(&me)
            .fetch_one(&mut *tx)
            .await?;
        if runs_mine {
            if crate::push_queue::stop(&mut *tx, guild, "Secure my account").await? {
                stopped += 1;
            }
        } else if q
            .waiting
            .as_ref()
            .is_some_and(|(_, p)| p["by"].as_str() == Some(&me))
            && crate::push_queue::cancel(&mut *tx, guild).await?
        {
            cancelled += 1;
        }
    }
    // Edit in Discord of this account ends: Anti Nuke counts its channel work again and the role
    // comes off.
    let edits: Vec<i64> = sqlx::query_scalar(
        "update discord_edit set ended_why = 'Secure my account', ends_at = least(ends_at, now()),
           state = case when cardinality(touched) = 0 then 'done' else 'ended' end
         where started_by = $1 and state = 'on' returning guild_id",
    )
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    for guild in edits {
        brim_core::discord_edit::queue_role_off(&mut *tx, guild).await?;
        stopped += 1;
    }
    let gives: Vec<i64> = sqlx::query_scalar(
        "select guild_id from role_give_runs where started_by = $1 and state = 'running'
           and started_at > now() - make_interval(hours => $2)",
    )
    .bind(user)
    .bind(JOB_HOURS)
    .fetch_all(&mut *tx)
    .await?;
    for guild in gives {
        if brim_core::give_all::stop(&mut *tx, guild, Some(user)).await? {
            stopped += 1;
        }
    }
    Ok(Undone { cancelled, stopped })
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::Path;

    /// Its own database: the press touches every session, token and update run, which the other
    /// DB tests running in parallel use. The main test database is migrated first: roles belong to
    /// the whole Postgres server, so two migration runs at once on two databases can both create the
    /// same role and one fails.
    async fn own_db() -> Option<sqlx::PgPool> {
        db_named("secure_account_test").await
    }

    /// One database is made and migrated at a time, after the main one.
    async fn db_named(name: &str) -> Option<sqlx::PgPool> {
        static MIGRATING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _one = MIGRATING.lock().await;
        let url = brim_core::db::test_url().ok()?;
        let (base, _) = url.split('?').next().unwrap().rsplit_once('/').unwrap();
        let admin = brim_core::db::connect(&url).await.unwrap();
        let _ = sqlx::query(sqlx::AssertSqlSafe(format!("create database {name}")))
            .execute(&admin)
            .await;
        Some(
            brim_core::db::connect(&format!("{base}/{name}"))
                .await
                .unwrap(),
        )
    }

    async fn state(db: sqlx::PgPool, owner: i64, g: i64) -> AppState {
        let mock = Router::new()
            .route(
                "/applications/@me",
                get(move || async move { Json(json!({"owner": {"id": owner.to_string()}})) }),
            )
            // The owner holds server g only.
            .route(
                "/guilds/{g}",
                get(move |Path(x): Path<i64>| async move {
                    Json(json!({"owner_id": if x == g { owner } else { 1 }.to_string()}))
                }),
            );
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, mock).await });
        AppState {
            db,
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
        }
    }

    fn sess(user: i64, stepped_up: bool) -> Sess {
        Sess {
            id: String::new(),
            user_id: user,
            username: "t".into(),
            access_token: String::new(),
            stepped_up,
            step_up_guild: None,
            csrf: String::new(),
        }
    }

    /// The press's answer: (status, body).
    async fn go(st: &AppState, s: Sess, key: &str, code: &str) -> (u16, Value) {
        let b = Press {
            key: Some(key.into()),
            code: Some(code.into()),
        };
        let r = match press(State(st.clone()), s, CookieJar::new(), Json(b)).await {
            Ok(r) => r.into_response(),
            Err(e) => e.into_response(),
        };
        let code = r.status().as_u16();
        let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (code, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }

    use serde_json::Value;

    #[tokio::test]
    async fn the_press_secures_everything_once_and_keeps_the_key() {
        let Some(db) = own_db().await else { return };
        let (owner, g, other) = (77, 9_700_000_001_i64, 9_700_000_002_i64);
        let st = state(db.clone(), owner, g).await;
        let q = |sql: &'static str| sqlx::query(sql);
        for sql in [
            "delete from dash_session",
            "delete from dash_totp",
            "delete from rescue_key",
            "delete from owner_handovers",
            "delete from guild_owners",
            "delete from scheduled_jobs",
            "delete from mcp_writes",
            "delete from mcp_tokens",
            "delete from update_runs",
            "delete from mcp_logout",
        ] {
            q(sql).execute(&db).await.unwrap();
        }
        let secret = crate::otp::new_secret();
        for (guild, key) in [(g, "k"), (other, "o")] {
            sqlx::query(
                "insert into rescue_key (guild_id, key_hash, totp_secret) values ($1, $2, $3)",
            )
            .bind(guild)
            .bind(ops::hash(key))
            .bind(&secret)
            .execute(&db)
            .await
            .unwrap();
        }
        let fails = || async {
            sqlx::query_scalar::<_, i32>("select code_fails from rescue_key where guild_id = $1")
                .bind(g)
                .fetch_one(&db)
                .await
                .unwrap()
        };
        let code = crate::otp::current(&secret);
        q("delete from dash_fails where kind = 'press'")
            .execute(&db)
            .await
            .unwrap();
        // Claims used up by whoever holds only the Discord account do not block the press.
        for _ in 0..6 {
            ops::within_limit(&db, "claim", owner).await.unwrap();
        }
        // Not the bot owner: refused before anything, no try used.
        assert_eq!(go(&st, sess(owner + 1, true), "k", &code).await.0, 403);
        // No dashboard 2FA: off.
        assert_eq!(go(&st, sess(owner, true), "k", &code).await.0, 403);
        q("insert into dash_totp (user_id, secret, confirmed) values (77, 'x', true)")
            .execute(&db)
            .await
            .unwrap();
        let (c, b) = go(&st, sess(owner, false), "k", &code).await;
        assert_eq!((c, b["error"].as_str()), (403, Some("step_up_required")));
        sqlx::query("insert into guild_owners (guild_id, owner_id) values ($1, 77)")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        let Json(v) = status(State(st.clone()), sess(owner, false)).await.unwrap();
        assert_eq!(
            (v["has_key"].as_bool(), v["totp"].as_bool()),
            (Some(true), Some(true))
        );
        // A wrong key counts no code miss; the key of a server the owner does not hold is refused.
        assert_eq!(go(&st, sess(owner, true), "nope", &code).await.0, 403);
        assert_eq!(go(&st, sess(owner, true), "o", &code).await.0, 403);
        assert_eq!(fails().await, 0);
        // A wrong code counts on the key.
        assert_eq!(go(&st, sess(owner, true), "k", "000000").await.0, 403);
        assert_eq!(fails().await, 1);
        // Things to secure: two sessions, a queued update, a live token with a pending change.
        q("insert into dash_session (id, user_id, username, access_token, csrf, expires_at) values ('a', 77, 't', 't', 'c', now() + interval '1 day'), ('b', 5, 't', 't', 'c', now() + interval '1 day')")
            .execute(&db).await.unwrap();
        q("insert into update_runs (requested_by) values (77)")
            .execute(&db)
            .await
            .unwrap();
        q("insert into mcp_tokens (id, name, token_hash, created_by) values (1, 'x', '\\x01', 77)")
            .execute(&db).await.unwrap();
        q("insert into mcp_writes (token_id, client, guild_id, action, code_hash, expires_at) values (1, 'c', 1, 'a', '\\x01', now() + interval '1 hour')")
            .execute(&db).await.unwrap();
        // The account's Discord work of the last 24 hours. Cancelled: its waiting job and its
        // waiting push. Stopped: its give-to-everyone run, and its claimed job, which is marked so
        // no claim takes it again. Left: another person's job and push (one that holds the
        // account's edits too), a lock, and a job from before the window.
        let (h, i) = (9_700_000_003_i64, 9_700_000_004_i64);
        for sql in [
            "delete from channel_drafts where guild_id in (9700000003, 9700000004)",
            "delete from role_give_runs where guild_id in (9700000003, 9700000004)",
        ] {
            q(sql).execute(&db).await.unwrap();
        }
        q("insert into scheduled_jobs (guild_id, kind, payload, run_at, queued_at, locked_until) values
            (9700000003, 'revert_rows', '{\"by\": 77}', now() + interval '1 hour', now(), null),
            (9700000003, 'unlock', '{\"by\": 77}', now() + interval '1 hour', now() - interval '25 hours', null),
            (9700000003, 'revert_rows', '{\"by\": 5}', now() + interval '1 hour', now(), null),
            (9700000003, 'lock', '{\"by\": 77}', now() + interval '1 hour', now(), null),
            (9700000003, 'backup_load', '{\"by\": 77}', now(), now(), now() + interval '1 minute'),
            (9700000003, 'channel_push', '{\"by\": \"77\", \"also\": []}', now() + interval '1 hour', now(), null),
            (9700000004, 'channel_push', '{\"by\": \"5\", \"also\": [\"77\"]}', now() + interval '1 hour', now(), null)")
            .execute(&db).await.unwrap();
        q("insert into channel_drafts (guild_id, draft, updated_by) values (9700000003, '{}', 77)")
            .execute(&db)
            .await
            .unwrap();
        brim_core::give_all::start(&db, i, 1, brim_core::give_all::Who::All, None, 77, 10)
            .await
            .unwrap()
            .unwrap();
        let (c, b) = go(&st, sess(owner, true), "k", &code).await;
        assert_eq!(c, 200, "{b}");
        assert_eq!(
            (b["jobs_cancelled"].as_i64(), b["jobs_stopped"].as_i64()),
            (Some(2), Some(2)),
            "{b}"
        );
        let kept: Vec<String> = sqlx::query_scalar(
            "select kind || ':' || coalesce(payload->>'by', '') || ':' || undone from scheduled_jobs where guild_id = $1 order by kind, payload->>'by'",
        )
        .bind(h)
        .fetch_all(&db)
        .await
        .unwrap();
        assert_eq!(
            kept,
            [
                "backup_load:77:true",
                "lock:77:false",
                "revert_rows:5:false",
                "unlock:77:false"
            ]
        );
        assert_eq!(
            brim_core::give_all::get(&db, i)
                .await
                .unwrap()
                .unwrap()
                .state,
            "stopped"
        );
        let theirs: i64 = sqlx::query_scalar(
            "select count(*) from scheduled_jobs where guild_id = $1 and kind = 'channel_push'",
        )
        .bind(i)
        .fetch_one(&db)
        .await
        .unwrap();
        assert_eq!(theirs, 1, "another person's push stays");
        assert_eq!(
            (
                b["sessions"].as_u64(),
                b["updates"].as_u64(),
                b["tokens"].as_u64(),
                b["writes"].as_u64()
            ),
            (Some(2), Some(1), Some(1), Some(1))
        );
        let left: (i64, i64, i64, i64, i64, bool) = sqlx::query_as(
            "select (select count(*) from dash_session),
                    (select count(*) from update_runs where status = 'queued'),
                    (select count(*) from mcp_tokens where revoked_at is null),
                    (select count(*) from mcp_writes where status = 'pending'),
                    (select count(*) from scheduled_jobs where kind = 'raider_notify' and payload->>'fixed' = 'secure'),
                    exists(select 1 from mcp_logout where at > now() - interval '1 minute')",
        )
        .fetch_one(&db)
        .await
        .unwrap();
        // The AI (OAuth) logins end too: the MCP server refuses logins from before this time.
        assert_eq!(left, (0, 0, 0, 0, 1, true));
        // The key stays; the same code cannot press again, and counts as a miss.
        let (c, _) = go(&st, sess(owner, true), "k", &code).await;
        assert_eq!(c, 403);
        assert_eq!(fails().await, 2);
        // The press shares the claim's per-user limit (5 in 10 minutes).
        q("delete from dash_fails where kind = 'press'")
            .execute(&db)
            .await
            .unwrap();
        // A key made before the server's last change of owner never presses.
        q("update rescue_key set last_step = null where guild_id = 9700000001")
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("insert into owner_handovers (guild_id, old_owner, new_owner, at) values ($1, 1, 77, now() + interval '1 second')")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        let (c, b) = go(&st, sess(owner, true), "k", &code).await;
        assert_eq!(c, 403, "{b}");
        assert!(
            b["error"]
                .as_str()
                .unwrap_or_default()
                .contains("last change of owner"),
            "{b}"
        );
    }

    /// A route's answer: (status, body).
    async fn answer(r: Res) -> (u16, Value) {
        let r = match r {
            Ok(r) => r.into_response(),
            Err(e) => e.into_response(),
        };
        let code = r.status().as_u16();
        let b = axum::body::to_bytes(r.into_body(), 1 << 20).await.unwrap();
        (code, serde_json::from_slice(&b).unwrap_or(Value::Null))
    }

    /// A 2FA reset needs the Rescue Key and its code, keeps the old 2FA until a code of the new
    /// authenticator comes from the same session within 10 minutes, then replaces it, logs the other
    /// logins out and DMs the account; at most 3 a day.
    #[tokio::test]
    async fn a_reset_needs_the_key_and_a_new_code_and_never_leaves_no_2fa() {
        let Some(db) = db_named("totp_reset_test").await else {
            return;
        };
        let (user, g) = (88, 9_700_000_011_i64);
        let st = state(db.clone(), user, g).await;
        for sql in [
            "delete from dash_session",
            "delete from dash_totp",
            "delete from dash_totp_reset",
            "delete from dash_fails",
            "delete from rescue_key",
            "delete from owner_handovers",
            "delete from scheduled_jobs",
        ] {
            sqlx::query(sql).execute(&db).await.unwrap();
        }
        let rescue = crate::otp::new_secret();
        sqlx::query("insert into rescue_key (guild_id, key_hash, totp_secret) values ($1, $2, $3)")
            .bind(g)
            .bind(ops::hash("k"))
            .bind(&rescue)
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("insert into dash_totp (user_id, secret, confirmed) values ($1, 'OLD', true)")
            .bind(user)
            .execute(&db)
            .await
            .unwrap();
        for id in ["cur", "other", "tab2"] {
            sqlx::query("insert into dash_session (id, user_id, username, access_token, csrf, expires_at) values ($1, $2, 't', 'x', 'x', now() + interval '1 day')")
                .bind(id)
                .bind(user)
                .execute(&db)
                .await
                .unwrap();
        }
        let me = |id: &str| Sess {
            id: id.into(),
            ..sess(user, false)
        };
        let start = |s: Sess, key: &str, code: &str| {
            let b = Press {
                key: Some(key.into()),
                code: Some(code.into()),
            };
            answer_start(st.clone(), s, b)
        };
        let confirm = |s: Sess, code: &str| {
            let b = NewCode {
                code: Some(code.into()),
            };
            answer_confirm(st.clone(), s, b)
        };
        let old_kept = || async {
            sqlx::query_scalar::<_, String>("select secret from dash_totp where user_id = $1")
                .bind(user)
                .fetch_one(&db)
                .await
                .unwrap()
                == "OLD"
        };
        let code = crate::otp::current(&rescue);
        // A wrong key, a wrong code, or a server where the account is not the owner: nothing held.
        assert_eq!(start(me("cur"), "x", &code).await.0, 403);
        assert_eq!(start(me("cur"), "k", "000000").await.0, 403);
        let stranger = Sess {
            id: "cur".into(),
            ..sess(user + 1, false)
        };
        assert_eq!(start(stranger, "k", &code).await.0, 403);
        // Step 1: a new authenticator is held; the old 2FA stays.
        let (status, body) = start(me("cur"), "k", &code).await;
        assert_eq!(status, 200, "{body}");
        let new = body["secret"].as_str().unwrap().to_string();
        assert!(old_kept().await);
        // The rescue code is spent: the same code again is refused.
        assert_eq!(start(me("cur"), "k", &code).await.0, 403);
        // Step 2 from another session, or with a wrong code: refused, the old 2FA stays.
        let now = crate::otp::current(&new);
        assert_eq!(confirm(me("tab2"), &now).await.0, 403);
        assert_eq!(confirm(me("cur"), "000000").await.0, 403);
        assert!(old_kept().await);
        // The right code: the new authenticator is the 2FA, the other logins are out, a DM is queued.
        let (status, body) = confirm(me("cur"), &now).await;
        assert_eq!(status, 200, "{body}");
        assert!(!old_kept().await);
        let stored: String =
            sqlx::query_scalar("select secret from dash_totp where user_id = $1 and confirmed")
                .bind(user)
                .fetch_one(&db)
                .await
                .unwrap();
        assert_eq!(
            crate::auth::open(&st, &crate::auth::totp_purpose(user), &stored).as_deref(),
            Some(new.as_str())
        );
        let sessions: Vec<String> =
            sqlx::query_scalar("select id from dash_session where user_id = $1")
                .bind(user)
                .fetch_all(&db)
                .await
                .unwrap();
        assert_eq!(sessions, ["cur"]);
        let dms: i64 = sqlx::query_scalar("select count(*) from scheduled_jobs where kind = 'raider_notify' and payload->>'fixed' = 'totp_reset'")
            .fetch_one(&db)
            .await
            .unwrap();
        assert_eq!(dms, 1);
        // Done: the same step 2 again is refused.
        assert_eq!(confirm(me("cur"), &now).await.0, 403);
        // A held authenticator older than 10 minutes cannot be finished.
        sqlx::query("update rescue_key set last_step = null where guild_id = $1")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(start(me("cur"), "k", &code).await.0, 200);
        sqlx::query(
            "update dash_totp_reset set made_at = now() - interval '11 minutes' where user_id = $1",
        )
        .bind(user)
        .execute(&db)
        .await
        .unwrap();
        let held: String =
            sqlx::query_scalar("select secret from dash_totp_reset where user_id = $1")
                .bind(user)
                .fetch_one(&db)
                .await
                .unwrap();
        let held = crate::auth::open(&st, &reset_purpose(user), &held).unwrap();
        assert_eq!(confirm(me("cur"), &crate::otp::current(&held)).await.0, 403);
        // At most 3 a day.
        sqlx::query("update dash_totp_reset set resets = 3 where user_id = $1")
            .bind(user)
            .execute(&db)
            .await
            .unwrap();
        sqlx::query("update rescue_key set last_step = null where guild_id = $1")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(start(me("cur"), "k", &code).await.0, 429);
    }

    async fn answer_start(st: AppState, s: Sess, b: Press) -> (u16, Value) {
        answer(reset_start(State(st), s, Json(b)).await).await
    }

    async fn answer_confirm(st: AppState, s: Sess, b: NewCode) -> (u16, Value) {
        answer(reset_confirm(State(st), s, Json(b)).await).await
    }
}
