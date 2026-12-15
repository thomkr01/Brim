//! The bot owner's list of people's own data requests (`/mydata` in a DM, security review). An
//! approve or deny only records the decision and queues a `data_request` job: the bot deletes or
//! collects the data and DMs the person. Only an approved delete also ends the person's dashboard
//! logins here, because the bot's role may not delete them.
use crate::{api::Res, auth::Sess, ApiError, AppState};
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use brim_core::{jobs, persondata};
use serde_json::{json, Map, Value};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/data-requests", get(list))
        .route("/api/data-requests/{id}/{decision}", post(decide))
}

async fn bot_owner(st: &AppState, s: &Sess) -> Result<(), ApiError> {
    if crate::update::is_bot_owner(st, s).await {
        Ok(())
    } else {
        Err(ApiError::Forbidden(
            "only the bot owner can answer data requests",
        ))
    }
}

type Row = (
    i64,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<Value>,
);

/// Open requests with what each would touch per table, then the 50 newest answered ones.
async fn list(State(st): State<AppState>, s: Sess) -> Res {
    bot_owner(&st, &s).await?;
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, user_id::text, username, kind, status, created_at::text, decided_at::text, result
         FROM data_requests ORDER BY status <> 'pending', created_at DESC LIMIT 100",
    )
    .fetch_all(&st.db)
    .await?;
    let mut out = vec![];
    // Counts for the 20 newest open requests only, so many requests cannot slow the page.
    let mut counted = 0;
    for (id, user, name, kind, status, at, decided, result) in rows {
        let found = if status == "pending" && counted < 20 {
            counted += 1;
            Some(found(&st, user.parse().unwrap_or(0), &kind).await?)
        } else {
            None
        };
        out.push(
            json!({"id": id, "user_id": user, "username": name, "kind": kind, "status": status,
            "created_at": at, "decided_at": decided, "result": result, "found": found}),
        );
    }
    Ok(Json(json!(out)))
}

/// {table.column: rows} the request would show or delete; a kept place is marked "(kept)".
async fn found(st: &AppState, user: i64, kind: &str) -> Result<Value, ApiError> {
    let mut m = Map::new();
    for p in persondata::PLACES {
        if (kind == "show" && !p.show) || (kind == "delete" && !p.delete && !p.show) {
            continue;
        }
        let n: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(persondata::count_sql(p)))
            .bind(user)
            .fetch_one(&st.db)
            .await?;
        if n > 0 {
            let kept = if kind == "delete" && !p.delete {
                " (kept)"
            } else {
                ""
            };
            m.insert(format!("{}.{}{kept}", p.table, p.col), json!(n));
        }
    }
    Ok(Value::Object(m))
}

/// `approve` or `deny`, bot owner with a fresh 2FA step-up. The job is queued with the decision.
async fn decide(
    State(st): State<AppState>,
    s: Sess,
    Path((id, decision)): Path<(i64, String)>,
) -> Res {
    bot_owner(&st, &s).await?;
    if !s.stepped_up {
        return Err(ApiError::StepUp);
    }
    let status = match decision.as_str() {
        "approve" => "approved",
        "deny" => "denied",
        _ => return Err(ApiError::NotFound),
    };
    let mut tx = st.db.begin().await?;
    let done: Option<(i64, String)> = sqlx::query_as(
        "UPDATE data_requests SET status = $2, decided_by = $3, decided_at = now()
         WHERE id = $1 AND status = 'pending' RETURNING user_id, kind",
    )
    .bind(id)
    .bind(status)
    .bind(s.user_id)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((user, kind)) = done else {
        return Err(ApiError::BadRequest(
            "this request was already answered".into(),
        ));
    };
    // The person's dashboard logins go here: the bot's role may not delete them, so the bot's
    // delete job leaves them out (`persondata::PLACES`). A login made after this approval is the
    // person's new choice and stays.
    if status == "approved" && kind == "delete" {
        sqlx::query("DELETE FROM dash_session WHERE user_id = $1")
            .bind(user)
            .execute(&mut *tx)
            .await?;
        // Their dashboard 2FA goes too: the delete also takes their staff roles, so it guards
        // nothing. Not the bot owner's own, who answers this page.
        sqlx::query("DELETE FROM dash_totp WHERE user_id = $1 AND user_id <> $2")
            .bind(user)
            .bind(s.user_id)
            .execute(&mut *tx)
            .await?;
    }
    let p = json!({"id": id, "by": s.user_id.to_string()});
    jobs::enqueue(
        &mut *tx,
        0,
        "data_request",
        p,
        chrono::Utc::now().timestamp(),
    )
    .await?;
    tx.commit().await?;
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An approved delete ends the person's dashboard logins at once; a show request keeps them.
    #[tokio::test]
    async fn an_approved_delete_ends_the_dashboard_logins() {
        let Some((st, s, _)) = crate::api::g3_handler_tests::setup(9_481_000_000).await else {
            return;
        };
        st.discord.memo.lock().unwrap().insert(
            "/applications/@me".into(),
            (
                std::time::Instant::now() + std::time::Duration::from_secs(60),
                Some(json!({"owner": {"id": s.user_id.to_string()}})),
            ),
        );
        let user = 9_482_000_000 + std::process::id() as i64;
        let logins = || async {
            sqlx::query_scalar::<_, i64>("SELECT count(*) FROM dash_session WHERE user_id = $1")
                .bind(user)
                .fetch_one(&st.db)
                .await
                .unwrap()
        };
        sqlx::query("INSERT INTO dash_session (id, user_id, username, access_token, csrf, expires_at) VALUES ('dr-' || $1::text, $1, 'm', 'x', 'x', now() + interval '1 day')")
            .bind(user)
            .execute(&st.db)
            .await
            .unwrap();
        let mut ids = vec![];
        for kind in ["show", "delete"] {
            let id: i64 = sqlx::query_scalar("INSERT INTO data_requests (user_id, username, kind) VALUES ($1, 'm', $2) RETURNING id")
                .bind(user)
                .bind(kind)
                .fetch_one(&st.db)
                .await
                .unwrap();
            let Json(answer) = decide(State(st.clone()), s.clone(), Path((id, "approve".into())))
                .await
                .unwrap();
            assert_eq!(answer["ok"], true);
            ids.push(id);
            assert_eq!(logins().await, i64::from(kind == "show"), "{kind}");
        }
        sqlx::query("DELETE FROM scheduled_jobs WHERE kind = 'data_request' AND (payload->>'id')::bigint = ANY($1)")
            .bind(&ids)
            .execute(&st.db)
            .await
            .unwrap();
        sqlx::query("DELETE FROM data_requests WHERE user_id = $1")
            .bind(user)
            .execute(&st.db)
            .await
            .unwrap();
    }
}
