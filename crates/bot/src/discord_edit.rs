//! The bot's side of Edit in Discord (`brim_core::discord_edit`): Anti Nuke asks [`spared`] for each
//! channel audit entry of the starter; the database notes the channel and decides, so nothing is
//! read from memory that an End, Save or Discard on the dashboard could leave stale. Protection
//! ends the mode ([`protection`]), and the end job takes the role off.
use crate::app::App;
use anyhow::Result;
use brim_core::discord_edit::{self as mode, Act};
use twilight_model::id::{
    marker::{GuildMarker, UserMarker},
    Id,
};

/// The one rule (`brim_core::discord_edit::spares`) for a channel audit entry: the database noted
/// the channel for `actor` at the entry's own time (`at_ms`), Brim does not protect the server,
/// and the starter still has the level or the permit for it. A doubt (a failed read) spares
/// nothing. A channel of the starter is noted even when the entry is not spared (a delete):
/// Save and Discard work on that list.
pub(crate) async fn spared(
    app: &App,
    gid: Id<GuildMarker>,
    actor: Id<UserMarker>,
    channel: u64,
    at_ms: i64,
    act: Act,
) -> bool {
    let g = gid.get() as i64;
    let made = act == Act::Make;
    let noted = match mode::note(
        &app.pool,
        g,
        actor.get() as i64,
        channel as i64,
        at_ms,
        made,
    )
    .await
    {
        Ok(n) => n,
        Err(e) => {
            tracing::warn!(?e, guild = g, "noting an Edit in Discord channel failed");
            return false;
        }
    };
    if !mode::spares(noted, false, act) {
        return false;
    }
    let protecting = crate::protecting::now_or_doubt(app, gid).await.is_some();
    if !mode::spares(noted, protecting, act) {
        return false;
    }
    let level = match app.guild_info(gid).await {
        Ok(info) => app.level(gid, info.owner, actor).await,
        Err(e) => Err(e),
    };
    matches!(level, Ok(l) if l.immune() || l.has(mode::PERM))
}

/// Brim protects the server now: the mode ends at once. One UPDATE, no read first, so a mode just
/// started is never missed.
pub(crate) async fn protection(app: &App, gid: Id<GuildMarker>) {
    let g = gid.get() as i64;
    match mode::end(&app.pool, g, "Brim started to protect the server", false).await {
        Ok(true) => {
            history(
                app,
                gid,
                "Edit in Discord ended: Brim started to protect the server",
            )
            .await;
        }
        Ok(false) => {}
        Err(e) => tracing::warn!(?e, "ending Edit in Discord for protection failed"),
    }
}

/// The end job. `{"time": true}`: the mode ends at its time. `{"user", "role"}`: the role comes off
/// that person, unless they started the mode that is on now. Tried again on an error.
pub(crate) async fn end_job(app: &App, gid: Id<GuildMarker>, p: &serde_json::Value) -> Result<()> {
    let g = gid.get() as i64;
    if p["time"] == true {
        if mode::end(&app.pool, g, "its time was up", true).await? {
            history(app, gid, "Edit in Discord ended: its time was up").await;
        }
        return Ok(());
    }
    let id = |k: &str| p[k].as_str().and_then(|v| v.parse::<u64>().ok());
    let (Some(user), Some(role)) = (
        id("user").and_then(Id::<UserMarker>::new_checked),
        id("role").and_then(Id::new_checked),
    ) else {
        return Ok(());
    };
    let m = mode::get(&app.pool, g).await?;
    if m.as_ref()
        .is_some_and(|m| m.on() && m.started_by as u64 == user.get())
    {
        return Ok(());
    }
    crate::antinuke::forget_saved_role(&app.pool, gid, Some(user), role).await?;
    if let Err(e) = app.http.remove_guild_member_role(gid, user, role).await {
        let e = anyhow::Error::from(e);
        // Gone: the member left, or the role was deleted.
        if !matches!(crate::http_err::code(&e), Some(10007 | 10011 | 10013)) {
            return Err(e);
        }
    }
    mode::role_taken(&app.pool, g, user.get() as i64).await?;
    Ok(())
}

async fn history(app: &App, gid: Id<GuildMarker>, text: &str) {
    brim_core::push::run::history(&app.pool, gid.get() as i64, app.me.get() as i64, text).await;
}

#[cfg(test)]
mod tests {
    use crate::test_support::{ME, T};
    use serde_json::json;
    use twilight_model::guild::audit_log::AuditLogEntry;

    const ROLE: u64 = 118_001;

