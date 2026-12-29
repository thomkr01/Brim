//! Trigger answers. `msgrules.rs` finds a trigger in a member's message and queues an answer
//! (`message_runs`); this claims it and sends it through the shared send path. Answers that
//! delete themselves are removed here too.
use super::{check_channel, issue, saver_may_run, trusted};
use crate::app::App;
use brim_core::{
    msgsend::{self, msghook, Answer, Fail, Sender, Verb},
    msgtrig,
};
use serde_json::{json, Value};

/// An answer queued longer ago than this is dropped: a late answer reads as spam.
const STALE_SECS: f64 = 120.0;

/// One queued answer, claimed (deleted from the queue) before it is sent.
type Run = (i64, i64, i64, i64, i64, String, String, f64);

/// Claims and sends one queued trigger answer; true when one was taken (more may wait).
pub(super) async fn answer_one(app: &App) -> Result<bool, Fail> {
    let run: Option<Run> = sqlx::query_as(
        "delete from message_runs where id = (select id from message_runs order by id limit 1 for update skip locked)
         returning rule_id, guild_id, channel_id, member_id, message_id, matched, kind,
                   extract(epoch from now() - created_at)::float8",
    )
    .fetch_optional(&app.pool)
    .await?;
    let Some((rule, guild, channel, member, message, matched, kind, age)) = run else {
        return Ok(false);
    };
    if age > STALE_SECS {
        return Ok(true);
    }
    let r = answer(app, rule, guild, channel, member, message, &matched, &kind).await;
    if let Err(e) = r {
        let text = match &e {
            Fail::Refused(t) => format!("An answer failed: {t}"),
            _ => "An answer failed: Brim will answer the next time".into(),
        };
        tracing::warn!(%e, rule, "message trigger answer failed");
        issue(app, guild, rule, &text).await?;
    }
    Ok(true)
}

#[allow(clippy::too_many_arguments)]
async fn answer(
    app: &App,
    rule: i64,
    guild: i64,
    channel: i64,
    member: i64,
    message: i64,
    matched: &str,
    kind: &str,
) -> Result<(), Fail> {
    let row: Option<(i64, Value, bool)> = sqlx::query_as(
        "select embed_id, spec, enabled from message_rules where id = $1 and guild_id = $2 and kind = 'trigger'",
    )
    .bind(rule)
    .bind(guild)
    .fetch_optional(&app.pool)
    .await?;
    let Some((embed, spec, true)) = row else {
        return Ok(());
    };
    if super::messages_off(app, guild).await? {
        return Ok(());
    }
    if !saver_may_run(app, guild, rule, "trigger").await? {
        return Ok(());
    }
    let spec = msgtrig::parse(&spec).map_err(Fail::Refused)?;
    if !spec.channels.contains(&(channel as u64)) {
        return Ok(());
    }
    // Paused answers are not sent later (plan 4).
    if let Some(why) = super::emergency(app, guild).await? {
        return issue(app, guild, rule, &format!("Skipped an answer: {why}")).await;
    }
    // Someone automod removed, timed out or quarantined gets no answer.
    let held: bool = sqlx::query_scalar(
        "select exists(select 1 from quarantines where guild_id = $1 and user_id = $2)",
    )
    .bind(guild)
    .bind(member)
    .fetch_one(&app.pool)
    .await?;
    if held {
        return Ok(());
    }
    let Some(m) = msgsend::discord(
        app,
        Verb::Get,
        &format!("/guilds/{guild}/members/{member}"),
        None,
    )
    .await?
    else {
        return Ok(());
    };
    let timed_out = m["communication_disabled_until"]
        .as_str()
        .and_then(chrono_secs)
        .is_some_and(|t| t > crate::app::now_secs());
    let roles: Vec<u64> = m["roles"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|r| r.as_str()?.parse().ok())
        .collect();
    if timed_out || !spec.member_ok(&roles) {
        return Ok(());
    }
    if msgsend::discord(
        app,
        Verb::Get,
        &format!("/channels/{channel}/messages/{message}"),
        None,
    )
    .await?
    .is_none()
    {
        return Ok(());
    }
    // The rule's channel may have become a log, ticket, verification or appeal channel.
    check_channel(app, guild, channel).await?;
    if kind == "cooldown" {
        return cooldown_note(app, guild, channel, member, matched, spec.cooldown).await;
    }
    // An older image's save (after a rollback) changed the text without the rights check.
    if !trusted(app, guild, embed).await? {
        return issue(
            app,
            guild,
            rule,
            "Skipped an answer: the message was changed by an older Brim version. An Owner, Extra Owner or Trusted Admin must save it again",
        )
        .await;
    }
    let r = msgsend::ready(app, guild, embed, Some(channel), true).await?;
    let who = m["user"]["username"]
        .as_str()
        .unwrap_or("a member")
        .to_string();
    let by = Sender {
        user: 0,
        who: format!("Answer to @{who} for “{matched}”"),
        rule: Some(rule),
        answer: Some(Answer {
            member: m,
            matched: matched.to_string(),
            channel,
            message,
            reply: spec.reply,
            dm: spec.dm,
            delete_after: spec.delete_after,
        }),
        sticky: false,
    };
    match msgsend::send_copy(app, guild, embed, r, by).await? {
        None => {
            issue(
                app,
                guild,
                rule,
                &format!(
                    "Skipped an answer: more than {} trigger answers in one minute, or {} DMs in one hour, in this server",
                    msgsend::TRIGGER_CAP,
                    msgsend::DM_CAP
                ),
            )
            .await
        }
        Some((_, warning)) => {
            issue(app, guild, rule, warning.as_deref().unwrap_or_default()).await?;
            sqlx::query("update message_rules set last_run = now() where id = $1 and guild_id = $2")
                .bind(rule)
                .bind(guild)
                .execute(&app.pool)
                .await?;
            Ok(())
        }
    }
}

