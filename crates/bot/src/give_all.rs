//! "Give a role to everyone" (`brim_core::give_all`): the heavy job that pages the members and
//! gives the run's role, paced by Discord's rate limits, from the saved place after a failure, and
//! paused while Brim protects the server.
use anyhow::Result;
use brim_core::{
    give_all::{self as run, Counts},
    give_role::For,
    jobs::Job,
};
use twilight_http::request::AuditLogReason;
use twilight_model::id::{marker::GuildMarker, Id};

use crate::{app::App, http_err, scheduler::Walk};

const REASON: &str = "Give a role to everyone (dashboard)";

/// [`run::KIND`]: one page at a time, for the run its payload names (`at`). Every
/// [`CHECK_EVERY`] members it saves its counts and place (a stop or a newer run ends it), waits
/// while Brim protects the server and checks that the rule still lets Brim give the role (else
/// the run fails with why). Bots and humans per the run's `who`; members who hold the role and
/// quarantined members and members a join raid caught are skipped and counted. A role or a right Discord no longer gives ends the
/// run as failed: the same call would fail for every member.
pub(crate) async fn job(app: &App, gid: Id<GuildMarker>, job: &Job) -> Result<()> {
    let g = gid.get() as i64;
    let walk = Walk::of(job);
    let Some(at) = job.payload["at"].as_i64() else {
        return Ok(());
    };
    loop {
        let Some(r) = run::running(&app.pool, g, at).await? else {
            return Ok(());
        };
        let Some(role) = Id::new_checked(r.role_id as u64) else {
            return Ok(run::end(&app.pool, g, Some(at), Some("the role is not valid")).await?);
        };
        if let Some(stop) = check(app, gid, role).await? {
            return stop.end(app, g, at, &walk).await;
        }
        // Join raid hits only, as the verification grant (`verify::grant_all`) reads them.
        let raiders: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT user_id FROM raid_log WHERE guild_id = $1 AND coalesce(code, '') NOT LIKE 'voice-%'",
        )
        .bind(g)
        .fetch_all(&app.pool)
        .await?;
        let after = r.after.and_then(|a| Id::new_checked(a as u64));
        let page = crate::permit_sync::members_page(app, gid, after).await?;
        let with_role = r.with_role.map(|w| w as u64);
        let mut c = Counts::default();
        // Saves the members before `i` with their counts: a stop, a protection, a timeout or an
        // error does not count anyone twice on the next try. False: the run no longer runs.
        let (page_ref, walk_ref) = (&page, &walk);
        let save = |i: usize, c: Counts| async move {
            match i.checked_sub(1).map(|p| page_ref[p].user.id) {
                Some(p) => {
                    let on = run::page(&app.pool, g, at, p.get() as i64, c).await?;
                    walk_ref.done_to(app, p).await?;
                    anyhow::Ok(on)
                }
                None => Ok(run::running(&app.pool, g, at).await?.is_some()),
            }
        };
        for (i, m) in page.iter().enumerate() {
            if i > 0 && i % CHECK_EVERY == 0 {
                if !save(i, c).await? {
                    return Ok(());
                }
                c = Counts::default();
                if let Some(stop) = check(app, gid, role).await? {
                    return stop.end(app, g, at, &walk).await;
                }
            }
            c.seen += 1;
            let roles: Vec<u64> = m.roles.iter().map(|r| r.get()).collect();
            if !r.who.takes(m.user.bot, &roles, with_role) {
                continue;
            }
            if m.roles.contains(&role) {
                c.had += 1;
                continue;
            }
            let u = m.user.id.get() as i64;
            if raiders.contains(&u) {
                c.raiders += 1;
                continue;
            }
            // Read for each member: a quarantine that began during the page holds too.
            if crate::permit_sync::now_held(app, g, u).await? {
                c.quarantined += 1;
                continue;
            }
            let add = app.http.add_guild_member_role(gid, m.user.id, role);
            match add.reason(REASON).await {
                Ok(_) => {
                    c.given += 1;
                    // A quarantine that began during the give: its saved roles miss this one.
                    if crate::permit_sync::now_held(app, g, u).await? {
                        let back = app.http.remove_guild_member_role(gid, m.user.id, role);
                        let back = back
                            .reason("The member was quarantined during the give")
                            .await;
                        if let Err(e) = back {
                            tracing::warn!(?e, %gid, user = u, "taking back the role failed");
                        }
                        (c.given, c.quarantined) = (c.given - 1, c.quarantined + 1);
                    }
                }
                Err(e) => {
                    let e = anyhow::Error::from(e);
                    match http_err::code(&e) {
                        // Unknown Member: left meanwhile, not counted.
                        Some(10007) => {}
                        // Unknown Role, Missing Access, Missing Permissions: every member would
                        // fail the same way.
                        Some(10011 | 50001 | 50013) => {
                            c.seen -= 1;
                            save(i, c).await?;
                            let why = format!("Discord refused: {}", http_err::why(&e));
                            return Ok(run::end(&app.pool, g, Some(at), Some(&why)).await?);
                        }
                        _ if http_err::refused(&e) => {
                            tracing::warn!(?e, %gid, user = u, "giving a member the role was refused");
                            c.refused += 1;
                        }
                        _ => {
                            c.seen -= 1;
                            save(i, c).await?;
                            return Err(e.context("giving a member the role"));
                        }
                    }
                }
            }
        }
        if !save(page.len(), c).await? {
            return Ok(());
        }
        if page.len() < crate::permit_sync::MEMBER_PAGE {
            return Ok(run::end(&app.pool, g, Some(at), None).await?);
        }
    }
}