    /// The mode ends while its starter is quarantined: the release does not give the role back.
    #[tokio::test]
    async fn the_end_takes_the_role_from_the_saved_roles_too() {
        let Some(t) = T::new(819).await else { return };
        t.exec(
            "INSERT INTO quarantines (guild_id, user_id, saved_roles) VALUES ($1, 5, '{118001}')",
        )
        .await;
        let p = json!({"user": "5", "role": ROLE.to_string()});
        super::end_job(&t.app, t.g(0), &p).await.unwrap();
        let left = "SELECT cardinality(saved_roles)::bigint FROM quarantines WHERE guild_id = $1";
        assert_eq!(t.count(left).await, 0);
        t.cleanup().await;
    }

    /// A lock of one channel is no protection of the server: the mode stays on, also when the
    /// lock runs as a job or finishes a cut off one. A lock of the server ends it.
    #[tokio::test]
    async fn only_a_lock_of_the_server_ends_the_mode() {
        use brim_automod::lockdown::LockKind;
        let Some(t) = T::new(704).await else { return };
        let g = t.g(0);
        t.server_config(0, t.owner(), json!({})).await;
        t.exec(
            "INSERT INTO discord_edit (guild_id, started_by, ends_at, state)
             VALUES ($1, 5, now() + interval '30 minutes', 'on')",
        )
        .await;
        let on = "SELECT count(*) FROM discord_edit WHERE guild_id = $1 AND state = 'on'";
        t.set(|m| {
            m.channels.insert(
                g.get(),
                json!([{"id": "5", "type": 0, "name": "a", "guild_id": g.to_string()}]),
            );
            m.overwrites.insert(5, vec![]);
            m.channel_guild.insert(5, g.get());
            m.roles.insert(g.get(), vec![(g.get(), false, 0, 0)]);
            m.members.insert((g.get(), ME), vec![]);
        });
        let by = t.owner().to_string();
        let run = |payload: serde_json::Value| async {
            let id = brim_core::jobs::enqueue(
                &t.app.pool,
                g.get() as i64,
                "lock",
                payload.clone(),
                crate::app::now_secs() + 3600,
            )
            .await
            .unwrap();
            let job = brim_core::jobs::Job {
                id,
                guild_id: g.get() as i64,
                kind: "lock".into(),
                payload,
                attempts: 0,
            };
            crate::scheduler::run_claimed(&t.app, vec![job]).await;
        };
        let locked = crate::lockdown::lock(&t.app, g, LockKind::Channel(5)).await;
        assert!(locked.unwrap(), "the channel is locked");
        assert_eq!(t.count(on).await, 1, "a channel lock");
        run(json!({"kind": "channel", "channel": "5", "by": by})).await;
        assert_eq!(t.count(on).await, 1, "a channel lock as a job");
        run(json!({"finish": LockKind::Channel(5)})).await;
        assert_eq!(t.count(on).await, 1, "the finish of a channel lock");
        run(json!({"kind": "server", "by": by})).await;
        assert_eq!(t.count(on).await, 0, "a server lock");
        t.cleanup().await;
    }

