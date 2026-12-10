//! What the dashboard's Forms page reads and writes beside the form itself: the list with the
//! open responses, one page of responses, accept and deny, templates and delete.
use super::*;

/// Saved form setups per server (abuse limit).
pub const MAX_TEMPLATES: i64 = 50;
/// The reason staff give with a decision.
pub const MAX_REASON: usize = 500;
/// Responses on one page of the dashboard.
pub const PAGE: i64 = 25;

/// A form and the number of its responses that wait for a decision.
#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct Row {
    #[sqlx(flatten)]
    #[serde(flatten)]
    pub form: Form,
    pub waiting: i64,
}

impl Form {
    /// The form as the dashboard saves it, so a small change is a change of this value.
    pub fn setup(&self) -> Setup {
        Setup {
            kind: if self.kind == "application" {
                Kind::Application
            } else {
                Kind::Form
            },
            name: self.name.clone(),
            description: self.description.clone(),
            // A form that opens later is closed until then, but staff still mean it to accept.
            open: self.open || self.opens_at.is_some_and(|t| t > Utc::now()),
            body: self.body.0.clone(),
            opens_at: self.opens_at,
            closes_at: self.closes_at,
        }
    }
}

/// Every form of the server with its waiting responses (at most [`MAX_FORMS`] rows).
pub async fn list(pool: &PgPool, guild: i64) -> Result<Vec<Row>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS}, (SELECT count(*) FROM form_responses r
            WHERE r.form_id = forms.id AND r.status = 'open') AS waiting
         FROM forms WHERE guild_id = $1 ORDER BY id"
    )))
    .bind(guild)
    .fetch_all(pool)
    .await?)
}

/// Deletes a form with its responses and drafts. False: no such form in this server.
/// Deletes a form. `None` when there is none; else the panels whose button for it was taken off,
/// so the caller edits their posts (an empty panel goes as a whole).
pub async fn delete(pool: &PgPool, guild: i64, id: i64) -> Result<Option<Vec<i64>>> {
    // Brim's channel and panel post go with the form: the job gets what to remove.
    let mut tx = pool.begin().await?;
    // The review posts lose their buttons, which would only answer "out of date" (newest 200).
    let posts: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT review_channel, review_msg FROM form_responses r JOIN forms f ON f.id = r.form_id
         WHERE r.form_id = $1 AND f.guild_id = $2 AND r.review_channel IS NOT NULL AND r.review_msg > 0
         ORDER BY r.id DESC LIMIT 200",
    )
    .bind(id)
    .bind(guild)
    .fetch_all(&mut *tx)
    .await?;
    let gone: Option<(Option<i64>, bool, Option<i64>)> = sqlx::query_as(
        "DELETE FROM forms WHERE id = $1 AND guild_id = $2
         RETURNING channel_id, channel_made, channel_panel",
    )
    .bind(id)
    .bind(guild)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((channel, made, message)) = gone else {
        return Ok(None);
    };
    if let Some(channel) = channel {
        let p = serde_json::json!({"gone": {"channel": channel, "message": message, "made": made}});
        crate::jobs::enqueue(&mut *tx, guild, CHANNEL_JOB, p, Utc::now().timestamp()).await?;
    }
    if !posts.is_empty() {
        let p = serde_json::json!({ "posts": posts });
        crate::jobs::enqueue(&mut *tx, guild, POSTS_GONE_JOB, p, Utc::now().timestamp()).await?;
    }
    // Its buttons leave every panel, so a panel never offers a form that is gone.
    let panels: Vec<i64> = sqlx::query_scalar(
        "UPDATE form_panels SET forms = array_remove(forms, $1),
                message = coalesce((SELECT jsonb_agg(b) FROM jsonb_array_elements(message) b
                                    WHERE (b->>'form')::bigint <> $1), '[]'::jsonb)
         WHERE guild_id = $2 AND $1 = ANY (forms) RETURNING id",
    )
    .bind(id)
    .bind(guild)
    .fetch_all(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(panels))
}

