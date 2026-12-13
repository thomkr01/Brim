//! Temporary voice channels: the settings of the `voice` section and Brim's records of the
//! channels it made (migration 4141). A row lives as long as its channel. Brim does every change
//! to a channel; the owner holds no Discord permission on it.
use anyhow::Result;
use serde::Deserialize;
use sqlx::PgPool;
use twilight_model::id::{marker::ChannelMarker, Id};

/// Seconds a channel stays empty before it goes, and the wait for a claim after the owner left.
pub const EMPTY_SECS: i64 = 60;
/// Seconds a member waits before Brim makes another channel for them.
pub const COOLDOWN_SECS: i64 = 60;
/// Create channels a server can have.
pub const MAX_CREATORS: usize = 10;
/// Invited and removed members of one channel together.
pub const MAX_ACCESS: i64 = 25;
/// Discord: channels in a category, and channels in a server (kept 10 below its 500).
pub const CATEGORY_CAP: usize = 50;
pub const SERVER_CAP: usize = 490;
/// The cap of open temporary channels, and its range.
pub const MAX_OPEN: (i64, i64) = (1, 200);
/// Name of a new channel when the template gives none.
pub const DEFAULT_NAME: &str = "{member.display_name}'s channel";
pub const FALLBACK_NAME: &str = "Temporary channel";

/// Job: remove a channel that stayed empty. Job: give a channel with no owner inside to the
/// member who was inside longest.
pub const END_JOB: &str = "temp_voice_end";
pub const CLAIM_JOB: &str = "temp_voice_claim";
pub const DISCONNECT_JOB: &str = "temp_voice_disconnect";

/// The `voice` section.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct VoiceCfg {
    /// Temporary channels on. Turning it on makes the category and the first create channel.
    pub enabled: bool,
    /// The category Brim made for its create channels.
    pub category: Option<Id<ChannelMarker>>,
    pub creators: Vec<Creator>,
    /// Brim made `category` and the first create channel; only then does turning off remove them.
    /// Only the server sets it.
    pub made: bool,
    /// Open temporary channels in the server at most.
    pub max_open: u32,
}

impl Default for VoiceCfg {
    fn default() -> Self {
        Self {
            enabled: false,
            category: None,
            creators: vec![],
            made: false,
            max_open: 50,
        }
    }
}

impl VoiceCfg {
    /// The create channel `c`, when Brim makes channels for it.
    pub fn creator(&self, c: Id<ChannelMarker>) -> Option<&Creator> {
        self.creators
            .iter()
            .take(MAX_CREATORS)
            .find(|x| x.channel == Some(c))
    }

    pub fn cap(&self) -> i64 {
        i64::from(self.max_open).clamp(MAX_OPEN.0, MAX_OPEN.1)
    }
}

/// Why a saved `voice` section is refused, if it is.
pub fn check(v: &serde_json::Value) -> Result<(), String> {
    let Some(list) = v.get("creators").and_then(|c| c.as_array()) else {
        return Ok(());
    };
    if list.len() > MAX_CREATORS {
        return Err(format!("At most {MAX_CREATORS} create channels."));
    }
    let mut seen = std::collections::HashSet::new();
    for c in list {
        let Some(ch) = c
            .get("channel")
            .and_then(|x| x.as_str())
            .filter(|x| !x.is_empty())
        else {
            return Err(
                "Pick a voice channel under Create channel for each Voice channel card.".into(),
            );
        };
        if !seen.insert(ch) {
            return Err("A create channel is in the list twice.".into());
        }
        if c.get("name")
            .and_then(|x| x.as_str())
            .is_some_and(|n| n.chars().count() > 100)
        {
            return Err("A channel name is at most 100 letters.".into());
        }
        if c.get("limit")
            .and_then(|x| x.as_u64())
            .is_some_and(|l| l > 99)
        {
            return Err("A channel holds at most 99 members.".into());
        }
    }
    Ok(())
}

/// A "Join to create" channel and what its channels look like.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Creator {
    pub channel: Option<Id<ChannelMarker>>,
    /// Where new channels go; empty: the category of the create channel.
    pub category: Option<Id<ChannelMarker>>,
    /// `{member.display_name}` and `{member.username}` are filled in.
    pub name: String,
    /// 0 is no limit, up to 99.
    pub limit: u32,
}

impl Default for Creator {
    fn default() -> Self {
        Self {
            channel: None,
            category: None,
            name: DEFAULT_NAME.into(),
            limit: 0,
        }
    }
}

