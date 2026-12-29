//! The one runner of saved messages that post by themselves: trigger answers (and their timed
//! deletes), schedules, sticky reposts and `/tag` posts. The bot queues the
//! work (`msgrules.rs`) and this task posts it through the shared send path
//! (`brim_core::msgsend`), with the bot's Discord client and its one rate limiter. A NOTIFY on
//! `message_runs` wakes it at once; it looks again at least every 10 s. Each queue row is claimed
//! once (`for update skip locked`), so a second bot during an update never posts it twice.
//! Every post waits while Brim protects the server (`brim_core::protect::why`), and the task
//! holds no lock a protection job takes.
use crate::app::App;
use brim_core::{
    msgsend::{self, Fail, Rest, Verb},
    permits::Level,
};
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use twilight_model::id::Id;

mod dead;
mod plans;
mod schedule;
mod sticky;
mod tag;
mod trigger;

pub(crate) use tag::result_entry;

/// The bot's Discord client for the shared send path: the raw client with the bot's one rate
/// limiter.
impl Rest for App {
    fn db(&self) -> &sqlx::PgPool {
        &self.pool
    }

    fn seal_key(&self) -> &[u8] {
        self.seal_key.as_bytes()
    }

    async fn app_id(&self) -> Option<String> {
        static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
        if let Some(id) = ID.get() {
            return Some(id.clone());
        }
        let a = self
            .http
            .current_user_application()
            .await
            .ok()?
            .model()
            .await
            .ok()?;
        Some(ID.get_or_init(|| a.id.to_string()).clone())
    }

    async fn call(
        &self,
        verb: Verb,
        path: &str,
        body: Option<Value>,
    ) -> anyhow::Result<(u16, Value)> {
        let method = match verb {
            Verb::Get => reqwest::Method::GET,
            Verb::Post => reqwest::Method::POST,
            Verb::Patch => reqwest::Method::PATCH,
            Verb::Delete => reqwest::Method::DELETE,
        };
        self.api.raw(method, path, body).await
    }
}

/// One run of each kind of queued work; true when more may be due.
pub(crate) async fn pass(app: &Arc<App>) -> bool {
    let mut more = false;
    for r in [
        trigger::answer_one(app).await,
        trigger::delete_due(app).await,
        schedule::tick(app).await,
        sticky::repost_one(app).await,
        tag::run_one(app).await,
        plans::run_one(app).await,
        dead::sweep_one(app).await,
    ] {
        match r {
            Ok(m) => more |= m,
            Err(e) => tracing::warn!(%e, "message runner: a run failed"),
        }
    }
    more
}

/// Runs the queued work, forever.
pub async fn run(app: Arc<App>, mut pause: crate::stop::Pause) {
    let mut listen = match sqlx::postgres::PgListener::connect_with(&app.pool).await {
        Ok(mut l) => l.listen("message_runs").await.ok().map(|_| l),
        Err(e) => {
            tracing::warn!(?e, "message runner: no LISTEN, work waits up to 10 s");
            None
        }
    };
    loop {
        let more = pass(&app).await;
        // A started run (a repost takes its row first) ends before the stop.
        if pause.stopped() {
            return;
        }
        // More may be due: go on at once.
        if more {
            continue;
        }
        let wait = Duration::from_secs(10);
        match listen.as_mut() {
            Some(l) => match pause.wait(tokio::time::timeout(wait, l.recv())).await {
                None => return,
                Some(Ok(Err(e))) => {
                    tracing::warn!(?e, "message runner: LISTEN dropped");
                    if pause
                        .wait(tokio::time::sleep(Duration::from_secs(1)))
                        .await
                        .is_none()
                    {
                        return;
                    }
                }
                Some(_) => {}
            },
            None => {
                if pause.wait(tokio::time::sleep(wait)).await.is_none() {
                    return;
                }
            }
        }
    }
}

/// The Messages module is off: no schedule, sticky, trigger answer or tag posts.
/// Why the runner waits: Brim protects the server now. The bot reads its memory first (a raid
/// it knows of before the database does), then the database (`crate::protecting::now`).
async fn emergency(app: &App, guild: i64) -> Result<Option<&'static str>, Fail> {
    let gid = Id::new_checked(guild as u64).ok_or(Fail::NotFound)?;
    Ok(crate::protecting::now(app, gid).await?.map(|w| w.text()))
}