/// One response as staff read it. `user_id` is NULL on an anonymous form.
#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct Response {
    pub id: i64,
    pub number: i32,
    pub user_id: Option<i64>,
    pub status: String,
    pub answers: Value,
    pub via: String,
    pub submitted_at: DateTime<Utc>,
    pub decided_by: Option<i64>,
    pub decided_at: Option<DateTime<Utc>>,
    pub reason: Option<String>,
    pub ticket_number: Option<i32>,
    pub ticket_note: Option<String>,
}

/// One page of responses, newest first, and the number of all that match. `status`: only these.
pub async fn responses(
    pool: &PgPool,
    guild: i64,
    form: i64,
    status: Option<&str>,
    page: i64,
) -> Result<(Vec<Response>, i64)> {
    let rows = sqlx::query_as(
        "SELECT id, number, user_id, status, answers, via, submitted_at, decided_by, decided_at, reason,
           ticket_number, ticket_note FROM form_responses WHERE form_id = $1 AND guild_id = $2 AND ($3::text IS NULL OR status = $3)
         ORDER BY number DESC LIMIT $4 OFFSET $5",
    )
    .bind(form)
    .bind(guild)
    .bind(status)
    .bind(PAGE)
    .bind(page.max(0).saturating_mul(PAGE))
    .fetch_all(pool)
    .await?;
    let total = sqlx::query_scalar(
        "SELECT count(*) FROM form_responses
         WHERE form_id = $1 AND guild_id = $2 AND ($3::text IS NULL OR status = $3)",
    )
    .bind(form)
    .bind(guild)
    .bind(status)
    .fetch_one(pool)
    .await?;
    Ok((rows, total))
}

/// Accepts or denies an open response of an application. A reviewer cannot decide their own.
pub async fn decide(
    pool: &PgPool,
    guild: i64,
    form: i64,
    id: i64,
    by: i64,
    accept: bool,
    reason: &str,
) -> Result<Result<(), String>> {
    let reason = reason.trim();
    if long(reason, MAX_REASON) {
        return Ok(Err(format!(
            "The reason is longer than {MAX_REASON} characters."
        )));
    }
    let row: Option<(String, String, Option<i64>)> = sqlx::query_as(
        "SELECT f.kind, r.status, r.user_id FROM form_responses r JOIN forms f ON f.id = r.form_id
         WHERE r.id = $1 AND r.form_id = $2 AND r.guild_id = $3",
    )
    .bind(id)
    .bind(form)
    .bind(guild)
    .fetch_optional(pool)
    .await?;
    let Some((kind, status, user)) = row else {
        return Ok(Err("This response does not exist anymore.".into()));
    };
    if kind != Kind::Application.as_str() {
        return Ok(Err("Only applications are accepted or denied.".into()));
    }
    if user == Some(by) {
        return Ok(Err("You cannot decide your own response.".into()));
    }
    if status != "open" {
        return Ok(Err("This response was decided already.".into()));
    }
    // The status is checked again here: two reviewers can press at once, and the first one wins.
    // The job that tells the member and edits the review post is queued with the decision, so a
    // decision on the dashboard and one on Discord both reach the member.
    let mut tx = pool.begin().await?;
    let done = sqlx::query(
        "UPDATE form_responses SET status = $2, decided_by = $3, decided_at = now(),
           reason = NULLIF($4, '') WHERE id = $1 AND status = 'open'",
    )
    .bind(id)
    .bind(if accept { "accepted" } else { "denied" })
    .bind(by)
    .bind(reason)
    .execute(&mut *tx)
    .await?;
    if done.rows_affected() == 0 {
        return Ok(Err("This response was decided already.".into()));
    }
    let now = Utc::now().timestamp();
    crate::jobs::enqueue(
        &mut *tx,
        guild,
        DECIDED_JOB,
        serde_json::json!({"id": id}),
        now,
    )
    .await?;
    tx.commit().await?;
    Ok(Ok(()))
}

