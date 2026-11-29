//! The one count of every copy (migration 4110, `brim_core::count`). On every copy: what this copy
//! last sent, for its bot owner. On the owner's main copy (`COUNT_OWNER_KEY` set): an hourly read
//! of the other copies' totals from the count Worker into `count_mirror`, and the Installs list
//! with Count and Drop.
use crate::{api::Res, auth::Sess, update::is_bot_owner, ApiError, AppState};
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use serde_json::{json, Value};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/count", get(status))
        .route("/api/count/installs/{id}/{what}", post(decide))
}

fn owner_key() -> Option<String> {
    std::env::var("COUNT_OWNER_KEY")
        .ok()
        .filter(|k| !k.is_empty())
}

fn client() -> &'static reqwest::Client {
    static C: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("a plain client builds")
    })
}

/// One call to the Worker's owner routes.
async fn worker(method: reqwest::Method, path: &str) -> anyhow::Result<Value> {
    let (Some(url), Some(key)) = (brim_core::count::url(), owner_key()) else {
        anyhow::bail!("this copy does not hold the one count");
    };
    let r = client()
        .request(method, format!("{url}{path}"))
        .bearer_auth(key)
        .send()
        .await?;
    let s = r.status();
    let v: Value = r.json().await.unwrap_or(Value::Null);
    anyhow::ensure!(
        s.is_success(),
        "the count Worker answered {s}: {}",
        v["error"]
    );
    Ok(v)
}

/// One total of the Worker: group, day, kind, cause, number, servers.
type Total = (String, String, String, String, i64, i64);
/// The same as six columns, for one insert.
type Cols = (
    Vec<String>,
    Vec<chrono::NaiveDate>,
    Vec<String>,
    Vec<String>,
    Vec<i64>,
    Vec<i64>,
);
/// This copy's install id, when it last sent, and the last page.
type Sent = (
    Vec<u8>,
    Option<chrono::DateTime<chrono::Utc>>,
    Option<Value>,
);

/// Each hour: the totals that changed since the last read go into `count_mirror`.
pub async fn run(st: AppState) {
    if owner_key().is_none() || brim_core::count::url().is_none() {
        return;
    }
    let mut tick = tokio::time::interval(std::time::Duration::from_secs(3600));
    loop {
        tick.tick().await;
        if let Err(e) = pull(&st).await {
            tracing::warn!(error = %e, "reading the one count failed");
        }
    }
}

/// Reads the changed totals, page by page. This copy's own install is left out by the Worker:
/// its numbers come from this database.
async fn pull(st: &AppState) -> anyhow::Result<()> {
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    let own: Option<Vec<u8>> = sqlx::query_scalar("select id from count_install")
        .fetch_optional(&st.db)
        .await?;
    let own = own.map(|i| brim_core::count::hex(&i)).unwrap_or_default();
    loop {
        let after: String =
            sqlx::query_scalar("select coalesce((select after from count_pull), '')")
                .fetch_one(&st.db)
                .await?;
        let v = worker(
            reqwest::Method::GET,
            &format!("/owner/totals?own={own}&after={}", url_encode(&after)),
        )
        .await?;
        let rows: Vec<Total> = serde_json::from_value(v["rows"].clone())?;
        let mut cols: Cols = Default::default();
        for (g, d, k, f, n, sv) in rows {
            // A row that is not a real day is left out; the others still go in.
            let Ok(d) = d.parse::<chrono::NaiveDate>() else {
                tracing::warn!(day = %d, "the count Worker sent a day that does not exist");
                continue;
            };
            cols.0.push(g);
            cols.1.push(d);
            cols.2.push(k);
            cols.3.push(f);
            cols.4.push(n);
            cols.5.push(sv);
        }
        let next = v["after"].to_string();
        anyhow::ensure!(next.len() <= 400, "the count Worker sent a long cursor");
        let mut tx = st.db.begin().await?;
        sqlx::query(
            "insert into count_mirror (grp, day, kind, feature, n, servers)
             select g, d, k, f, n, s
             from unnest($1::text[], $2::date[], $3::text[], $4::text[], $5::bigint[], $6::bigint[])
               as t(g, d, k, f, n, s)
             where g in ('verified', 'other')
             on conflict (grp, day, kind, feature) do update set n = excluded.n, servers = excluded.servers",
        )
        .bind(&cols.0)
        .bind(&cols.1)
        .bind(&cols.2)
        .bind(&cols.3)
        .bind(&cols.4)
        .bind(&cols.5)
        .execute(&mut *tx)
        .await?;
        sqlx::query(
            "insert into count_pull (after) values ($1) on conflict (one) do update set after = excluded.after",
        )
        .bind(&next)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        // A cursor that does not move would read the same page again.
        if v["more"] != true || next == after {
            return Ok(());
        }
    }
}

/// The cursor as a query value: it is JSON, so its quotes and commas are escaped.
fn url_encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

async fn bot_owner(st: &AppState, s: &Sess) -> Result<(), ApiError> {
    if is_bot_owner(st, s).await {
        Ok(())
    } else {
        Err(ApiError::Forbidden(
            "only the bot owner sees what Brim sends",
        ))
    }
}

/// What this copy last sent and, on the owner's main copy, the list of installs.
async fn status(State(st): State<AppState>, s: Sess) -> Res {
    bot_owner(&st, &s).await?;
    let row: Option<Sent> = sqlx::query_as("select id, last_sent_at, last_body from count_install")
        .fetch_optional(&st.db)
        .await?;
    let (id, at, body) = match row {
        Some((id, at, body)) => (Some(brim_core::count::hex(&id)[..8].to_string()), at, body),
        None => (None, None, None),
    };
    let mut out = json!({ "id": id, "last_sent_at": at, "last_body": body, "central": owner_key().is_some() });
    if owner_key().is_some() {
        match worker(reqwest::Method::GET, "/owner/installs").await {
            Ok(v) => out["installs"] = v,
            Err(e) => {
                tracing::warn!(error = %e, "reading the installs failed");
                out["error"] = json!("The list of copies could not be read. Try again later.");
            }
        }
    }
    Ok(Json(out))
}

/// Count (a held copy counts again) or Drop (its numbers leave the count for good). Bot owner,
/// with a fresh 2FA code: both change the one count.
async fn decide(
    State(st): State<AppState>,
    s: Sess,
    Path((id, what)): Path<(String, String)>,
) -> Res {
    bot_owner(&st, &s).await?;
    if !s.stepped_up {
        return Err(ApiError::StepUp);
    }
    if !(id.len() == 32
        && id
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
        || !matches!(what.as_str(), "count" | "drop")
    {
        return Err(ApiError::NotFound);
    }
    worker(
        reqwest::Method::POST,
        &format!("/owner/installs/{id}/{what}"),
    )
    .await
    .map_err(ApiError::Internal)?;
    // The change shows at once, not at the next hourly read.
    pull(&st).await.map_err(ApiError::Internal)?;
    Ok(Json(json!({ "ok": true })))
}
