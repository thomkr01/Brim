//! The queued Channel Setup push, dashboard side: Push queues job `channel_push` for the bot
//! (`crates/bot/src/channel_push.rs` runs the steps), an edit made while a push waits or runs
//! queues by itself, Cancel and Stop, and the state the page shows. Every write here runs inside
//! the caller's transaction, under the draft's row lock, so two presses or edits never make two
//! waiting pushes and the bot's start (`run::take`) sees each edit together with its editor.
use brim_core::{
    jobs,
    push::{
        channels::Draft,
        run::{self, KIND, START_SECS},
    },
};
use serde_json::{json, Value};
use sqlx::PgConnection;

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The ids in a payload or state list: numbers or strings, as the bot reads them.
fn ids(v: &Value) -> Vec<i64> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()))
        .collect()
}

fn id(v: &Value) -> Option<i64> {
    v.as_i64().or_else(|| v.as_str()?.parse().ok())
}

/// The payload the bot reads: who pressed last, everyone else whose changes it holds, and the
/// oldest 2FA time among them. Built only from session ids and stored 2FA times.
fn payload(by: i64, also: &[i64], twofa_at: i64) -> Value {
    let mut also: Vec<String> = also
        .iter()
        .filter(|&&u| u != by)
        .map(i64::to_string)
        .collect();
    also.sort();
    also.dedup();
    json!({"by": by.to_string(), "also": also, "twofa_at": twofa_at})
}

/// [`payload`] for a waiting push `old`: what Edit in Discord put there stays. The saver
/// (`discord_edit`) is still let through below Owner (`channel_push::allowed`), and the channels a
/// Discard makes again (`remade`) still move the settings.
fn merged(by: i64, also: &[i64], twofa_at: i64, old: &Value) -> Value {
    let mut p = payload(by, also, twofa_at);
    for k in ["discord_edit", "remade"] {
        if !old[k].is_null() {
            p[k] = old[k].clone();
        }
    }
    p
}

/// Unix seconds of the oldest of the newest 2FA checks for `guild` of each of `users`. Someone with
/// no 2FA check for this server on record counts as 0, so a push that holds their change does not
/// start before someone confirms it with 2FA.
pub(crate) async fn twofa_at(
    db: &mut PgConnection,
    guild: i64,
    users: &[i64],
) -> sqlx::Result<i64> {
    // A step-up ends STEP_UP_MINUTES after the 2FA check.
    sqlx::query_scalar(
        "SELECT coalesce(min(coalesce(t, 0)), 0)::bigint FROM (
           SELECT (SELECT extract(epoch FROM max(step_up_until))::bigint - $3 FROM dash_session
                   WHERE user_id = u AND step_up_guild = $1) AS t
           FROM unnest($2::bigint[]) AS u) x",
    )
    .bind(guild)
    .bind(users)
    .bind(crate::auth::STEP_UP_MINUTES * 60)
    .fetch_one(db)
    .await
}

/// The push state of a server, read under the draft's row lock.
pub(crate) struct Queue {
    /// The copy a running push sends.
    pub sending: Option<Draft>,
    /// A waiting push: its job id and payload.
    pub waiting: Option<(i64, Value)>,
    pub state: Value,
}

/// [`Queue`] of `guild`, locking its draft row until the transaction ends.
pub(crate) async fn locked(db: &mut PgConnection, guild: i64) -> sqlx::Result<Queue> {
    let row: Option<(Option<Value>, Option<Value>)> = sqlx::query_as(
        "SELECT pushing, push_state FROM channel_drafts WHERE guild_id = $1 FOR UPDATE",
    )
    .bind(guild)
    .fetch_optional(&mut *db)
    .await?;
    let (sending, state) = row.unwrap_or_default();
    let state = state.unwrap_or_else(|| json!({}));
    Ok(Queue {
        sending: sending.and_then(|v| serde_json::from_value(v).ok()),
        waiting: waiting(&mut *db, guild, &state).await?,
        state,
    })
}

/// The push job that has not started yet: every job of the server but the one that took the
/// draft (`push_state.job`), which is the running or a stopped one.
async fn waiting(
    db: &mut PgConnection,
    guild: i64,
    state: &Value,
) -> sqlx::Result<Option<(i64, Value)>> {
    sqlx::query_as(
        "SELECT id, payload FROM scheduled_jobs WHERE guild_id = $1 AND kind = $2 AND id <> $3
         ORDER BY id LIMIT 1",
    )
    .bind(guild)
    .bind(KIND)
    .bind(id(&state["job"]).unwrap_or(0))
    .fetch_optional(db)
    .await
}