/// The member withdraws their open applications of `form`. The review post loses its Accept and
/// Deny buttons by the same job as a decision. False when nothing waits.
pub async fn withdraw(pool: &PgPool, guild: i64, form: i64, user: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "UPDATE form_responses SET status = 'withdrawn', decided_at = now()
         WHERE form_id = $1 AND guild_id = $2 AND user_id = $3 AND status = 'open'
           AND form_id IN (SELECT id FROM forms WHERE kind = 'application')
         RETURNING id",
    )
    .bind(form)
    .bind(guild)
    .bind(user)
    .fetch_all(&mut *tx)
    .await?;
    // A form that takes several answers can have more than one waiting: each post is drawn again.
    for id in &ids {
        crate::jobs::enqueue(
            &mut *tx,
            guild,
            DECIDED_JOB,
            serde_json::json!({"id": id}),
            Utc::now().timestamp(),
        )
        .await?;
    }
    tx.commit().await?;
    Ok(!ids.is_empty())
}

/// Whether the member has an application of `form` that waits for a decision.
pub async fn waits(pool: &PgPool, guild: i64, form: i64, user: i64) -> Result<bool> {
    Ok(waiting(pool, guild, form, user).await?.is_some())
}

/// The answers of the member's application of `form` that waits for a decision. Only the
/// member's own row: the caller passes the logged-in user.
pub async fn waiting(
    pool: &PgPool,
    guild: i64,
    form: i64,
    user: i64,
) -> Result<Option<serde_json::Map<String, serde_json::Value>>> {
    let row: Option<sqlx::types::Json<serde_json::Map<String, serde_json::Value>>> =
        sqlx::query_scalar(
            "SELECT r.answers FROM form_responses r JOIN forms f ON f.id = r.form_id
             WHERE r.form_id = $1 AND r.guild_id = $3 AND r.user_id = $2 AND r.status = 'open'
               AND f.kind = 'application'
             ORDER BY r.id DESC LIMIT 1",
        )
        .bind(form)
        .bind(user)
        .bind(guild)
        .fetch_optional(pool)
        .await?;
    Ok(row.map(|j| j.0))
}

/// What a template keeps: the form without its name and times.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Template {
    pub kind: Kind,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub body: Body,
}

#[derive(Clone, Debug, sqlx::FromRow, Serialize)]
pub struct TemplateRow {
    pub id: i64,
    pub name: String,
    pub body: Json<Template>,
}

pub async fn templates(pool: &PgPool, guild: i64) -> Result<Vec<TemplateRow>> {
    Ok(
        sqlx::query_as("SELECT id, name, body FROM form_templates WHERE guild_id = $1 ORDER BY id")
            .bind(guild)
            .fetch_all(pool)
            .await?,
    )
}

/// Saves the setup as a template named like the setup, or says which limit it breaks.
pub async fn save_template(
    pool: &PgPool,
    guild: i64,
    by: i64,
    s: &Setup,
) -> Result<Result<i64, String>> {
    if let Some(p) = s.problem(Utc::now()) {
        return Ok(Err(p));
    }
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('form_templates:' || $1::text, 0))")
        .bind(guild)
        .execute(&mut *tx)
        .await?;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM form_templates WHERE guild_id = $1")
        .bind(guild)
        .fetch_one(&mut *tx)
        .await?;
    if n >= MAX_TEMPLATES {
        return Ok(Err(format!(
            "This server has {n} templates. The limit is {MAX_TEMPLATES}."
        )));
    }
    // A template never carries the roles a form gives: an Admin sets them on the form itself.
    let mut body = s.body.clone();
    body.roles_on_submit.clear();
    let t = Template {
        kind: s.kind,
        description: s.description.clone(),
        body,
    };
    let id = sqlx::query_scalar(
        "INSERT INTO form_templates (guild_id, name, body, created_by) VALUES ($1, $2, $3, $4) RETURNING id",
    )
    .bind(guild)
    .bind(s.name.trim())
    .bind(Json(&t))
    .bind(by)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Ok(id))
}

pub async fn delete_template(pool: &PgPool, guild: i64, id: i64) -> Result<bool> {
    let r = sqlx::query("DELETE FROM form_templates WHERE id = $1 AND guild_id = $2")
        .bind(id)
        .bind(guild)
        .execute(pool)
        .await?;
    Ok(r.rows_affected() > 0)
}
