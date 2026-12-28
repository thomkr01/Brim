//! The Revert Center's revert as a bot job (B48). The dashboard picks the rows and queues this job;
//! the bot undoes them one by one under the server's rewrite lock, so a restore, a nuke revert and
//! this never run at once. Each row is marked reverted as soon as it is undone, so a job that a
//! restart or protection stops goes on from the next row and never undoes a row twice.
use anyhow::{Context, Result};
use brim_antinuke::Inverse;
use brim_core::permits::Level;
use brim_logging::{
    embed::{DONE, RED},
    Log, LogKind,
};
use serde_json::Value;
use std::collections::HashMap;
use twilight_model::id::{
    marker::{GuildMarker, UserMarker},
    Id,
};

use crate::{antinuke, app::App, events::send_log, protecting};

pub(crate) const KIND: &str = "revert_rows";

/// What one run did, for the History line and the server log.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Report {
    pub done: usize,
    pub failed: Vec<String>,
    /// Left for staff: a ban or a newer ban, a quarantine, a bot's cleared role.
    pub skipped: usize,
    /// Done by an Owner, Extra Owner, Trusted Admin or Brim, and the asker may not include them.
    pub protected: usize,
    pub reinvite: Vec<u64>,
    /// Brim started to protect the server, so the run stopped; the rest follows later.
    pub paused: bool,
}

/// Runs the job. `payload`: `ids` (action_log rows), `by` (who asked), `owners` (also undo what an
/// Owner, Extra Owner or Trusted Admin did; only an Owner or Extra Owner may).
pub(crate) async fn run(
    app: &App,
    gid: Id<GuildMarker>,
    job_id: i64,
    payload: &Value,
) -> Result<()> {
    let ids: Vec<i64> = payload["ids"]
        .as_array()
        .context("job payload has no ids")?
        .iter()
        .filter_map(Value::as_i64)
        .collect();
    let by = Id::<UserMarker>::new_checked(payload["by"].as_u64().unwrap_or_default())
        .context("job payload has no by")?;
    let owner = app.guild_info(gid).await?.owner;
    let level = app.level(gid, owner, by).await?;
    let owners = payload["owners"] == true && matches!(level, Level::Owner | Level::ExtraOwner);
    let mut r = Report::default();
    let undone = undo(app, gid, (owner, by, owners), &ids, &mut r);
    let undone = crate::backup::as_rewrite(app, gid, undone).await;
    // What this part did is reported now, also when it failed: the next try reads only the rows
    // still open.
    if (undone.is_ok() && !r.paused) || r.done > 0 || !r.failed.is_empty() {
        report(app, gid, by, &r).await;
    }
    undone?;
    if r.paused {
        // Brim protects the server now: the rest waits, without a counted try.
        brim_core::jobs::retry(&app.pool, job_id, 60, false).await?;
        return Err(crate::channel_push::Held.into());
    }
    Ok(())
}

