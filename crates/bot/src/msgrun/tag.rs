//! `/tag` posts. The bot's command checks the `tags` permit, the pause and the rate limits and
//! queues a run (`message_tag_runs`); this claims it, posts it as Brim with no pings and writes
//! the result back as a bot message entry (`reply.tag.*`) for the command's reply.
use super::{check_channel, trusted};
use crate::app::App;
use brim_core::msgsend::{self, Fail, Sender, Verb};
use serde_json::{json, Value};

/// A run queued longer ago than this is not posted: the command has already answered.
const STALE_SECS: f64 = 20.0;

/// The result the command shows: a `reply.tag.*` entry and its variables.
fn said(key: &str, vars: &[(&str, &str)]) -> String {
    let vars: serde_json::Map<String, Value> = vars
        .iter()
        .map(|(k, v)| (k.to_string(), json!(v)))
        .collect();
    json!({"key": key, "vars": vars}).to_string()
}

fn not_posted(reason: &str) -> String {
    said("reply.tag.not_posted", &[("reason", reason)])
}

/// Posts one queued `/tag` run, if any: claimed first (a second bot skips it), then the result is
/// stored for the command's reply. Stale runs are dropped unsent.
pub(super) async fn run_one(app: &App) -> Result<bool, Fail> {
    #[allow(clippy::type_complexity)]
    let run: Option<(i64, i64, Option<i64>, Option<String>, i64, i64, String, f64)> = sqlx::query_as(
        "update message_tag_runs set claimed_at = now() where id =
             (select id from message_tag_runs where claimed_at is null order by id limit 1 for update skip locked)
         returning id, guild_id, embed_id, entry, channel_id, member_id, member_name,
                   extract(epoch from now() - created_at)::float8",
    )
    .fetch_optional(&app.pool)
    .await?;
    let Some((run, guild, embed, entry, channel, member, name, age)) = run else {
        // Kept an hour for the rate limits, then gone.
        sqlx::query("delete from message_tag_runs where created_at < now() - interval '1 hour'")
            .execute(&app.pool)
            .await?;
        return Ok(false);
    };
    let result = if age > STALE_SECS {
        not_posted("Brim was busy. Try again")
    } else {
        let sent = match (embed, entry) {
            (Some(embed), _) => post(app, guild, embed, channel, (member, &name)).await,
            (None, Some(key)) => post_entry(app, guild, &key, channel).await,
            (None, None) => Err(Fail::NotFound),
        };
        match sent {
            Ok(r) => r,
            Err(Fail::Refused(why)) => not_posted(&why),
            Err(Fail::NotFound) => not_posted("the message was deleted"),
            Err(e) => {
                tracing::warn!(%e, run, "posting a tag failed");
                not_posted("something went wrong. Try again")
            }
        }
    };
    sqlx::query("update message_tag_runs set result = $2 where id = $1 and guild_id = $3")
        .bind(run)
        .bind(&result)
        .bind(guild)
        .execute(&app.pool)
        .await?;
    Ok(true)
}

/// The answer when no tag is posted now: messages are off, or Brim protects the server.
async fn held_back(app: &App, guild: i64) -> Result<Option<String>, Fail> {
    if super::messages_off(app, guild).await? {
        return Ok(Some(said("reply.tag.module_off", &[])));
    }
    Ok(super::emergency(app, guild).await?.map(not_posted))
}

async fn post(
    app: &App,
    guild: i64,
    embed: i64,
    channel: i64,
    (member, name): (i64, &str),
) -> Result<String, Fail> {
    // The command checked these; checked again here, as the state may have changed since.
    if let Some(no) = held_back(app, guild).await? {
        return Ok(no);
    }
    let tag: Option<String> =
        sqlx::query_scalar("select tag from embeds where id = $1 and guild_id = $2")
            .bind(embed)
            .bind(guild)
            .fetch_optional(&app.pool)
            .await?
            .flatten();
    let Some(tag) = tag else {
        return Ok(not_posted("that tag was removed"));
    };
    if !trusted(app, guild, embed).await? {
        return Ok(not_posted("the message was changed by an older Brim version. An Owner, Extra Owner or Trusted Admin must save it again"));
    }
    // Not into a log, ticket, verification or appeal channel.
    check_channel(app, guild, channel).await?;
    let mut r = msgsend::ready(app, guild, embed, Some(channel), false).await?;
    // Owner decision 2026-11-18: a tag always posts as Brim and never pings.
    r.webhook = None;
    r.pings = json!({"parse": []});
    let by = Sender {
        user: member,
        who: format!("Sent by {name} with /tag {tag}"),
        rule: None,
        answer: None,
        sticky: false,
    };
    let warning = match msgsend::send_copy(app, guild, embed, r, by).await? {
        Some((_, Some(w))) => w,
        _ => String::new(),
    };
    Ok(said(
        "reply.tag.posted",
        &[("tag", &tag), ("warning", &warning)],
    ))
}

/// A built-in tag: posts the server's edited version of the entry `key`, or its default, as
/// Brim with no pings, after the same pause and channel checks as a saved message.
async fn post_entry(app: &App, guild: i64, key: &str, channel: i64) -> Result<String, Fail> {
    if let Some(no) = held_back(app, guild).await? {
        return Ok(no);
    }
    check_channel(app, guild, channel).await?;
    let stored: Option<Value> =
        sqlx::query_scalar("select message from bot_messages where guild_id = $1 and key = $2")
            .bind(guild)
            .bind(key)
            .fetch_optional(&app.pool)
            .await?;
    let m = brim_logging::botmsg::render(key, stored.as_ref(), &[("permissions", &permissions())]);
    msgsend::discord(
        app,
        Verb::Post,
        &format!("/channels/{channel}/messages"),
        Some(json!({"content": m["content"], "embeds": m["embeds"], "allowed_mentions": {"parse": []}})),
    )
    .await?
    .ok_or(Fail::Refused("the channel is gone".into()))?;
    Ok(said("reply.tag.posted_built_in", &[]))
}