/// The name of a new channel: the template with the member's names, cut to Discord's 100.
pub fn channel_name(template: &str, display: &str, username: &str) -> String {
    let t = if template.trim().is_empty() {
        DEFAULT_NAME
    } else {
        template
    };
    let name = t
        .replace("{member.display_name}", display)
        .replace("{member.username}", username);
    clean_name(&name)
}

/// A voice channel name: no line breaks, at most 100 characters, never empty.
pub fn clean_name(s: &str) -> String {
    let one: String = s
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let cut: String = one.trim().chars().take(100).collect();
    if cut.trim().is_empty() {
        FALLBACK_NAME.into()
    } else {
        cut
    }
}

/// One open temporary channel.
#[derive(Debug, Clone, sqlx::FromRow, PartialEq)]
pub struct Row {
    pub channel_id: i64,
    pub guild_id: i64,
    pub creator_id: i64,
    pub owner_id: i64,
    pub locked: bool,
    pub hidden: bool,
    pub empty_since: Option<sqlx::types::chrono::DateTime<sqlx::types::chrono::Utc>>,
    pub claimable_since: Option<sqlx::types::chrono::DateTime<sqlx::types::chrono::Utc>>,
    /// The panel message, so its buttons can follow the channel's state.
    pub panel_msg: Option<i64>,
}

macro_rules! select {
    ($rest:literal) => {
        concat!(
            "SELECT channel_id, guild_id, creator_id, owner_id, locked, hidden, empty_since, claimable_since, panel_msg FROM temp_voice_channels ",
            $rest
        )
    };
}

pub async fn get(pool: &PgPool, channel: i64) -> sqlx::Result<Option<Row>> {
    sqlx::query_as(select!("WHERE channel_id = $1"))
        .bind(channel)
        .fetch_optional(pool)
        .await
}

/// The channel `owner` has in the server.
pub async fn owned(pool: &PgPool, guild: i64, owner: i64) -> sqlx::Result<Option<Row>> {
    sqlx::query_as(select!("WHERE guild_id = $1 AND owner_id = $2"))
        .bind(guild)
        .bind(owner)
        .fetch_optional(pool)
        .await
}

pub async fn of_guild(pool: &PgPool, guild: i64) -> sqlx::Result<Vec<Row>> {
    sqlx::query_as(select!("WHERE guild_id = $1 ORDER BY made_at"))
        .bind(guild)
        .fetch_all(pool)
        .await
}

pub async fn open_count(pool: &PgPool, guild: i64) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM temp_voice_channels WHERE guild_id = $1")
        .bind(guild)
        .fetch_one(pool)
        .await
}

/// Records a new channel. False when the owner has one already (the unique index).
pub async fn insert(
    pool: &PgPool,
    guild: i64,
    channel: i64,
    creator: i64,
    owner: i64,
) -> sqlx::Result<bool> {
    let n = sqlx::query(
        "INSERT INTO temp_voice_channels (channel_id, guild_id, creator_id, owner_id)
         VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING",
    )
    .bind(channel)
    .bind(guild)
    .bind(creator)
    .bind(owner)
    .execute(pool)
    .await?
    .rows_affected();
    Ok(n == 1)
}

/// Drops the row; the invited and removed members go with it. True when it existed.
pub async fn remove(pool: &PgPool, channel: i64) -> sqlx::Result<bool> {
    Ok(
        sqlx::query("DELETE FROM temp_voice_channels WHERE channel_id = $1")
            .bind(channel)
            .execute(pool)
            .await?
            .rows_affected()
            == 1,
    )
}

