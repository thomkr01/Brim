//! The DM way: Brim asks one question per DM message. The member's place is a row of
//! `form_drafts` with `via = 'dm'`; a member has one DM form at a time, so a typed DM finds it.
use super::*;

/// The `step` of a DM draft that shows all answers with Send and Change.
pub const DM_SUMMARY: i16 = -1;

impl Body {
    /// The next question to ask in a DM: the first one with no entry in `answers` (a skipped
    /// question and a read text block hold null). None: every question has its entry.
    pub fn next_dm(&self, answers: &Map<String, Value>) -> Option<usize> {
        self.questions
            .iter()
            .position(|q| !answers.contains_key(&q.id))
    }
}

/// A member's DM form half way.
pub struct DmDraft {
    pub form: i64,
    pub guild: i64,
    pub name: String,
    pub body: Body,
    pub draft: Draft,
    /// False: the 30 minutes ran out.
    pub live: bool,
}

type DmRow = (
    i64,
    i64,
    String,
    Json<Body>,
    Json<Map<String, Value>>,
    i16,
    String,
    DateTime<Utc>,
    bool,
);

/// The member's DM draft, also one that ran out and is not pruned yet.
pub async fn dm_draft(pool: &PgPool, user: i64) -> Result<Option<DmDraft>> {
    let row: Option<DmRow> = sqlx::query_as(
        "SELECT d.form_id, f.guild_id, f.name, f.body, d.answers, d.step, d.seen, d.started_at,
                d.expires_at > now()
         FROM form_drafts d JOIN forms f ON f.id = d.form_id
         WHERE d.user_id = $1 AND d.via = 'dm' ORDER BY d.expires_at DESC LIMIT 1",
    )
    .bind(user)
    .fetch_optional(pool)
    .await?;
    Ok(row.map(
        |(form, guild, name, Json(body), Json(answers), step, seen, started_at, live)| DmDraft {
            form,
            guild,
            name,
            body,
            draft: Draft {
                answers,
                step,
                seen,
                started_at,
            },
            live,
        },
    ))
}

/// Starts a DM form at `step`. The member's other DM form ends, so a typed DM has one place to go.
pub async fn dm_begin(pool: &PgPool, form: i64, user: i64, seen: &str, step: i16) -> Result<()> {
    let mut tx = pool.begin().await?;
    sqlx::query("DELETE FROM form_drafts WHERE user_id = $1 AND via = 'dm' AND form_id <> $2")
        .bind(user)
        .bind(form)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO form_drafts (form_id, user_id, via, answers, step, seen, started_at, expires_at)
         VALUES ($1, $2, 'dm', '{}', $3, $4, now(), now() + make_interval(mins => $5))
         ON CONFLICT (user_id, form_id) DO UPDATE SET via = 'dm', answers = '{}', step = $3,
           seen = $4, started_at = now(), expires_at = now() + make_interval(mins => $5)",
    )
    .bind(form)
    .bind(user)
    .bind(step)
    .bind(seen)
    .bind(DRAFT_MINUTES as i32)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

/// Moves a DM form from step `from` to step `to` with these answers, and the 30 minutes start
/// again. False: another message or button moved it first, or it ran out.
pub async fn dm_move(
    pool: &PgPool,
    form: i64,
    user: i64,
    from: i16,
    answers: &Map<String, Value>,
    to: i16,
) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE form_drafts SET answers = $4, step = $5, expires_at = now() + make_interval(mins => $6)
         WHERE form_id = $1 AND user_id = $2 AND via = 'dm' AND step = $3 AND expires_at > now()",
    )
    .bind(form)
    .bind(user)
    .bind(from)
    .bind(Json(answers))
    .bind(to)
    .bind(DRAFT_MINUTES as i32)
    .execute(pool)
    .await?;
    Ok(done.rows_affected() > 0)
}

/// The server of a form. A DM button names only the form.
pub async fn form_guild(pool: &PgPool, form: i64) -> Result<Option<i64>> {
    Ok(
        sqlx::query_scalar("SELECT guild_id FROM forms WHERE id = $1")
            .bind(form)
            .fetch_optional(pool)
            .await?,
    )
}