async fn set_payload(db: &mut PgConnection, job: i64, p: &Value) -> sqlx::Result<()> {
    sqlx::query("UPDATE scheduled_jobs SET payload = $2 WHERE id = $1")
        .bind(job)
        .bind(p)
        .execute(db)
        .await?;
    Ok(())
}

async fn set_state(db: &mut PgConnection, guild: i64, state: Value) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE channel_drafts SET push_state = coalesce(push_state, '{}'::jsonb) || $2
         WHERE guild_id = $1",
    )
    .bind(guild)
    .bind(state)
    .execute(db)
    .await?;
    Ok(())
}

/// Deletes the waiting push. True when there was one.
async fn drop_waiting(db: &mut PgConnection, q: &Queue) -> sqlx::Result<bool> {
    let Some((job, _)) = &q.waiting else {
        return Ok(false);
    };
    sqlx::query("DELETE FROM scheduled_jobs WHERE id = $1")
        .bind(job)
        .execute(db)
        .await?;
    Ok(true)
}

/// The changes `live` holds beyond what a running push sends.
fn left(live: &Draft, q: &Queue) -> usize {
    run::queued(live, q.sending.as_ref().unwrap_or(&Draft::default()))
}

/// After `user` saved `live`, inside the transaction of the save.
/// An edit joins the waiting push (its editor is checked as Owner or Extra Owner when it starts,
/// and its 2FA must be under an hour old then), or, while a push runs, becomes the next push when
/// every editor since the last press confirmed 2FA in the last hour; else it is a change for Push.
/// A waiting push left with nothing to send goes. Returns a History line to log after the commit.
pub(crate) async fn edited(
    db: &mut PgConnection,
    guild: i64,
    user: i64,
    live: &Draft,
) -> anyhow::Result<Option<&'static str>> {
    let q = locked(&mut *db, guild).await?;
    if left(live, &q) == 0 {
        drop_waiting(&mut *db, &q).await?;
        if q.sending.is_none() {
            set_state(&mut *db, guild, json!({"editors": {}})).await?;
        }
        return Ok(None);
    }
    let mut editors = q.state["editors"].as_object().cloned().unwrap_or_default();
    editors.insert(user.to_string(), json!(now()));
    set_state(&mut *db, guild, json!({"editors": editors})).await?;
    if let Some((job, p)) = &q.waiting {
        let mut also = ids(&p["also"]);
        also.push(user);
        let mine = twofa_at(&mut *db, guild, &[user]).await?;
        let by = id(&p["by"]).unwrap_or(user);
        let t = p["twofa_at"].as_i64().unwrap_or(0).min(mine);
        let new = merged(by, &also, t, p);
        if &new != p {
            set_payload(&mut *db, *job, &new).await?;
        }
        return Ok(None);
    }
    if q.sending.is_none() {
        return Ok(None);
    }
    // Everyone who edited after the last press: their changes go without a press.
    let since = q.state["pressed_at"].as_i64().unwrap_or(0);
    let after: Vec<i64> = editors
        .iter()
        .filter(|(_, at)| at.as_i64().unwrap_or(0) >= since)
        .filter_map(|(u, _)| u.parse().ok())
        .collect();
    let t = twofa_at(&mut *db, guild, &after).await?;
    if t + START_SECS <= now() {
        return Ok(None);
    }
    jobs::enqueue(&mut *db, guild, KIND, payload(user, &after, t), now()).await?;
    Ok(Some(
        "queued a channel setup push: it starts when the push before it ends",
    ))
}

/// What a press did.
#[derive(Debug, PartialEq)]
pub(crate) enum Pressed {
    /// Nothing to add to the push that waits or runs.
    Nothing,
    /// It joined the waiting push.
    Joined,
    /// It waits behind the running push.
    Waiting,
    /// It starts now.
    Pushing,
}