/// The channel is empty from now on. True when it was not marked before: the caller queues the
/// one job for it.
pub async fn mark_empty(pool: &PgPool, channel: i64) -> sqlx::Result<bool> {
    Ok(sqlx::query(
        "UPDATE temp_voice_channels SET empty_since = now()
         WHERE channel_id = $1 AND empty_since IS NULL",
    )
    .bind(channel)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

pub async fn clear_empty(pool: &PgPool, channel: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE temp_voice_channels SET empty_since = NULL WHERE channel_id = $1")
        .bind(channel)
        .execute(pool)
        .await
        .map(drop)
}

/// The owner is away: the one minute wait for a claim starts. True when it was not running.
pub async fn mark_claimable(pool: &PgPool, channel: i64) -> sqlx::Result<bool> {
    Ok(sqlx::query(
        "UPDATE temp_voice_channels SET claimable_since = now()
         WHERE channel_id = $1 AND claimable_since IS NULL",
    )
    .bind(channel)
    .execute(pool)
    .await?
    .rows_affected()
        == 1)
}

/// The owner is back or replaced.
pub async fn clear_claimable(pool: &PgPool, channel: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE temp_voice_channels SET claimable_since = NULL WHERE channel_id = $1")
        .bind(channel)
        .execute(pool)
        .await
        .map(drop)
}

/// Remembers the message that holds the panel's buttons.
pub async fn set_panel(pool: &PgPool, channel: i64, msg: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE temp_voice_channels SET panel_msg = $2 WHERE channel_id = $1")
        .bind(channel)
        .bind(msg)
        .execute(pool)
        .await
        .map(drop)
}

pub async fn set_flags(
    pool: &PgPool,
    channel: i64,
    locked: Option<bool>,
    hidden: Option<bool>,
) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE temp_voice_channels SET locked = COALESCE($2, locked), hidden = COALESCE($3, hidden)
         WHERE channel_id = $1",
    )
    .bind(channel)
    .bind(locked)
    .bind(hidden)
    .execute(pool)
    .await
    .map(drop)
}

/// A new owner. False when the new owner has a channel already, or the old owner was changed
/// meanwhile (`from` is the owner the caller saw).
pub async fn set_owner(pool: &PgPool, channel: i64, from: i64, to: i64) -> sqlx::Result<bool> {
    let r = sqlx::query(
        "UPDATE temp_voice_channels SET owner_id = $3, claimable_since = NULL
         WHERE channel_id = $1 AND owner_id = $2
           AND NOT EXISTS (SELECT 1 FROM temp_voice_channels o
                           WHERE o.guild_id = temp_voice_channels.guild_id AND o.owner_id = $3)",
    )
    .bind(channel)
    .bind(from)
    .bind(to)
    .execute(pool)
    .await;
    // A unique index race is the same answer as the check.
    match r {
        Ok(r) => Ok(r.rows_affected() == 1),
        Err(sqlx::Error::Database(e)) if e.is_unique_violation() => Ok(false),
        Err(e) => Err(e),
    }
}

/// Channels of a server whose owner left or who stayed empty: for the start-up pass.
pub async fn access(pool: &PgPool, channel: i64) -> sqlx::Result<Vec<(i64, String)>> {
    sqlx::query_as("SELECT user_id, kind FROM temp_voice_access WHERE channel_id = $1")
        .bind(channel)
        .fetch_all(pool)
        .await
}

pub async fn access_count(pool: &PgPool, channel: i64) -> sqlx::Result<i64> {
    sqlx::query_scalar("SELECT count(*) FROM temp_voice_access WHERE channel_id = $1")
        .bind(channel)
        .fetch_one(pool)
        .await
}

/// Invites or removes a member (`kind` `invited` or `blocked`; a later one replaces an earlier
/// one). False at the cap of [`MAX_ACCESS`].
pub async fn set_access(pool: &PgPool, channel: i64, user: i64, kind: &str) -> Result<bool> {
    let mut tx = pool.begin().await?;
    // One write at a time for a channel, so two presses never pass the cap together.
    sqlx::query("SELECT channel_id FROM temp_voice_channels WHERE channel_id = $1 FOR UPDATE")
        .bind(channel)
        .fetch_optional(&mut *tx)
        .await?;
    let n: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM temp_voice_access WHERE channel_id = $1 AND user_id <> $2",
    )
    .bind(channel)
    .bind(user)
    .fetch_one(&mut *tx)
    .await?;
    if n >= MAX_ACCESS {
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO temp_voice_access (channel_id, user_id, kind) VALUES ($1, $2, $3)
         ON CONFLICT (channel_id, user_id) DO UPDATE SET kind = $3",
    )
    .bind(channel)
    .bind(user)
    .bind(kind)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

/// The channel ids among `ids` that are open temporary channels of the server (for Layout Guard,
/// Channel Setup and the backup, which never touch them).
pub async fn among(pool: &PgPool, guild: i64, ids: &[i64]) -> sqlx::Result<Vec<i64>> {
    sqlx::query_scalar(
        "SELECT channel_id FROM temp_voice_channels WHERE guild_id = $1 AND channel_id = ANY($2)",
    )
    .bind(guild)
    .bind(ids)
    .fetch_all(pool)
    .await
}

/// Custom ids of the panel's buttons start with this; the action follows.
pub const PANEL_ID: &str = "tv:";

