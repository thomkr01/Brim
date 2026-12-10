//! Sticky reposts. A sticky is always the last message in its channel: `msgrules.rs` waits until
//! the channel has been quiet for 3 seconds and queues a repost (`sticky_runs`); this posts a new
//! copy of each of the channel's stickies and then deletes its old one, by the id it stored.
use super::{check_channel, messages_off, saver_may_run, trusted};
use crate::app::App;
use brim_core::msgsend::{self, Fail, Sender};

/// Reposts in a row caused by bot messages only, before the sticky pauses (plan 4d.7).
const BOT_STREAK: i32 = 10;
/// A repost queued longer ago than this is dropped (Brim was down); the next message queues one.
const STALE_SECS: i64 = 120;
const PAUSED: &str = "Paused: another bot keeps posting here. Switch it on again to go on";

async fn issue(app: &App, guild: i64, ids: &[i64], text: &str) -> Result<(), Fail> {
    sqlx::query(
        "update sticky_msgs set issue = $2 where id = any($1) and issue is distinct from $2 and guild_id = $3",
    )
    .bind(ids)
    .bind(text)
    .bind(guild)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// Claims and runs one queued repost; true when one was taken (more may wait).
pub(super) async fn repost_one(app: &App) -> Result<bool, Fail> {
    let run: Option<(i64, i64, bool, f64)> = sqlx::query_as(
        "delete from sticky_runs where channel_id =
             (select channel_id from sticky_runs order by created_at limit 1 for update skip locked)
         returning channel_id, guild_id, bots_only, extract(epoch from now() - created_at)::float8",
    )
    .fetch_optional(&app.pool)
    .await?;
    let Some((channel, guild, bots_only, age)) = run else {
        return Ok(false);
    };
    if age <= STALE_SECS as f64 {
        // One repost per channel at a time, also across two bots during an update: the lock is
        // held on its own connection and goes with it if the process dies.
        let mut conn = app.pool.acquire().await?;
        let key = (channel % i64::from(i32::MAX)) as i32;
        let got: bool =
            sqlx::query_scalar("select pg_try_advisory_lock(hashtext('sticky_runs'), $1)")
                .bind(key)
                .fetch_one(&mut *conn)
                .await?;
        if !got {
            // The other run posts the newest copies; this one goes again after it.
            sqlx::query(
                "insert into sticky_runs (channel_id, guild_id, bots_only, created_at)
                 values ($1, $2, $3, now() - make_interval(secs => $4))
                 on conflict (channel_id) do update set bots_only = sticky_runs.bots_only and excluded.bots_only",
            )
            .bind(channel)
            .bind(guild)
            .bind(bots_only)
            .bind(age)
            .execute(&app.pool)
            .await?;
            return Ok(false);
        }
        if let Err(e) = repost(app, guild, channel, bots_only).await {
            tracing::warn!(%e, channel, "sticky repost failed");
        }
        sqlx::query("select pg_advisory_unlock(hashtext('sticky_runs'), $1)")
            .bind(key)
            .execute(&mut *conn)
            .await?;
    }
    // Rows of copies already replaced only count toward the per-minute cap.
    sqlx::query(
        "delete from message_sends where guild_id = $1 and source = 'sticky' and posted_id is null
         and sent_at < now() - interval '2 minutes'",
    )
    .bind(guild)
    .execute(&app.pool)
    .await?;
    Ok(true)
}

/// Posts a channel's stickies again in their order (lowest first, so the highest ends at the very
/// bottom); each new copy is posted before its old one is deleted.
async fn repost(app: &App, guild: i64, channel: i64, bots_only: bool) -> Result<(), Fail> {
    let rows: Vec<(i64, i64, bool)> = sqlx::query_as(
        "select id, embed_id, bots from sticky_msgs where channel_id = $1 and guild_id = $2 and enabled
         order by position",
    )
    .bind(channel)
    .bind(guild)
    .fetch_all(&app.pool)
    .await?;
    // Only bot messages came in: the first sticky that also moves after other bots goes down, and
    // every one after it in the order, so the order holds.
    let first = if bots_only {
        rows.iter().position(|r| r.2).unwrap_or(rows.len())
    } else {
        0
    };
    let rows: Vec<(i64, i64)> = rows[first..].iter().map(|r| (r.0, r.1)).collect();
    if rows.is_empty() {
        return Ok(());
    }
    // Module off means off: a save or a message does not post a sticky then.
    if messages_off(app, guild).await? {
        return Ok(());
    }
    let ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
    // Paused reposts are not made later (plan 4): the next message after the pause queues one.
    if let Some(why) = msgsend::emergency(app, guild).await? {
        return issue(app, guild, &ids, &format!("Skipped a repost: {why}")).await;
    }
    let mut ok = Vec::with_capacity(rows.len());
    for r in rows {
        if saver_may_run(app, guild, r.0, "sticky message").await? {
            ok.push(r);
        }
    }
    let mut rows = ok;
    if rows.is_empty() {
        return Ok(());
    }
    let ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
    if bots_only {
        let paused: Vec<Option<i64>> = sqlx::query_scalar(
            "update sticky_msgs set bot_streak = bot_streak + 1,
                 enabled = bot_streak + 1 < $2, issue = case when bot_streak + 1 >= $2 then $3 else issue end
             where id = any($1) returning case when not enabled then id end",
        )
        .bind(&ids)
        .bind(BOT_STREAK)
        .bind(PAUSED)
        .fetch_all(&app.pool)
        .await?;
        let paused: Vec<i64> = paused.into_iter().flatten().collect();
        rows.retain(|r| !paused.contains(&r.0));
        if rows.is_empty() {
            return Ok(());
        }
    } else {
        sqlx::query(
            "update sticky_msgs set bot_streak = 0 where channel_id = $1 and guild_id = $2 and bot_streak > 0",
        )
        .bind(channel)
        .bind(guild)
        .execute(&app.pool)
        .await?;
    }
    // The channel may have become a log, ticket, verification or appeal channel since the save.
    if let Err(e) = check_channel(app, guild, channel).await {
        let text = match e {
            Fail::Refused(t) => format!("Skipped a repost: {t}"),
            e => return Err(e),
        };
        return issue(app, guild, &ids, &text).await;
    }
    for (sid, embed) in rows {
        if let Err(e) = repost_sticky(app, guild, channel, sid, embed).await {
            let text = match &e {
                Fail::Refused(t) => format!("A repost failed: {t}"),
                _ => "A repost failed: Brim tries again after the next message".into(),
            };
            tracing::warn!(%e, sid, "sticky repost failed");
            issue(app, guild, &[sid], &text).await?;
            if text.contains("per minute") {
                break;
            }
        }
    }
    Ok(())
}

async fn repost_sticky(
    app: &App,
    guild: i64,
    channel: i64,
    sid: i64,
    embed: i64,
) -> Result<(), Fail> {
    // An older image's save (after a rollback) changed the text without the rights check.
    if !trusted(app, guild, embed).await? {
        return Err(Fail::Refused(
            "the message was changed by an older Brim version. An Owner, Extra Owner or Trusted Admin must save it again".into(),
        ));
    }
    let r = msgsend::ready(app, guild, embed, Some(channel), false).await?;
    let by = Sender {
        user: 0,
        who: "Sticky".into(),
        rule: None,
        answer: None,
        sticky: true,
    };
    let Some((posted, warning)) = msgsend::send_copy(app, guild, embed, r, by).await? else {
        return Err(Fail::Refused(format!(
            "more than {} sticky reposts per minute in this server",
            msgsend::STICKY_CAP
        )));
    };
    let send: Option<i64> = sqlx::query_scalar(
        "select id from message_sends where posted_id = $1 and embed_id = $2 and channel_id = $3
         and guild_id = $4 and source = 'sticky' order by id desc limit 1",
    )
    .bind(posted)
    .bind(embed)
    .bind(channel)
    .bind(guild)
    .fetch_optional(&app.pool)
    .await?;
    // The row lock orders two reposts of one sticky: each takes down the copy it replaced.
    let old: Option<(Option<i64>, Option<i64>)> = sqlx::query_as(
        "update sticky_msgs s set posted_id = $2, send_id = $3, issue = $4
         from (select id, posted_id, send_id from sticky_msgs where id = $1 and guild_id = $6 for update) o
         where s.id = o.id and s.enabled and s.channel_id = $5
         returning o.posted_id, o.send_id",
    )
    .bind(sid)
    .bind(posted)
    .bind(send)
    .bind(&warning)
    .bind(channel)
    .bind(guild)
    .fetch_optional(&app.pool)
    .await?;
    match old {
        // Switched off, moved or deleted meanwhile: the new copy goes too.
        None => {
            msgsend::remove_sticky_copy(app, guild, channel, posted, send).await;
        }
        Some((Some(p), s)) if p != posted => {
            if !msgsend::remove_sticky_copy(app, guild, channel, p, s).await {
                issue(
                    app,
                    guild,
                    &[sid],
                    "Brim could not delete an older copy: delete it by hand",
                )
                .await?;
            }
        }
        Some(_) => {}
    }
    // A copy whose post was never saved to the sticky (a restart between post and save) is
    // still in the Sent log: take it down now. Only older ones, so a save that posts at this
    // moment keeps its new copy.
    let lost: Vec<(i64, i64)> = sqlx::query_as(
        "select id, posted_id from message_sends where guild_id = $1 and channel_id = $2
         and embed_id = $3 and source = 'sticky' and posted_id is not null and posted_id <> $4
         and sent_at < now() - interval '1 minute'
         and posted_id not in (select posted_id from sticky_msgs where channel_id = $2 and posted_id is not null)
         limit 10",
    )
    .bind(guild)
    .bind(channel)
    .bind(embed)
    .bind(posted)
    .fetch_all(&app.pool)
    .await?;
    for (send, copy) in lost {
        msgsend::remove_sticky_copy(app, guild, channel, copy, Some(send)).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::test_support::T;

    async fn sticky(t: &T, i: u64, bots: bool, streak: i32, saver: i64) -> (i64, i64) {
        t.server_config(i, t.owner(), serde_json::json!({})).await;
        let g = t.g(i).get() as i64;
        let embed: i64 = sqlx::query_scalar(
            "insert into embeds (guild_id, name, message, updated_by, saved_level, saved_at, updated_at)
             values ($1, 'n', '{\"content\": \"hi\"}', $2, 4, now(), now()) returning id",
        )
        .bind(g)
        .bind(saver)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        let ch = g + 7;
        sqlx::query(
            "insert into sticky_msgs (embed_id, guild_id, channel_id, position, bots, bot_streak, created_by, updated_by)
             values ($1, $2, $3, 1, $4, $5, $6, $6)",
        )
        .bind(embed)
        .bind(g)
        .bind(ch)
        .bind(bots)
        .bind(streak)
        .bind(saver)
        .execute(&t.app.pool)
        .await
        .unwrap();
        (g, ch)
    }

    async fn state(t: &T, ch: i64) -> (bool, String) {
        let (on, issue): (bool, Option<String>) =
            sqlx::query_as("select enabled, issue from sticky_msgs where channel_id = $1")
                .bind(ch)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        (on, issue.unwrap_or_default())
    }

    /// Ten reposts in a row caused by bots only pause the sticky, with the reason.
    #[tokio::test]
    async fn a_bot_streak_pauses_the_sticky() {
        let Some(t) = T::new(607).await else { return };
        let (g, ch) = sticky(&t, 1, true, 9, t.owner() as i64).await;
        super::repost(&t.app, g, ch, true).await.unwrap();
        let (on, issue) = state(&t, ch).await;
        assert!(!on);
        assert!(issue.starts_with("Paused"), "{issue}");
        t.cleanup().await;
    }

    /// security review for stickies: a sticky whose last saver lost the level is not reposted.
    #[tokio::test]
    async fn a_sticky_of_a_removed_saver_is_paused() {
        let Some(t) = T::new(608).await else { return };
        let (g, ch) = sticky(&t, 1, false, 0, 9).await;
        super::repost(&t.app, g, ch, false).await.unwrap();
        let (on, issue) = state(&t, ch).await;
        assert!(!on);
        assert!(
            issue.starts_with("Paused: the member who last saved this sticky message (user id 9)"),
            "{issue}"
        );
        t.cleanup().await;
    }

    /// The bot posts a new copy through its own client and the shared send path, records it in
    /// the Sent log before the post, and keeps its id on the sticky.
    #[tokio::test]
    async fn the_bot_posts_the_copy_and_keeps_its_id() {
        let Some(t) = T::new(609).await else { return };
        let (g, ch) = sticky(&t, 1, false, 0, t.owner() as i64).await;
        t.set(|m| {
            m.text_channels.insert(ch as u64, (g as u64, false));
        });
        super::repost(&t.app, g, ch, false).await.unwrap();
        let (on, issue) = state(&t, ch).await;
        assert!(on && issue.is_empty(), "{issue}");
        let posted: Option<i64> =
            sqlx::query_scalar("select posted_id from sticky_msgs where channel_id = $1")
                .bind(ch)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert_eq!(posted, Some(1));
        let (source, copy): (String, Option<i64>) = sqlx::query_as(
            "select source, posted_id from message_sends where guild_id = $1 and channel_id = $2",
        )
        .bind(g)
        .bind(ch)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        assert_eq!((source.as_str(), copy), ("sticky", Some(1)));
        let log = t.mock.lock().unwrap().log.clone();
        let post = log
            .iter()
            .find(|l| l.starts_with(&format!("POST /channels/{ch}/messages ")))
            .expect("one post");
        assert!(post.contains("\"content\":\"hi\""), "{post}");
        assert!(
            post.contains("\"parse\":[]"),
            "a sticky never pings: {post}"
        );
        t.cleanup().await;
    }

    /// A repost posts the new copy first, then deletes the old one, so one copy stays up.
    #[tokio::test]
    async fn a_repost_replaces_the_old_copy() {
        let Some(t) = T::new(620).await else { return };
        let (g, ch) = sticky(&t, 1, false, 0, t.owner() as i64).await;
        t.set(|m| {
            m.text_channels.insert(ch as u64, (g as u64, false));
        });
        // The mock gives every message id 1: the old copy has its own id to see it deleted.
        sqlx::query(
            "with s as (insert into message_sends (embed_id, guild_id, channel_id, posted_id, body, sent_by, detail, source)
               select embed_id, guild_id, channel_id, 5, '{}', 0, '', 'sticky' from sticky_msgs where channel_id = $1 returning id)
             update sticky_msgs set posted_id = 5, send_id = s.id from s where channel_id = $1",
        )
        .bind(ch)
        .execute(&t.app.pool)
        .await
        .unwrap();
        super::repost(&t.app, g, ch, false).await.unwrap();
        let posted: Option<i64> =
            sqlx::query_scalar("select posted_id from sticky_msgs where channel_id = $1")
                .bind(ch)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert_eq!(posted, Some(1), "a new copy is posted");
        assert_eq!(
            t.calls(&format!("DELETE /channels/{ch}/messages/5")),
            1,
            "the old copy is deleted"
        );
        let up: i64 = sqlx::query_scalar(
            "select count(*) from message_sends where channel_id = $1 and source = 'sticky' and posted_id is not null",
        )
        .bind(ch)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        assert_eq!(up, 1, "one copy is up");
        t.cleanup().await;
    }
}
