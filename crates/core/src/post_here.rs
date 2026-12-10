//! The one "may Brim post here" rule. Every post Brim makes for staff or by itself (saved
//! messages and their schedules, stickies, trigger answers and tags, feeds, giveaways, forms,
//! reaction roles, the ticket panel) asks it when staff pick the channel and again right before
//! the post, so a channel that became one of Brim's own later is refused too.
use serde_json::Value;
use sqlx::PgPool;

/// Discord's channel types Brim posts in: text and announcement.
const POSTS_IN: [u64; 2] = [0, 5];
/// Threads of a text or announcement channel (announcement, public and private thread).
const THREADS: [u64; 3] = [10, 11, 12];

/// A channel as the caller knows it. `kind` is Discord's channel type, `None` when the caller has
/// not read it (a post-time check of a channel checked at save). `up` is the parent and, for a
/// thread, the parent's parent.
pub struct Channel<'a> {
    pub id: i64,
    pub kind: Option<u64>,
    pub up: &'a [i64],
}

/// Why Brim does not post in `ch`, as a short text for staff; `None` when it may. `threads`: the
/// sender can post in a thread (the Message Builder can; webhooks of feeds cannot).
pub async fn refusal(
    db: &PgPool,
    guild: i64,
    config: &Value,
    ch: &Channel<'_>,
    threads: bool,
) -> sqlx::Result<Option<String>> {
    if let Some(why) = own(config, ch, threads) {
        return Ok(Some(why.to_string()));
    }
    // A channel Brim made for a form holds only that form's button and goes with the form. A
    // review channel is not refused: forms may share one. A ticket channel counts also when it
    // was moved out of the ticket category.
    let (form, ticket): (bool, bool) = sqlx::query_as(
        "select exists(select 1 from forms where guild_id = $1 and channel_made and channel_id = $2),
                exists(select 1 from tickets where guild_id = $1 and channel_id = any($3))",
    )
    .bind(guild)
    .bind(ch.id)
    .bind(std::iter::once(ch.id).chain(ch.up.iter().copied()).collect::<Vec<i64>>())
    .fetch_one(db)
    .await?;
    Ok(if ticket {
        Some(refused("a ticket channel"))
    } else {
        form.then(|| refused("the channel Brim made for a form"))
    })
}

fn refused(what: &str) -> String {
    format!("that is {what}: Brim does not post there. Pick another channel")
}

/// The part of [`refusal`] the config and the channel type decide.
pub fn own(config: &Value, ch: &Channel<'_>, threads: bool) -> Option<String> {
    match ch.kind {
        Some(k) if POSTS_IN.contains(&k) || (threads && THREADS.contains(&k)) => {}
        Some(_) if threads => {
            return Some("pick a text or announcement channel, or a thread".into())
        }
        Some(_) => return Some("pick a text or announcement channel".into()),
        None => {}
    }
    let id = |v: &Value| v.as_str().and_then(|v| v.parse::<i64>().ok());
    let logs = serde_json::from_value::<brim_logging::LogConfig>(config["logging"].clone())
        .unwrap_or_default();
    let mine = |c: i64| -> Option<&'static str> {
        if logs.channels().iter().any(|l| l.get() as i64 == c) {
            return Some("a log channel");
        }
        [
            (&config["appeals"]["channel"], "the appeals channel"),
            (&config["tickets"]["log_channel"], "the ticket log channel"),
            (
                &config["tickets"]["public_channel_id"],
                "the ticket channel",
            ),
            (
                &config["verification"]["channel"],
                "the verification channel",
            ),
            (&config["catch"]["channel"], "the golden channel"),
        ]
        .into_iter()
        .find(|(v, _)| id(v) == Some(c))
        .map(|(_, what)| what)
    };
    let tickets = crate::sections::ticket_categories(config);
    std::iter::once(ch.id)
        .chain(ch.up.iter().copied())
        .find_map(|c| {
            mine(c).or_else(|| {
                (c != ch.id && tickets.contains(&c.to_string().as_str()))
                    .then_some("a ticket channel")
            })
        })
        .map(refused)
}

#[cfg(test)]
mod tests {
    use super::{own, Channel};
    use serde_json::json;

    fn ch(id: i64, kind: Option<u64>, up: &[i64]) -> Channel<'_> {
        Channel { id, kind, up }
    }

    #[test]
    fn brims_own_channels_are_refused() {
        let config = json!({
            "logging": {"fallback": "10"},
            "appeals": {"channel": "11"},
            "tickets": {"log_channel": "12", "category": "20", "public_channel_id": "15"},
            "verification": {"channel": "13"},
            "catch": {"channel": "14"},
        });
        for c in 10..=15 {
            assert!(own(&config, &ch(c, Some(0), &[]), true).is_some(), "{c}");
        }
        assert!(
            own(&config, &ch(99, Some(0), &[20]), true).is_some(),
            "a ticket channel"
        );
        assert!(
            own(&config, &ch(99, Some(11), &[11]), true).is_some(),
            "a thread of appeals"
        );
        assert!(
            own(&config, &ch(99, Some(11), &[98, 20]), true).is_some(),
            "a ticket thread"
        );
        assert!(own(&config, &ch(99, Some(0), &[21]), true).is_none());
        assert!(
            own(&config, &ch(99, None, &[21]), false).is_none(),
            "type not read"
        );
        assert!(own(&json!({}), &ch(11, Some(5), &[]), false).is_none());
    }

    #[test]
    fn only_text_announcement_and_their_threads() {
        let config = json!({});
        assert!(own(&config, &ch(1, Some(2), &[]), true).is_some(), "voice");
        assert!(
            own(&config, &ch(1, Some(4), &[]), true).is_some(),
            "category"
        );
        assert!(own(&config, &ch(1, Some(15), &[]), true).is_some(), "forum");
        assert!(
            own(&config, &ch(1, Some(11), &[]), false).is_some(),
            "no threads"
        );
        assert!(own(&config, &ch(1, Some(11), &[]), true).is_none());
    }
}