/// A press of Push by `user`, whose 2FA was at `twofa`, after the checks passed: the presser saw
/// every change, so their 2FA covers them all.
pub(crate) async fn press(
    db: &mut PgConnection,
    guild: i64,
    user: i64,
    twofa: i64,
    live: &Draft,
) -> anyhow::Result<Pressed> {
    let q = locked(&mut *db, guild).await?;
    // Only people who edited after the last press: an earlier press holds the rest, or sent it.
    let since = q.state["pressed_at"].as_i64().unwrap_or(0);
    let editors: Vec<i64> = q.state["editors"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, at)| at.as_i64().unwrap_or(0) >= since)
        .filter_map(|(u, _)| u.parse().ok())
        .collect();
    if left(live, &q) == 0 {
        return Ok(Pressed::Nothing);
    }
    // Edits after this press go without one: they need their own fresh 2FA (`edited`).
    let pressed = json!({"pressed_at": now()});
    if let Some((job, p)) = &q.waiting {
        let mut also = ids(&p["also"]);
        also.extend(id(&p["by"]));
        also.extend(&editors);
        let new = merged(user, &also, twofa, p);
        if &new == p {
            return Ok(Pressed::Nothing);
        }
        set_payload(&mut *db, *job, &new).await?;
        set_state(&mut *db, guild, pressed).await?;
        // Only a newer 2FA time: nobody new joined.
        let same = |k: &str| new[k] == p[k];
        return Ok(match same("by") && same("also") {
            true => Pressed::Nothing,
            false => Pressed::Joined,
        });
    }
    set_state(&mut *db, guild, pressed).await?;
    jobs::enqueue(&mut *db, guild, KIND, payload(user, &editors, twofa), now()).await?;
    Ok(match q.sending {
        Some(_) => Pressed::Waiting,
        None => Pressed::Pushing,
    })
}

/// Cancel: the waiting push goes, its changes stay. True when one waited.
pub(crate) async fn cancel(db: &mut PgConnection, guild: i64) -> sqlx::Result<bool> {
    let q = locked(&mut *db, guild).await?;
    drop_waiting(&mut *db, &q).await
}

/// Stop: nothing more goes to Discord after the current step; what was sent stays, the rest stays
/// as changes and is not queued again, so a waiting push goes too.
/// The bot sees it before its next step. True when a push ran.
pub(crate) async fn stop(db: &mut PgConnection, guild: i64, by: &str) -> sqlx::Result<bool> {
    let q = locked(&mut *db, guild).await?;
    drop_waiting(&mut *db, &q).await?;
    if q.sending.is_none() {
        return Ok(false);
    }
    // Its job goes too: held for later, it would otherwise wake after a newer push and send the
    // draft again (`run::take` takes for a job that is not the last one).
    sqlx::query("DELETE FROM scheduled_jobs WHERE id = $1 AND kind = $2 AND guild_id = $3")
        .bind(id(&q.state["job"]).unwrap_or(0))
        .bind(KIND)
        .bind(guild)
        .execute(&mut *db)
        .await?;
    sqlx::query(
        "UPDATE channel_drafts SET pushing = NULL,
                push_state = (coalesce(push_state, '{}'::jsonb) - 'started' - 'backup' - 'creating')
                  || jsonb_build_object('phase', 'stopped', 'why', $2::text, 'until', null)
         WHERE guild_id = $1",
    )
    .bind(guild)
    .bind(format!("stopped by {by}"))
    .execute(db)
    .await?;
    Ok(true)
}

/// The push as the page shows it. `live` is the stored draft.
pub(crate) async fn page(db: &sqlx::PgPool, guild: i64, live: &Draft) -> sqlx::Result<Value> {
    let row: Option<(Option<Value>, Option<Value>)> =
        sqlx::query_as("SELECT pushing, push_state FROM channel_drafts WHERE guild_id = $1")
            .bind(guild)
            .fetch_optional(db)
            .await?;
    let (sending, state) = row.unwrap_or_default();
    let state = state.unwrap_or_else(|| json!({}));
    let mut conn = db.acquire().await?;
    let waiting = waiting(&mut conn, guild, &state).await?;
    let sending: Option<Draft> = sending.and_then(|v| serde_json::from_value(v).ok());
    let q = Queue {
        sending,
        waiting,
        state,
    };
    let s = &q.state;
    // What the page needs; the bot's own keys (job, creating) and the icon data stay out.
    let mut out = json!({
        "running": q.sending.is_some(),
        "phase": s["phase"], "why": s["why"], "done": s["done"], "total": s["total"],
        "until": s["until"], "backup": s["backup"], "cancelled": s["cancelled"],
        "editors": s["editors"].as_object().map(|e| e.keys().cloned().collect::<Vec<_>>()).unwrap_or_default(),
        "queued": left(live, &q),
        "waiting": q.waiting.as_ref().map(|(_, p)| {
            let mut by: Vec<String> = id(&p["by"]).into_iter().chain(ids(&p["also"])).map(|u| u.to_string()).collect();
            by.dedup();
            json!({"by": by})
        }),
    });
    if let Some(d) = &q.sending {
        out["sending"] = json!({
            "items": d.items.keys().collect::<Vec<_>>(),
            "roles": d.roles.keys().collect::<Vec<_>>(),
            "role_order": d.role_order.is_some(),
            "server": d.server.is_some(),
        });
    }
    Ok(out)
}

#[cfg(test)]
#[path = "push_queue_tests.rs"]
mod tests;