/// The buttons of an owner's panel, as the bot posts them and the dashboard shows them under the
/// preview. Only the button that applies shows: Unlock when the channel is locked, else Lock;
/// Show when it is hidden, else Hide; Claim only while the owner is away. Every press is checked
/// by Brim against its own record.
pub fn panel_rows(locked: bool, hidden: bool, claimable: bool) -> Vec<serde_json::Value> {
    use serde_json::json;
    let b = |id: &str, label: &str, emoji: &str, style: u8| {
        let mut j = json!({"type": 2, "style": style, "label": label, "custom_id": format!("{PANEL_ID}{id}")});
        if let Some(e) = brim_logging::emoji::button_json(emoji) {
            j["emoji"] = e;
        }
        j
    };
    let mut row = vec![
        if locked {
            b("unlock", "Unlock", "{e:unlock}", 2)
        } else {
            b("lock", "Lock", "{e:lock}", 2)
        },
        if hidden {
            b("show", "Show", "{e:eye}", 2)
        } else {
            b("hide", "Hide", "{e:eye_off}", 2)
        },
        b("limit", "Limit", "{e:members}", 2),
        b("transfer", "Transfer", "{e:owner}", 2),
    ];
    if claimable {
        row.push(b("claim", "Claim", "{e:owner}", 3));
    }
    vec![json!({"type": 1, "components": row})]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_filled_cut_and_never_empty() {
        assert_eq!(channel_name("", "Ana", "ana1"), "Ana's channel");
        assert_eq!(
            channel_name("{member.username} room", "Ana", "ana1"),
            "ana1 room"
        );
        assert_eq!(clean_name("  \n "), FALLBACK_NAME);
        assert_eq!(clean_name(&"x".repeat(150)).chars().count(), 100);
        assert_eq!(clean_name("a\nb"), "a b");
    }

    #[test]
    fn the_panel_shows_only_the_buttons_that_apply() {
        let ids = |l, h, c| -> Vec<String> {
            panel_rows(l, h, c)
                .iter()
                .flat_map(|r| r["components"].as_array().unwrap().iter())
                .map(|b| {
                    b["custom_id"]
                        .as_str()
                        .unwrap()
                        .trim_start_matches(PANEL_ID)
                        .to_string()
                })
                .collect()
        };
        assert_eq!(
            ids(true, true, false),
            ["unlock", "show", "limit", "transfer"]
        );
        assert_eq!(
            ids(false, false, false),
            ["lock", "hide", "limit", "transfer"]
        );
        assert_eq!(
            ids(true, false, true),
            ["unlock", "hide", "limit", "transfer", "claim"]
        );
        // No Rename, Invite or Remove: the name is set on the dashboard, members by command.
        let all = [ids(true, true, true), ids(false, false, true)].concat();
        assert!(all
            .iter()
            .all(|i| !["name", "invite", "remove"].contains(&i.as_str())));
        assert!(all.iter().all(|i| format!("{PANEL_ID}{i}").len() <= 100));
    }

    #[test]
    fn the_section_reads_with_defaults() {
        let c: VoiceCfg = serde_json::from_value(serde_json::json!({
            "enabled": true, "creators": [{"channel": "5", "limit": 4}, {"channel": "6"}]
        }))
        .unwrap();
        assert!(c.enabled && c.max_open == 50);
        assert_eq!(c.creator(Id::new(5)).unwrap().limit, 4);
        assert_eq!(c.creator(Id::new(6)).unwrap().name, DEFAULT_NAME);
        assert!(c.creator(Id::new(7)).is_none());
        assert_eq!(
            VoiceCfg {
                max_open: 0,
                ..c.clone()
            }
            .cap(),
            1
        );
        assert_eq!(VoiceCfg { max_open: 900, ..c }.cap(), 200);
    }
}

#[cfg(test)]
mod check_tests {
    use super::check;
    use serde_json::json;

    #[test]
    fn a_create_channel_with_no_pick_says_what_to_pick() {
        let v = json!({"creators": [{"channel": "", "name": "x", "limit": 0}]});
        let e = check(&v).unwrap_err();
        assert_eq!(
            e,
            "Pick a voice channel under Create channel for each Voice channel card."
        );
        let v = json!({"creators": [{"name": "x"}]});
        assert!(check(&v).is_err());
        let v = json!({"creators": [{"channel": "5", "name": "x", "limit": 0}]});
        assert!(check(&v).is_ok());
    }
}