/// Unix seconds of Discord's time text (RFC 3339).
fn chrono_secs(t: &str) -> Option<i64> {
    twilight_model::util::Timestamp::parse(t)
        .ok()
        .map(|t| t.as_micros() / 1_000_000)
}

/// "DM on cooldown": tells the member, by DM, why there was no answer this time (the entry
/// `dm.trigger_cooldown`).
async fn cooldown_note(
    app: &App,
    guild: i64,
    channel: i64,
    member: i64,
    matched: &str,
    cooldown: i64,
) -> Result<(), Fail> {
    let mut tx = app.pool.begin().await?;
    sqlx::query("select pg_advisory_xact_lock(hashtext('message_sends'), $1::int)")
        .bind((guild % i64::from(i32::MAX)) as i32)
        .execute(&mut *tx)
        .await?;
    if !msgsend::dm_claim(&mut tx, guild).await? {
        return Ok(());
    }
    tx.commit().await?;
    let Some(dm) = msgsend::discord(
        app,
        Verb::Post,
        "/users/@me/channels",
        Some(json!({"recipient_id": member.to_string()})),
    )
    .await?
    .and_then(|c| c["id"].as_str().map(String::from)) else {
        return Ok(());
    };
    let every = if cooldown % 60 == 0 {
        format!("{} minutes", cooldown / 60)
    } else {
        format!("{cooldown} seconds")
    };
    let to = twilight_model::id::Id::new_checked(member as u64);
    let read = crate::reply::stored_row(app, guild, "dm.trigger_cooldown");
    let stored = match to {
        Some(to) => crate::reply::WHO.scope((to, None), read).await,
        None => read.await,
    };
    let m = brim_logging::botmsg::render(
        "dm.trigger_cooldown",
        stored.as_ref(),
        &[
            ("trigger", &brim_core::msgvars::escape(matched)),
            ("channel", &format!("<#{channel}>")),
            ("cooldown", &every),
        ],
    );
    // A member who does not take DMs from this server is fine: nothing else to do.
    let _ = msgsend::discord(
        app,
        Verb::Post,
        &format!("/channels/{dm}/messages"),
        Some(json!({"content": m["content"], "embeds": m["embeds"], "allowed_mentions": {"parse": []}})),
    )
    .await;
    Ok(())
}

