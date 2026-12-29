//! The channel of a form that opens later: where staff announce the coming form by hand, and where
//! Brim posts the form's button when it opens. The choice is `Body::channel`; what Brim did is in
//! the `channel_*` columns of `forms`. The bot's job [`CHANNEL_JOB`] makes both agree.
use super::*;

/// Makes the channel and the panel post of a form match its state. Payload `{"id": form}`, or
/// `{"gone": {"channel": id, "message": id, "made": bool}}` for a form that was deleted.
pub const CHANNEL_JOB: &str = "form_channel";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    None,
    /// A channel the staff picked: Brim never changes or removes it.
    Pick,
    /// Brim makes the channel and removes it when the form closes.
    Made,
}

/// The choice staff make in the form editor.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub mode: Mode,
    /// The picked channel (only with [`Mode::Pick`]).
    pub id: Option<Id<ChannelMarker>>,
}

impl Choice {
    pub fn problem(&self) -> Option<&'static str> {
        match (self.mode, self.id) {
            (Mode::Pick, None) => Some("Pick a channel, or choose another option."),
            (Mode::None | Mode::Made, Some(_)) => Some("Only a picked channel has an id."),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Open,
    /// Opens at a time ahead (or the open job is about to run).
    Planned,
    /// Closed by its close time, by hand, or never opened.
    Closed,
}

/// Where a form is in its life. A form with an open time and no passed close time is still
/// planned in the seconds before its open job runs, so a made channel never goes in that gap.
pub fn phase(
    open: bool,
    opens_at: Option<DateTime<Utc>>,
    closes_at: Option<DateTime<Utc>>,
    now: DateTime<Utc>,
) -> Phase {
    if open {
        Phase::Open
    } else if opens_at.is_some() && closes_at.is_none_or(|c| c > now) {
        Phase::Planned
    } else {
        Phase::Closed
    }
}

impl Form {
    pub fn phase(&self, now: DateTime<Utc>) -> Phase {
        phase(self.open, self.opens_at, self.closes_at, now)
    }
}

/// Queues the job for a form unless one waits already (one run covers every change before it).
/// Only a form that uses a channel, or still holds one, needs it.
pub async fn queue(db: &mut sqlx::PgConnection, guild: i64, id: i64) -> Result<()> {
    sqlx::query(
        "INSERT INTO scheduled_jobs (guild_id, kind, payload, run_at)
         SELECT $1, $2, jsonb_build_object('id', f.id), now() FROM forms f
         WHERE f.id = $3 AND f.guild_id = $1
           AND (f.body->'channel'->>'mode' IN ('pick', 'made') OR f.channel_id IS NOT NULL)
           AND NOT EXISTS (SELECT 1 FROM scheduled_jobs j
             WHERE j.guild_id = $1 AND j.kind = $2 AND j.payload->>'id' = $3::text
               AND (j.waiting OR j.locked_until IS NULL OR j.locked_until < now()))",
    )
    .bind(guild)
    .bind(CHANNEL_JOB)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// What Brim did, written by the bot. `None` clears. False: the form is gone.
pub async fn record(
    pool: &PgPool,
    id: i64,
    channel: Option<i64>,
    made: bool,
    panel: Option<i64>,
) -> Result<bool> {
    let done = sqlx::query(
        "UPDATE forms SET channel_id = $2, channel_made = $3, channel_panel = $4 WHERE id = $1",
    )
    .bind(id)
    .bind(channel)
    .bind(made)
    .bind(panel)
    .execute(pool)
    .await?;
    // False: the form is gone.
    Ok(done.rows_affected() > 0)
}

pub async fn set_issue(pool: &PgPool, id: i64, issue: Option<&str>) -> Result<()> {
    sqlx::query(
        "UPDATE forms SET channel_issue = $2 WHERE id = $1 AND channel_issue IS DISTINCT FROM $2",
    )
    .bind(id)
    .bind(issue)
    .execute(pool)
    .await?;
    Ok(())
}

/// A made channel that was deleted by hand: forget it, so the job makes it again. Returns the
/// forms it reset.
pub async fn forget_gone(pool: &PgPool, guild: i64, live: &[i64]) -> Result<Vec<i64>> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "UPDATE forms SET channel_id = NULL, channel_made = false, channel_panel = NULL
         WHERE guild_id = $1 AND channel_made AND NOT (channel_id = ANY($2)) RETURNING id",
    )
    .bind(guild)
    .bind(live)
    .fetch_all(pool)
    .await?;
    Ok(ids)
}

/// A channel made again in place of `old`: the forms that held it take `new`, and their job posts
/// the button there.
pub async fn moved(pool: &PgPool, guild: i64, old: i64, new: i64) -> Result<()> {
    let mut tx = pool.begin().await?;
    let ids: Vec<i64> = sqlx::query_scalar(
        "UPDATE forms SET channel_id = $3, channel_panel = NULL
         WHERE guild_id = $1 AND channel_id = $2 RETURNING id",
    )
    .bind(guild)
    .bind(old)
    .bind(new)
    .fetch_all(&mut *tx)
    .await?;
    for id in ids {
        queue(&mut tx, guild, id).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Forms of a server whose made channel is not among `live` (the server's channel ids): the
/// Overview row.
pub async fn gone(pool: &PgPool, guild: i64, live: &[i64]) -> Result<Vec<(i64, String)>> {
    Ok(sqlx::query_as(
        "SELECT id, name FROM forms
         WHERE guild_id = $1 AND channel_made AND NOT (channel_id = ANY($2)) ORDER BY id LIMIT 10",
    )
    .bind(guild)
    .bind(live)
    .fetch_all(pool)
    .await?)
}

/// `form-` and the name in lower case with dashes, at most 100 characters.
pub fn channel_name(form: &str) -> String {
    let mut slug = String::new();
    for c in form.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-');
    let name = if slug.is_empty() {
        "form".to_string()
    } else {
        format!("form-{slug}")
    };
    name.chars()
        .take(100)
        .collect::<String>()
        .trim_end_matches('-')
        .to_string()
}