    /// Anti Nuke and Edit in Discord: only the starter's channel makes and edits go uncounted,
    /// each one noted in the mode's list; a delete of the starter and a make of anyone else count.
    #[tokio::test]
    async fn anti_nuke_spares_only_the_starters_makes_and_edits() {
        let Some(t) = T::new(118).await else { return };
        let g = t.g(0);
        // Channel edits are counted only with their card on.
        let an = json!({"enabled": true, "limits": {"ChannelUpdate": {"per_minute": 50, "per_hour": 50}}});
        t.server_config(0, t.owner(), json!({ "antinuke": an }))
            .await;
        t.app.invalidate_guild(g);
        let (starter, other) = (t.base * 10 + 1, t.base * 10 + 2);
        let (permit,): (i64,) = sqlx::query_as(
            "INSERT INTO permits (guild_id, name, rank, perms) VALUES ($1, 'Builders', 1, '{edit_in_discord}') RETURNING id",
        )
        .bind(g.get() as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        for u in [starter, other] {
            sqlx::query(
                "INSERT INTO permit_members (permit_id, guild_id, user_id) VALUES ($1, $2, $3)",
            )
            .bind(permit)
            .bind(g.get() as i64)
            .bind(u as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
        }
        t.set(|m| {
            m.roles.insert(
                g.get(),
                vec![
                    (g.get(), false, 0, 0),
                    (ROLE, false, 0, 1),
                    (ROLE + 1, true, 8, 10),
                ],
            );
            m.members.insert((g.get(), ME), vec![ROLE + 1]);
            m.members.insert((g.get(), starter), vec![ROLE]);
            m.members.insert((g.get(), other), vec![ROLE]);
        });
        sqlx::query(
            "INSERT INTO discord_edit (guild_id, started_by, started_at, ends_at, state) VALUES ($1, $2, now() - interval '1 minute', now() + interval '30 minutes', 'on')",
        )
        .bind(g.get() as i64)
        .bind(starter as i64)
        .execute(&t.app.pool)
        .await
        .unwrap();
        // Audit entries made now (their ids carry the time), after the start.
        let now_id = (crate::app::now_secs() as u64 * 1000 + 1000 - 1_420_070_400_000) << 22;
        let with = |id: u64,
                    action: u8,
                    target: u64,
                    by: u64,
                    changes: serde_json::Value|
         -> AuditLogEntry {
            serde_json::from_value(json!({
                "id": (now_id + id).to_string(), "action_type": action, "guild_id": g.to_string(),
                "target_id": target.to_string(), "user_id": by.to_string(), "reason": null,
                "changes": changes,
            }))
            .unwrap()
        };
        let entry = |id: u64, action: u8, target: u64, by: u64| {
            with(
                id,
                action,
                target,
                by,
                json!([{"key": "name", "new_value": "talk"}, {"key": "type", "new_value": 0}]),
            )
        };
        let counted = |target: u64| {
            let pool = t.app.pool.clone();
            async move {
                sqlx::query_scalar::<_, i32>(
                    "SELECT counted FROM action_log WHERE guild_id = $1 AND target_id = $2 ORDER BY id DESC LIMIT 1",
                )
                .bind(g.get() as i64)
                .bind(target as i64)
                .fetch_optional(&pool)
                .await
                .unwrap()
            }
        };
        let _ = crate::antinuke::on_audit(&t.app, &entry(1, 10, 900_001, starter)).await;
        assert_eq!(
            counted(900_001).await,
            Some(0),
            "the starter's make is saved uncounted"
        );
        let _ = crate::antinuke::on_audit(&t.app, &entry(2, 11, 900_001, starter)).await;
        assert_eq!(
            counted(900_001).await,
            Some(0),
            "the starter's edit is saved uncounted"
        );
        let _ = crate::antinuke::on_audit(&t.app, &entry(3, 12, 900_002, starter)).await;
        assert_eq!(
            counted(900_002).await,
            Some(1),
            "the starter's delete counts"
        );
        let _ = crate::antinuke::on_audit(&t.app, &entry(4, 10, 900_003, other)).await;
        assert_eq!(
            counted(900_003).await,
            Some(1),
            "another member's make counts"
        );
        // A channel the starter did not make: a rename goes through, a topic change does not.
        let rename = json!([{"key": "name", "old_value": "a", "new_value": "b"}]);
        let _ = crate::antinuke::on_audit(&t.app, &with(5, 11, 900_005, starter, rename)).await;
        assert_eq!(
            counted(900_005).await,
            Some(0),
            "a rename of another channel"
        );
        let topic = json!([{"key": "topic", "old_value": "a", "new_value": "b"}]);
        let _ = crate::antinuke::on_audit(&t.app, &with(6, 11, 900_006, starter, topic)).await;
        assert_ne!(
            counted(900_006).await,
            Some(0),
            "a topic change of another channel"
        );
        let touched: Vec<i64> =
            sqlx::query_scalar("SELECT touched FROM discord_edit WHERE guild_id = $1")
                .bind(g.get() as i64)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert_eq!(
            touched,
            vec![900_001, 900_002, 900_005, 900_006],
            "only the starter's channels are listed"
        );
        // The Save's push: the saver with the permit goes through, nobody else below Owner.
        let push = |by: u64, mark: Option<u64>| {
            let mut p = json!({"by": by.to_string(), "also": [], "twofa_at": 0});
            if let Some(m) = mark {
                p["discord_edit"] = json!(m.to_string());
            }
            p
        };
        let app = &t.app;
        let allowed = |p: serde_json::Value| async move {
            crate::channel_push::allowed(app, g, &p).await.unwrap()
        };
        assert!(allowed(push(starter, Some(starter))).await, "the saver");
        assert!(
            !allowed(push(starter, None)).await,
            "a plain push stays Owner only"
        );
        assert!(
            !allowed(push(other, Some(starter))).await,
            "only the named saver"
        );
        let mut joined = push(t.owner(), Some(other));
        joined["also"] = json!([other.to_string()]);
        assert!(allowed(joined).await, "an Owner joined the saver's push");
        t.cleanup().await;
    }
}