/// Deletes answers whose "delete after" time has come (up to 20 a call); true when any were due.
pub(super) async fn delete_due(app: &App) -> Result<bool, Fail> {
    #[allow(clippy::type_complexity)]
    let due: Vec<(i64, i64, i64, Option<i64>, Option<i64>)> = sqlx::query_as(
        "update message_sends set delete_at = null where id in
             (select id from message_sends where delete_at <= now()
                and guild_id not in (select guild_id from guild_left) order by delete_at limit 20 for update skip locked)
         returning id, guild_id, channel_id, posted_id, webhook_id",
    )
    .fetch_all(&app.pool)
    .await?;
    for (send, guild, channel, posted, hook) in &due {
        let Some(posted) = posted else { continue };
        let r = match hook {
            Some(h) => msghook::delete(app, *guild, *h, *channel, *posted).await,
            None => msgsend::discord(
                app,
                Verb::Delete,
                &format!("/channels/{channel}/messages/{posted}"),
                None,
            )
            .await
            .map(|_| ()),
        };
        match r {
            Ok(()) => {
                brim_core::msgsend::copy_gone(&app.pool, *send).await?;
            }
            // Claimed once, so it is not tried again: the Sent log says so on the copy.
            Err(e) => {
                tracing::warn!(%e, send, "deleting a trigger answer failed");
                sqlx::query("update message_sends set warning = $2 where id = $1")
                    .bind(send)
                    .bind("Brim could not delete this copy at its delete time: delete it by hand")
                    .execute(&app.pool)
                    .await?;
            }
        }
    }
    // The DM budget only looks back one hour.
    sqlx::query("delete from message_dms where sent_at < now() - interval '2 hours'")
        .execute(&app.pool)
        .await?;
    Ok(!due.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::T;

    /// A trigger rule of message "hello" in channel `ch`, made by the owner; returns (guild, rule).
    async fn rule(t: &T, ch: i64, spec: Value) -> (i64, i64) {
        t.server_config(1, t.owner(), json!({})).await;
        let g = t.g(1).get() as i64;
        t.set(|m| {
            m.text_channels.insert(ch as u64, (g as u64, false));
            m.members.insert((g as u64, 42), vec![]);
        });
        let embed: i64 = sqlx::query_scalar(
            "insert into embeds (guild_id, name, message, updated_by, saved_level, saved_at, updated_at, pings)
             values ($1, 'n', '{\"content\": \"Hi {member} <@&5>\"}', $2, 4, now(), now(), 'all') returning id",
        )
        .bind(g)
        .bind(t.owner() as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        let rule: i64 = sqlx::query_scalar(
            "insert into message_rules (embed_id, guild_id, kind, spec, created_by, updated_by)
             values ($1, $2, 'trigger', $3, $4, $4) returning id",
        )
        .bind(embed)
        .bind(g)
        .bind(spec)
        .bind(t.owner() as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        (g, rule)
    }

    /// A queued answer goes out once, as a reply to the member's message that never pings, and is
    /// deleted at its time (the e2e run's trigger checks).
    #[tokio::test]
    async fn an_answer_is_one_reply_without_pings_and_deletes_itself() {
        let Some(t) = T::new(612).await else { return };
        let ch = t.g(1).get() as i64 + 3;
        let spec = json!({"channels": [ch.to_string()], "words": [{"text": "hello"}], "reply": true, "delete_after": 60});
        let (g, rule) = rule(&t, ch, spec).await;
        answer(&t.app, rule, g, ch, 42, 777, "hello", "answer")
            .await
            .unwrap();
        let sent: Vec<(Option<i64>, String)> =
            sqlx::query_as("select posted_id, source from message_sends where guild_id = $1")
                .bind(g)
                .fetch_all(&t.app.pool)
                .await
                .unwrap();
        assert_eq!(sent, vec![(Some(1), "trigger".to_string())]);
        let log = t.mock.lock().unwrap().log.clone();
        let post = log
            .iter()
            .find(|l| l.starts_with(&format!("POST /channels/{ch}/messages ")))
            .expect("one answer");
        assert!(post.contains("\"message_id\":\"777\""), "a reply: {post}");
        assert!(
            post.contains("\"allowed_mentions\":{\"parse\":[]}"),
            "no pings: {post}"
        );
        assert!(post.contains("Hi <@42>"), "{post}");
        // Its delete time comes: the copy goes in Discord and in the Sent log.
        sqlx::query("update message_sends set delete_at = now() where guild_id = $1")
            .bind(g)
            .execute(&t.app.pool)
            .await
            .unwrap();
        while delete_due(&t.app).await.unwrap() {}
        let left: Option<i64> =
            sqlx::query_scalar("select posted_id from message_sends where guild_id = $1")
                .bind(g)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert_eq!(left, None);
        assert_eq!(t.calls(&format!("DELETE /channels/{ch}/messages/1")), 1);
        t.cleanup().await;
    }

    /// The note of a deleted channel stays on the card while the rule answers in its others.
    #[tokio::test]
    async fn an_answer_keeps_the_note_of_a_deleted_channel() {
        let Some(t) = T::new(637).await else { return };
        let ch = t.g(1).get() as i64 + 3;
        let channels = [ch.to_string(), "9".to_string()];
        let spec = json!({"channels": channels, "words": [{"text": "hello"}]});
        let (g, rule) = rule(&t, ch, spec).await;
        let card = || async {
            sqlx::query_scalar::<_, Option<String>>("select issue from message_rules where id = $1")
                .bind(rule)
                .fetch_one(&t.app.pool)
                .await
                .unwrap()
        };
        crate::msgrules::channel_deleted(&t.app, t.g(1), 9, Some("gone"))
            .await
            .unwrap();
        let note = Some("Channel #gone was deleted (id 9)".to_string());
        answer(&t.app, rule, g, ch, 42, 777, "hello", "answer")
            .await
            .unwrap();
        assert_eq!(card().await, note);
        // A failed answer stands above the note, and the next answer takes only the failure away.
        issue(&t.app, g, rule, "An answer failed: no")
            .await
            .unwrap();
        let both = card().await.unwrap();
        assert!(both.starts_with("An answer failed: no\n"), "{both}");
        answer(&t.app, rule, g, ch, 42, 778, "hello", "answer")
            .await
            .unwrap();
        assert_eq!(card().await, note);
        t.cleanup().await;
    }

    /// On cooldown the member gets the `dm.trigger_cooldown` entry by DM, with no pings.
    #[tokio::test]
    async fn the_cooldown_dm_is_the_entry() {
        let Some(t) = T::new(614).await else { return };
        let ch = t.g(1).get() as i64 + 3;
        let spec = json!({"channels": [ch.to_string()], "words": [{"text": "hello"}], "cooldown": 300, "dm_on_cooldown": 300});
        let (g, rule) = rule(&t, ch, spec).await;
        answer(&t.app, rule, g, ch, 42, 777, "hello", "cooldown")
            .await
            .unwrap();
        let log = t.mock.lock().unwrap().log.clone();
        let dm = log
            .iter()
            .find(|l| l.starts_with("POST /channels/77/messages "))
            .expect("one DM");
        assert!(
            dm.contains(&format!(
                "Brim answers “hello” in <#{ch}> at most once every 5 minutes"
            )),
            "{dm}"
        );
        assert!(dm.contains("\"allowed_mentions\":{\"parse\":[]}"), "{dm}");
        t.cleanup().await;
    }
}