/// Why a run cannot go on now.
enum Stop {
    /// Brim protects the server: the job tries again later from its saved place.
    Protecting,
    /// The rule no longer lets Brim give the role: the run fails.
    Rule(String),
}

impl Stop {
    async fn end(self, app: &App, g: i64, at: i64, walk: &Walk) -> Result<()> {
        match self {
            Stop::Protecting => walk.wait(app).await,
            Stop::Rule(why) => Ok(run::end(&app.pool, g, Some(at), Some(&why)).await?),
        }
    }
}

/// The checks before each page and every [`CHECK_EVERY`] members.
async fn check(
    app: &App,
    gid: Id<GuildMarker>,
    role: Id<twilight_model::id::marker::RoleMarker>,
) -> Result<Option<Stop>> {
    if crate::protecting::now(app, gid).await?.is_some() {
        return Ok(Some(Stop::Protecting));
    }
    let (_, no, _) = crate::give_role::allowed(app, gid, &[role], For::Everyone).await?;
    Ok(no
        .first()
        .map(|(_, why)| Stop::Rule(format!("Brim cannot give this role: {}", why.text()))))
}

/// Members between two checks for Stop and protection inside a page.
const CHECK_EVERY: usize = 50;

/// The job failed its last try: its run ends as failed, with Discord's answer.
pub(crate) async fn gave_up(app: &App, job: &Job, e: &anyhow::Error) {
    let Some(at) = job.payload["at"].as_i64() else {
        return;
    };
    let why = format!("Brim stopped after errors: {}", http_err::why(e));
    if let Err(e) = run::end(&app.pool, job.guild_id, Some(at), Some(&why)).await {
        tracing::warn!(?e, guild = job.guild_id, "ending the role run failed");
    }
}

#[cfg(test)]
mod tests {
    use crate::test_support::{ME, T};
    use brim_core::give_all::{self as run, Who};
    use brim_core::jobs::Job;
    use serde_json::json;

