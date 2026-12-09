//! "Give a role to everyone" (`brim_core::give_all`): the heavy job that pages the members and
//! gives the run's role, paced by Discord's rate limits, from the saved place after a failure, and
//! paused while Brim protects the server.
use anyhow::Result;
use brim_core::{
    give_all::{self as run, Counts},
    give_role::For,
    jobs::{self, Job},
};
use serde_json::json;
use twilight_http::request::AuditLogReason;
use twilight_model::id::{marker::GuildMarker, Id};

use crate::{app::App, http_err, scheduler::Walk};

const REASON: &str = "Give a role to everyone (dashboard)";

/// [`run::KIND`]: one page at a time. Before each page it checks that the run still runs (Stop
/// ends it), that Brim does not protect the server (it waits) and that the rule still lets Brim
/// give the role (else the run fails with why). Bots and humans per the run's `who`; members who
/// hold the role and quarantined members are skipped and counted.
pub(crate) async fn job(app: &App, gid: Id<GuildMarker>, job: &Job) -> Result<()> {
    let g = gid.get() as i64;
    let walk = Walk::of(job);
    loop {
        let Some(r) = run::running(&app.pool, g).await? else {
            return Ok(());
        };
        if job.payload["at"].as_i64() != Some(r.at) {
            // For [`gave_up`]: which run this job belongs to.
            jobs::save_place(&app.pool, job.id, json!({ "at": r.at })).await?;
        }
        let Some(role) = Id::new_checked(r.role_id as u64) else {
            return Ok(run::end(&app.pool, g, Some(r.at), Some("the role is not valid")).await?);
        };
        if crate::protecting::now(app, gid).await?.is_some() {
            return walk.wait(app).await;
        }
        let (_, no, _) = crate::give_role::allowed(app, gid, &[role], For::Everyone).await?;
        if let Some((_, why)) = no.first() {
            let why = format!("Brim cannot give this role: {}", why.text());
            return Ok(run::end(&app.pool, g, Some(r.at), Some(&why)).await?);
        }
        let held = crate::verify::quarantined(app, gid).await?;
        let after = r.after.and_then(|a| Id::new_checked(a as u64));
        let page = crate::permit_sync::members_page(app, gid, after).await?;
        let with_role = r.with_role.map(|w| w as u64);
        let at = r.at;
        let mut c = Counts::default();
        // Saves the members before `i` with their counts: a stop, a protection or an error does
        // not count anyone twice on the next try.
        let (page_ref, walk_ref) = (&page, &walk);
        let save = |i: usize, c: Counts| async move {
            match i.checked_sub(1).map(|p| page_ref[p].user.id) {
                Some(p) => {
                    let on = run::page(&app.pool, g, at, p.get() as i64, c).await?;
                    walk_ref.done_to(app, p).await;
                    anyhow::Ok(on)
                }
                None => Ok(run::still(&app.pool, g, at).await?),
            }
        };
        for (i, m) in page.iter().enumerate() {
            if i % CHECK_EVERY == CHECK_EVERY - 1 {
                if !run::still(&app.pool, g, r.at).await? {
                    save(i, c).await?;
                    return Ok(());
                }
                if crate::protecting::now(app, gid).await?.is_some() {
                    save(i, c).await?;
                    return walk.wait(app).await;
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
            if held.contains(&(m.user.id.get() as i64)) {
                c.quarantined += 1;
                continue;
            }
            let add = app.http.add_guild_member_role(gid, m.user.id, role);
            let Err(e) = add.reason(REASON).await else {
                c.given += 1;
                continue;
            };
            let e = anyhow::Error::from(e);
            // A member who left meanwhile is not counted.
            if http_err::gone_any(&e) {
                continue;
            }
            if !http_err::refused(&e) {
                c.seen -= 1;
                save(i, c).await?;
                return Err(e.context("giving a member the role"));
            }
            tracing::warn!(?e, %gid, user = %m.user.id, "giving a member the role was refused");
            c.refused += 1;
        }
        if !save(page.len(), c).await? {
            return Ok(());
        }
        if page.len() < crate::permit_sync::MEMBER_PAGE {
            return Ok(run::end(&app.pool, g, Some(r.at), None).await?);
        }
    }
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
            m.bots.extend([ME, 854]);
        });
        t.app.invalidate_guild(t.g(0));
        t.exec("INSERT INTO quarantines (guild_id, user_id, saved_roles) VALUES ($1, 853, '{}')")
            .await;
        let job = || Job {
            id: 0,
            guild_id: gi,
            kind: run::KIND.into(),
            payload: json!({}),
            attempts: 0,
        };
        let go = || async { super::job(&t.app, t.g(0), &job()).await.unwrap() };
        let roles = |u: u64| t.mock.lock().unwrap().members[&(g, u)].clone();

        assert!(run::start(&t.app.pool, gi, 503, Who::Humans, None, 1, 6)
            .await
            .unwrap());
        assert!(
            !run::start(&t.app.pool, gi, 504, Who::All, None, 1, 6)
                .await
                .unwrap(),
            "a second start while one runs"
        );
        assert_eq!(t.take(run::KIND).await.len(), 1);
        go().await;
        let r = run::get(&t.app.pool, gi).await.unwrap().unwrap();
        assert_eq!(r.state, "done");
        assert_eq!(
            (r.seen, r.given, r.had, r.quarantined, r.refused),
            (6, 2, 1, 1, 0)
        );
        assert_eq!(roles(851), [503]);
        assert_eq!(roles(855), [504, 503]);
        assert!(roles(853).is_empty(), "quarantined");
        assert!(roles(854).is_empty(), "a bot");

        // Members with a role only.
        assert!(run::start(&t.app.pool, gi, 504, Who::Role, Some(503), 1, 6)
            .await
            .unwrap());
        go().await;
        assert_eq!(roles(851), [503, 504]);
        assert_eq!(roles(852), [503, 504]);
        assert!(roles(854).is_empty());

        // Stop before the job runs: nothing is given, the job is gone.
        t.set(|m| {
            m.members.insert((g, 851), vec![]);
        });
        assert!(run::start(&t.app.pool, gi, 503, Who::All, None, 1, 6)
            .await
            .unwrap());
        assert!(run::stop(&t.app.pool, gi).await.unwrap());
        assert!(!run::stop(&t.app.pool, gi).await.unwrap());
        assert!(t.take(run::KIND).await.is_empty());
        go().await;
        assert!(roles(851).is_empty());
        assert_eq!(
            run::get(&t.app.pool, gi).await.unwrap().unwrap().state,
            "stopped"
        );

        // A role the rule refuses (Discord manages it): the run fails with why, nothing given.
        assert!(run::start(&t.app.pool, gi, 520, Who::All, None, 1, 6)
            .await
            .unwrap());
        go().await;
        let r = run::get(&t.app.pool, gi).await.unwrap().unwrap();
        assert_eq!(r.state, "failed");
        let why = brim_core::give_role::Why::Managed.text();
        assert_eq!(r.why, Some(format!("Brim cannot give this role: {why}")));
        assert!(roles(851).is_empty());
        t.cleanup().await;
    }
}
