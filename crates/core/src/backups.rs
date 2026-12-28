//! Backup reads that the bot and the dashboard share: the image a restore uses ([`Former`]) and
//! what a load would change ([`preview`]). One definition, so the dashboard's preview and the bot's
//! `backups load` never say different things.
use brim_antinuke::{describe, plan, Image, OverwriteImg};
use chrono::{DateTime, Utc};
use serde_json::Value;
use sqlx::PgPool;

/// Roles that were the Staff role (`permits::former_staff_roles`): an image taken before one
/// stopped being it holds the Staff role's channel access, and the role is no longer guarded, so
/// anyone with Manage Roles could hand that access out. Every read of a backup image for a
/// restore drops those overwrites ([`Former::strip`]); later grants stay.
/// [`Former::image`] also drops the channels of tickets closed since: Brim deleted them, and a
/// restore must not make them again.
pub struct Former(Vec<(u64, DateTime<Utc>)>, Vec<i64>);

impl Former {
    pub async fn of(pool: &PgPool, guild: i64) -> sqlx::Result<Self> {
        let rows = crate::permits::former_staff_roles(pool, guild).await?;
        // Someone closed it: a ticket that ended only because its channel went comes back.
        let closed = sqlx::query_scalar(
            "SELECT channel_id FROM tickets
             WHERE guild_id = $1 AND status = 'closed' AND closed_by IS NOT NULL AND channel_id IS NOT NULL",
        )
        .bind(guild)
        .fetch_all(pool)
        .await?;
        let roles = rows.into_iter().map(|(r, at)| (r as u64, at)).collect();
        Ok(Self(roles, closed))
    }

    /// Drops from `overwrites` (of an image taken at `taken`) the former Staff roles' ones.
    pub fn strip(&self, overwrites: &mut Vec<OverwriteImg>, taken: DateTime<Utc>) {
        overwrites
            .retain(|o| !(o.is_role && self.0.iter().any(|(r, at)| *r == o.target && taken < *at)));
    }

    pub fn image(&self, mut image: Image, taken: DateTime<Utc>) -> Image {
        image.channels.retain(|c| !self.1.contains(&(c.id as i64)));
        for c in &mut image.channels {
            self.strip(&mut c.overwrites, taken);
        }
        image
    }
}

/// How many custom messages a backup's message copy holds (`backups.messages`).
pub fn messages(copy: &Value) -> usize {
    copy["embeds"].as_array().map_or(0, Vec::len)
}

/// What loading a backup would do.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Preview {
    /// One line per change to roles, channels and server settings.
    pub lines: Vec<String>,
    /// The custom messages of the backup, when it has a message copy: a load replaces the custom
    /// messages, schedules, triggers, stickies, tags and edited bot messages with it.
    pub messages: Option<usize>,
}

impl Preview {
    /// The server already matches the backup and the backup holds no messages to load.
    pub fn nothing(&self) -> bool {
        self.lines.is_empty() && self.messages.is_none()
    }

    /// The sentence that names the message part of a load.
    pub fn messages_line(&self) -> Option<String> {
        self.messages.map(|n| {
            format!("The custom messages, schedules, triggers, stickies, tags and edited bot messages are replaced by the backup's ({n} custom messages).")
        })
    }
}

/// What loading the backup `image` (taken at `taken`, with its message copy) into `live` would
/// change, read the way the load reads it: former Staff role access left out, the objects a
/// restore keeps (`sections::restore_keep`) kept. `config` is the server's current config.
pub async fn preview(
    pool: &PgPool,
    guild: i64,
    (image, taken, copy): (Image, DateTime<Utc>, Option<&Value>),
    live: &Image,
    config: &Value,
) -> sqlx::Result<Preview> {
    let image = Former::of(pool, guild).await?.image(image, taken);
    let keep = crate::sections::restore_keep(pool, guild, config).await?;
    Ok(Preview {
        lines: describe(&plan(&image, live, &keep, false), live),
        messages: copy.map(messages),
    })
}