async fn messages_off(app: &App, guild: i64) -> Result<bool, Fail> {
    Ok(!app.cfg(guild as u64).await?.modules.messages)
}

/// Whether the message was last saved (or vouched for) by an Owner, Extra Owner or Trusted Admin of
/// this Brim version: an older image's save after a rollback skips the rights check.
async fn trusted(app: &App, guild: i64, embed: i64) -> Result<bool, Fail> {
    Ok(sqlx::query_scalar(
        "select saved_level >= 3 and saved_at = updated_at from embeds where id = $1 and guild_id = $2",
    )
    .bind(embed)
    .bind(guild)
    .fetch_optional(&app.pool)
    .await?
    .unwrap_or(false))
}

/// Sets what the card says about the rule, for example why it did not run; an empty `text` takes it away. A trigger rule's note of
/// a deleted channel (`msgrules::channel_deleted`, the last line) stays: only a restore removes it.
async fn issue(app: &App, guild: i64, rule: i64, text: &str) -> Result<(), Fail> {
    sqlx::query(
        "update message_rules set issue = nullif(concat_ws(E'\\n', nullif($2, ''),
             substring(issue from '[^\\n]*was deleted \\(id [0-9]+\\)$')), '')
         where id = $1 and guild_id = $3",
    )
    .bind(rule)
    .bind(text)
    .bind(guild)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// Checks a channel with the one "may Brim post here" rule.
async fn check_channel(app: &App, guild: i64, channel: i64) -> Result<(), Fail> {
    let ch = msgsend::discord(app, Verb::Get, &format!("/channels/{channel}"), None)
        .await?
        .unwrap_or_default();
    msgsend::may_post(app, guild, &ch, true, true).await
}

/// A rule runs on the rights of who last saved it: an Owner, Extra Owner or Trusted Admin, as the
/// dashboard's save asks (security review). Once they lost that level the rule is turned off with
/// the reason on it, and logged once; a save by someone with the level turns it on again. True:
/// it may run. An unread level fails the run (it is tried again next time), and pauses nothing.
async fn saver_may_run(app: &App, guild: i64, rule: i64, what: &str) -> Result<bool, Fail> {
    // Sticky messages follow the same rule (owner decision 2026-11-17); `what` names the fixed table.
    let table = if what == "sticky message" {
        "sticky_msgs"
    } else {
        "message_rules"
    };
    let by: Option<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "select updated_by from {table} where id = $1 and guild_id = $2"
    )))
    .bind(rule)
    .bind(guild)
    .fetch_optional(&app.pool)
    .await?;
    let Some(by) = by else { return Ok(false) };
    let gid = Id::new_checked(guild as u64).ok_or(Fail::NotFound)?;
    let level = match Id::new_checked(by as u64) {
        Some(user) => {
            let owner = app.guild_info(gid).await?.owner;
            app.level(gid, owner, user).await?
        }
        None => Level::None,
    };
    if matches!(
        level,
        Level::TrustedAdmin | Level::ExtraOwner | Level::Owner
    ) {
        return Ok(true);
    }
    let text = format!(
        "Paused: the member who last saved this {what} (user id {by}) is no longer an Owner, Extra Owner or Trusted Admin. To confirm it, one of them chooses Change, turns it On and saves it."
    );
    // `updated_by` again: a save that confirmed it meanwhile is not paused.
    let paused = sqlx::query(sqlx::AssertSqlSafe(format!(
        "update {table} set enabled = false, issue = $3 where id = $1 and guild_id = $4 and enabled and updated_by = $2"
    )))
    .bind(rule)
    .bind(by)
    .bind(&text)
    .bind(guild)
    .execute(&app.pool)
    .await?
    .rows_affected();
    if paused > 0 {
        let line = format!(
            "Brim paused the custom message {what} #{rule}: {}, who last saved it, is no longer an Owner, Extra Owner or Trusted Admin. It runs again once one of them saves it.",
            brim_core::people::person(by)
        );
        // 0: Brim itself made the change.
        crate::channel_push::history(app, guild, 0, &line).await;
    }
    Ok(false)
}