/// `{permissions}`: Brim's own dangerous Discord permissions, one per line, so the tag shows
/// exactly what the protection acts on.
fn permissions() -> String {
    brim_antinuke::dangerous_names(brim_antinuke::DANGEROUS_PERMS)
        .iter()
        .map(|n| format!("{} {n}", brim_logging::emoji::ARROW))
        .collect::<Vec<_>>()
        .join("\n")
}

/// A Bot messages entry and its variables.
pub(crate) type Entry = (String, Vec<(String, String)>);

/// The command's reply for a stored result: the entry it names, or the text as it is (a result
/// an older Brim wrote).
pub(crate) fn result_entry(result: &str) -> Result<Entry, &str> {
    let v: Value = serde_json::from_str(result).map_err(|_| result)?;
    let key = v["key"].as_str().ok_or(result)?.to_string();
    let vars = v["vars"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string()))
        .collect();
    Ok((key, vars))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_built_in_tag_lists_every_dangerous_permission() {
        let p = permissions();
        assert_eq!(
            p.lines().count() as u32,
            brim_antinuke::DANGEROUS_PERMS.count_ones()
        );
        assert!(p.contains("Administrator") && p.contains("Timeout Members"));
        let m =
            brim_logging::botmsg::render("tag.dangerous_permissions", None, &[("permissions", &p)]);
        assert_eq!(m["embeds"][0]["title"], "Dangerous Permissions");
        assert_eq!(m["embeds"][0]["description"], p);
    }

    /// A result names its entry; a plain text from an older Brim stays as it is.
    #[test]
    fn a_result_names_its_entry() {
        let r = said("reply.tag.posted", &[("tag", "rules"), ("warning", "")]);
        let (key, vars) = result_entry(&r).unwrap();
        assert_eq!(key, "reply.tag.posted");
        assert!(vars.contains(&("tag".into(), "rules".into())));
        let m = brim_logging::botmsg::render(
            &key,
            None,
            &vars
                .iter()
                .map(|(k, v)| (k.as_str(), v.as_str()))
                .collect::<Vec<_>>(),
        );
        assert_eq!(m["content"].as_str().unwrap().trim(), "Posted “rules”.");
        assert_eq!(result_entry("Posted “x”."), Err("Posted “x”."));
    }

    /// A tag posts through the bot's own client, as Brim, with no pings, and its result names the
    /// entry the command shows.
    #[tokio::test]
    async fn a_tag_is_posted_by_the_bot() {
        let Some(t) = crate::test_support::T::new(610).await else {
            return;
        };
        t.server_config(1, t.owner(), json!({})).await;
        let g = t.g(1).get() as i64;
        let ch = g + 5;
        t.set(|m| {
            m.text_channels.insert(ch as u64, (g as u64, false));
        });
        let embed: i64 = sqlx::query_scalar(
            "insert into embeds (guild_id, name, message, updated_by, saved_level, saved_at, updated_at, tag, pings)
             values ($1, 'n', '{\"content\": \"<@&5> read the rules\"}', $2, 4, now(), now(), 'rules', 'all') returning id",
        )
        .bind(g)
        .bind(t.owner() as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        sqlx::query(
            "insert into message_tag_runs (guild_id, embed_id, channel_id, member_id, member_name) values ($1, $2, $3, 42, 'sam')",
        )
        .bind(g)
        .bind(embed)
        .bind(ch)
        .execute(&t.app.pool)
        .await
        .unwrap();
        // Other tests' runs may wait in the shared queue: run until this one has a result.
        let mut result = None;
        for _ in 0..50 {
            run_one(&t.app).await.unwrap();
            result = sqlx::query_scalar::<_, Option<String>>(
                "select result from message_tag_runs where guild_id = $1",
            )
            .bind(g)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
            if result.is_some() {
                break;
            }
        }
        let (key, vars) = result_entry(&result.unwrap()).unwrap();
        assert_eq!(key, "reply.tag.posted", "{vars:?}");
        let log = t.mock.lock().unwrap().log.clone();
        let post = log
            .iter()
            .find(|l| l.starts_with(&format!("POST /channels/{ch}/messages ")))
            .expect("one post");
        assert!(post.contains("\"parse\":[]"), "a tag never pings: {post}");
        assert!(!post.contains("\"roles\""), "{post}");
        let sent: i64 = sqlx::query_scalar(
            "select count(*) from message_sends where guild_id = $1 and detail = 'Sent by sam with /tag rules'",
        )
        .bind(g)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        assert_eq!(sent, 1, "the Sent log names who used /tag");
        // A built-in tag: a run with an entry key and no saved message posts that entry.
        sqlx::query(
            "insert into message_tag_runs (guild_id, entry, channel_id, member_id, member_name) values ($1, 'tag.dangerous_permissions', $2, 43, 'sam')",
        )
        .bind(g)
        .bind(ch)
        .execute(&t.app.pool)
        .await
        .unwrap();
        let mut built_in = None;
        for _ in 0..50 {
            run_one(&t.app).await.unwrap();
            built_in = sqlx::query_scalar::<_, Option<String>>(
                "select result from message_tag_runs where guild_id = $1 and entry is not null",
            )
            .bind(g)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
            if built_in.is_some() {
                break;
            }
        }
        let (key, _) = result_entry(&built_in.unwrap()).unwrap();
        assert_eq!(key, "reply.tag.posted_built_in");
        t.cleanup().await;
    }
}