/// Undoes the rows, newest first. When Brim starts to protect the server it stops (`paused`); the
/// rows undone so far are marked.
async fn undo(
    app: &App,
    gid: Id<GuildMarker>,
    (owner, by, owners): (Id<UserMarker>, Id<UserMarker>, bool),
    ids: &[i64],
    r: &mut Report,
) -> Result<()> {
    let g = gid.get() as i64;
    // Newest first so later changes are undone before the ones they depend on.
    let rows: Vec<(i64, i64, Value, Option<i32>)> = sqlx::query_as(
        "SELECT id, actor_id, inverse, case_no FROM action_log
         WHERE guild_id = $1 AND id = ANY($2) AND NOT reverted AND inverse IS NOT NULL
         ORDER BY created_at DESC, id DESC",
    )
    .bind(g)
    .bind(ids)
    .fetch_all(&app.pool)
    .await?;
    // Read once per actor: each read asks Discord, and a nuker has hundreds of rows.
    let mut immune_of = HashMap::new();
    for (id, actor_id, raw, case_no) in rows {
        if protecting::now(app, gid).await?.is_some() {
            r.paused = true;
            return Ok(());
        }
        // An owner's, TA's or Brim's own row is undone only when an owner asked for it.
        if let Some(a) = Id::<UserMarker>::new_checked(actor_id as u64).filter(|_| !owners) {
            let immune = match immune_of.get(&a) {
                Some(&known) => known,
                None => {
                    let read = a == app.me || app.level(gid, owner, a).await?.immune();
                    immune_of.insert(a, read);
                    read
                }
            };
            if immune {
                r.protected += 1;
                continue;
            }
        }
        let inv: Inverse = match serde_json::from_value(raw) {
            Ok(i) => i,
            Err(e) => {
                r.failed.push(format!("#{id}: {e}"));
                continue;
            }
        };
        match &inv {
            // A quarantine and a bot's cleared role stay: putting them back frees a nuker.
            op if antinuke::bot_contain_op(op) => {
                r.skipped += 1;
                continue;
            }
            // An old row must not lift a ban or timeout made after it: left for staff, as a rename is.
            Inverse::Unban { user } | Inverse::Untimeout { user, .. }
                if !brim_core::cases::lift_current(&app.pool, g, id, *user as i64, case_no)
                    .await? =>
            {
                r.skipped += 1;
                continue;
            }
            // Banning again after an unban: only while that unban is still the last word, and
            // never a member Brim's own commands would not ban.
            Inverse::Ban { user, .. }
                if !antinuke::reban_ok(app, gid, id, *user, actor_id).await? =>
            {
                r.skipped += 1;
                continue;
            }
            Inverse::Reinvite { user } => r.reinvite.push(*user),
            op => match antinuke::apply_inverse(app, gid, op).await {
                // The value changed since: a staff matter, so the row stays open.
                Ok(false) => {
                    r.skipped += 1;
                    continue;
                }
                Ok(true) => {}
                Err(e) if crate::http_err::gone_any(&e) => {}
                Err(e) => {
                    r.failed.push(format!("#{id}: {e}"));
                    continue;
                }
            },
        }
        // The revert unbans as Brim, so Brim cannot tell that staff lifted a Raider List ban.
        if let Inverse::Unban { user } = inv {
            brim_core::raiders::allow(&app.pool, g, user as i64, by.get() as i64).await?;
        }
        sqlx::query("UPDATE action_log SET reverted = true WHERE id = $1")
            .bind(id)
            .execute(&app.pool)
            .await?;
        r.done += 1;
    }
    Ok(())
}

/// The History line and the server log of a finished run.
async fn report(app: &App, gid: Id<GuildMarker>, by: Id<UserMarker>, r: &Report) {
    let text = summary(r);
    let line =
        sqlx::query("INSERT INTO dashboard_audit (guild_id, user_id, text) VALUES ($1, $2, $3)")
            .bind(gid.get() as i64)
            .bind(by.get() as i64)
            .bind(format!(
                "Brim reverted for {}: {text}",
                brim_core::people::person(by)
            ))
            .execute(&app.pool)
            .await;
    if let Err(e) = line {
        tracing::warn!(?e, "the revert's History line was not stored");
    }
    let (title, color, key) = match r.failed.is_empty() {
        true => ("Actions Reverted", DONE, "log.server.actions_reverted"),
        false => (
            "Actions Partly Reverted",
            RED,
            "log.server.actions_partly_reverted",
        ),
    };
    let asked = brim_core::people::person(by);
    let log = Log::new(title, color)
        .entry(key)
        .line("Asked by", &asked)
        .text(&text)
        .var("by", &asked)
        .var("result", &text);
    if let Err(e) = send_log(app, gid.get(), LogKind::Server, log).await {
        tracing::warn!(?e, "the revert log failed");
    }
}