    /// One run per server: humans only, holders and quarantined members skipped and counted, a
    /// second start refused while one runs, Stop ends it, a role the rule refuses fails the run.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn give_to_everyone_follows_who_and_the_role_rule() {
        let Some(t) = T::new(906).await else { return };
        t.server_config(0, t.owner(), json!({})).await;
        let g = t.g(0).get();
        let gi = g as i64;
        t.set(|m| {
            m.roles.insert(
                g,
                vec![
                    (g, false, 0, 0),
                    (503, false, 0, 1),
                    (504, false, 0, 2),
                    (520, true, 8, 10),
                ],
            );
            m.members.insert((g, ME), vec![520]);
            m.members.insert((g, 851), vec![]);
            m.members.insert((g, 852), vec![503]);
            m.members.insert((g, 853), vec![]);
            m.members.insert((g, 854), vec![]);
            m.members.insert((g, 855), vec![504]);
            m.members.insert((g, 856), vec![]);
            m.bots.extend([ME, 854]);
        });
        t.app.invalidate_guild(t.g(0));
        t.exec("INSERT INTO quarantines (guild_id, user_id, saved_roles) VALUES ($1, 853, '{}')")
            .await;
        // 856: a join raid caught it.
        t.exec("INSERT INTO raid_log (guild_id, raid_ms, user_id, name) VALUES ($1, 1, 856, 'x')")
            .await;
        let job = |at: i64| Job {
            id: 0,
            guild_id: gi,
            kind: run::KIND.into(),
            payload: json!({ "at": at }),
            attempts: 0,
        };
        let t = &t;
        let go = |at: i64| async move { super::job(&t.app, t.g(0), &job(at)).await.unwrap() };
        let roles = |u: u64| t.mock.lock().unwrap().members[&(g, u)].clone();
        let start = |role: i64, who: Who, with: Option<i64>| async move {
            run::start(&t.app.pool, gi, role, who, with, 1, 6)
                .await
                .unwrap()
        };

        let one = start(503, Who::Humans, None).await.unwrap();
        assert_eq!(
            start(504, Who::All, None).await,
            None,
            "a second start while one runs"
        );
        assert_eq!(t.take(run::KIND).await.len(), 1);
        go(one).await;
        let r = run::get(&t.app.pool, gi).await.unwrap().unwrap();
        assert_eq!(r.state, "done");
        assert_eq!(
            (r.seen, r.given, r.had, r.quarantined, r.raiders, r.refused),
            (7, 2, 1, 1, 1, 0)
        );
        assert_eq!(roles(851), [503]);
        assert_eq!(roles(855), [504, 503]);
        assert!(roles(853).is_empty(), "quarantined");
        assert!(roles(856).is_empty(), "caught in a raid");
        assert!(roles(854).is_empty(), "a bot");

        // Members with a role only. The job of the run before does nothing to this one.
        let two = start(504, Who::Role, Some(503)).await.unwrap();
        go(one).await;
        assert_eq!(roles(851), [503]);
        go(two).await;
        assert_eq!(roles(851), [503, 504]);
        assert_eq!(roles(852), [503, 504]);
        assert!(roles(854).is_empty());

        // Stop before the job runs: nothing is given, the job is gone.
        t.set(|m| {
            m.members.insert((g, 851), vec![]);
        });
        let three = start(503, Who::All, None).await.unwrap();
        assert!(run::stop(&t.app.pool, gi, None).await.unwrap());
        assert!(!run::stop(&t.app.pool, gi, None).await.unwrap());
        assert!(t.take(run::KIND).await.is_empty());
        go(three).await;
        assert!(roles(851).is_empty());
        assert_eq!(
            run::get(&t.app.pool, gi).await.unwrap().unwrap().state,
            "stopped"
        );

        // A role the rule refuses (Discord manages it): the run fails with why, nothing given.
        let four = start(520, Who::All, None).await.unwrap();
        go(four).await;
        let r = run::get(&t.app.pool, gi).await.unwrap().unwrap();
        assert_eq!(r.state, "failed");
        let why = brim_core::give_role::Why::Managed.text();
        assert_eq!(r.why, Some(format!("Brim cannot give this role: {why}")));
        assert!(roles(851).is_empty());
        t.exec("DELETE FROM raid_log WHERE guild_id = $1").await;
        t.cleanup().await;
    }
}