/// The result in words, under Discord's limits (lists are capped).
fn summary(r: &Report) -> String {
    let mut parts = vec![format!("{} action(s) undone", r.done)];
    if !r.failed.is_empty() {
        let failed = antinuke::capped(r.failed.iter().cloned());
        parts.push(format!("{} failed ({})", r.failed.len(), failed.join("; ")));
    }
    if r.skipped > 0 {
        parts.push(format!("{} left for staff", r.skipped));
    }
    if r.protected > 0 {
        parts.push(format!(
            "{} done by an Owner, Extra Owner, Trusted Admin or Brim not undone",
            r.protected
        ));
    }
    if !r.reinvite.is_empty() {
        let who = antinuke::capped(r.reinvite.iter().map(|u| format!("<@{u}>")));
        parts.push(format!("re-invite by hand: {}", who.join(" ")));
    }
    if r.paused {
        parts.push("paused while Brim protects the server; the rest follows".into());
    }
    parts.join(". ") + "."
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::T;

    /// The rows undo one by one: an old ban row that a later ban covers stays, an owner's row is
    /// held back, and the result goes to History.
    #[tokio::test]
    async fn the_job_reverts_the_rows_and_leaves_what_staff_must_judge() {
        let Some(t) = T::new(903).await else { return };
        let gid = t.g(0);
        let g = gid.get() as i64;
        let owner = t.owner();
        t.exec("DELETE FROM dashboard_audit WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.server_config(0, owner, serde_json::json!({})).await;
        t.ban(0, 5, "nuker's ban");
        t.ban(0, 6, "nuker's ban");
        // Anti-nuke's row for 5 (no case), a later ban of 5, a ban of 6, and the owner's own row.
        let ids: Vec<i64> = sqlx::query_scalar(
            "INSERT INTO action_log (guild_id, actor_id, action, target_id, inverse) VALUES
             ($1, 40, 'Ban', 5, '{\"op\": \"unban\", \"user\": 5}'),
             ($1, 41, 'ban', 5, '{\"op\": \"unban\", \"user\": 5}'),
             ($1, 41, 'ban', 6, '{\"op\": \"unban\", \"user\": 6}'),
             ($1, $2, 'ban', 7, '{\"op\": \"unban\", \"user\": 7}') RETURNING id",
        )
        .bind(g)
        .bind(owner as i64)
        .fetch_all(&t.app.pool)
        .await
        .unwrap();
        let payload =
            serde_json::json!({"ids": [ids[0], ids[2], ids[3]], "by": owner, "owners": false});
        run(&t.app, gid, 0, &payload).await.unwrap();
        assert!(t.banned(0, 5).is_some(), "a later ban of 5 stays");
        assert!(t.banned(0, 6).is_none(), "6 is unbanned");
        let reverted: Vec<i64> = sqlx::query_scalar(
            "SELECT id FROM action_log WHERE guild_id = $1 AND reverted ORDER BY id",
        )
        .bind(g)
        .fetch_all(&t.app.pool)
        .await
        .unwrap();
        assert_eq!(reverted, [ids[2]]);
        let line: String =
            sqlx::query_scalar("SELECT text FROM dashboard_audit WHERE guild_id = $1")
                .bind(g)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert!(
            line.contains("1 action(s) undone") && line.contains("1 left for staff"),
            "{line}"
        );
        assert!(line.contains("1 done by an Owner"), "{line}");
        // Run again (a restart): nothing is undone twice.
        run(&t.app, gid, 0, &payload).await.unwrap();
        assert_eq!(t.calls(&format!("guilds/{g}/bans/6")), 1, "one unban only");
        t.exec("DELETE FROM dashboard_audit WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.cleanup().await;
    }

    /// A run that fails part way still says what it undid: the retry reads only the open rows.
    #[tokio::test]
    async fn a_run_that_fails_part_way_reports_the_rows_it_undid() {
        let Some(t) = T::new(180).await else { return };
        let gid = t.g(0);
        let g = gid.get() as i64;
        let owner = t.owner();
        t.exec("DELETE FROM dashboard_audit WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.server_config(0, owner, serde_json::json!({})).await;
        t.ban(0, 5, "nuker's ban");
        // Newest first: the second row is undone, then the actor of the first cannot be read.
        let ids: Vec<i64> = sqlx::query_scalar(
            "INSERT INTO action_log (guild_id, actor_id, action, target_id, inverse) VALUES
             ($1, 41, 'ban', 6, '{\"op\": \"unban\", \"user\": 6}'),
             ($1, 40, 'ban', 5, '{\"op\": \"unban\", \"user\": 5}') RETURNING id",
        )
        .bind(g)
        .fetch_all(&t.app.pool)
        .await
        .unwrap();
        t.set(|m| m.fail_at = Some(format!("GET /guilds/{g}/members/41")));
        let payload = serde_json::json!({"ids": ids, "by": owner, "owners": false});
        assert!(run(&t.app, gid, 0, &payload).await.is_err());
        let line: String =
            sqlx::query_scalar("SELECT text FROM dashboard_audit WHERE guild_id = $1")
                .bind(g)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert!(line.contains("1 action(s) undone"), "{line}");
        t.exec("DELETE FROM dashboard_audit WHERE guild_id BETWEEN $1 AND $1 + 9")
            .await;
        t.cleanup().await;
    }

    #[test]
    fn the_summary_names_each_part_and_caps_lists() {
        let calm = Report {
            done: 3,
            ..Default::default()
        };
        assert_eq!(summary(&calm), "3 action(s) undone.");
        let full = Report {
            done: 1,
            failed: (0..12).map(|i| format!("#{i}: refused")).collect(),
            skipped: 2,
            protected: 4,
            reinvite: vec![7, 8],
            paused: false,
        };
        let s = summary(&full);
        assert!(s.contains("12 failed") && s.contains("and 2 more"), "{s}");
        assert!(s.contains("2 left for staff") && s.contains("4 done by an Owner"));
        assert!(s.ends_with("re-invite by hand: <@7> <@8>."), "{s}");
    }
}
