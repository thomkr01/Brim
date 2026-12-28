//! A channel or role that a restore made again has a new id. Every place the config (and the
//! permit roles) named the old id gets the new one, as a config version, so log, catch,
//! ticket, appeal and report channels and the quarantine and main roles keep working.
use anyhow::Result;
use brim_antinuke::Image;
use brim_logging::LogConfig;
use serde_json::Value;
use std::collections::HashMap;
use twilight_model::id::{marker::GuildMarker, Id};

use crate::app::App;

/// Swaps old ids for new ones; only logs a failure, since the restore itself is done.
pub async fn relink(app: &App, gid: Id<GuildMarker>, map: &HashMap<u64, u64>, image: &Image) {
    let map: HashMap<u64, u64> = map
        .iter()
        .filter(|(o, n)| o != n)
        .map(|(o, n)| (*o, *n))
        .collect();
    if map.is_empty() {
        return;
    }
    crate::msgrules::relink(app, gid, &map).await;
    crate::giveaways::relink(app, gid, &map).await;
    crate::tickets::relink(app, gid, &map).await;
    if let Err(e) = crate::feeds::relink(app, gid, &map).await {
        tracing::warn!(?e, %gid, "moving feeds to recreated channels failed");
    }
    if let Err(e) = given_roles(app, gid, &map).await {
        tracing::warn!(?e, %gid, "moving given roles to recreated roles failed");
    }
    match run(app, gid, &map, &channels(&map, image)).await {
        Ok(0) => {}
        Ok(n) => tracing::info!(%gid, n, "config ids moved to recreated objects"),
        Err(e) => tracing::warn!(?e, %gid, "moving config ids to recreated objects failed"),
    }
}

/// Points the config at a channel made again in place of `old`; errors are the caller's.
pub async fn swap_ids(app: &App, gid: Id<GuildMarker>, old: u64, new: u64) -> Result<usize> {
    run(app, gid, &HashMap::from([(old, new)]), &[]).await
}

async fn run(
    app: &App,
    gid: Id<GuildMarker>,
    map: &HashMap<u64, u64>,
    channels: &[u64],
) -> Result<usize> {
    let g = gid.get() as i64;
    let (mut tx, version, mut doc) = crate::settings::locked(app, gid).await?;
    let mut n = swap(&mut doc, map);
    // A deleted log channel already left `logging` when it was deleted (`forget_log_channel`, one
    // bot version per channel): each channel's routes come back from the version just before its
    // own deletion version, never from an older one, so a route staff removed on purpose stays
    // removed (R-h3 7), and a nuke that deleted several log channels gets all of them back.
    // Only channels: a role is never a log route, so it needs no query (R-h3 round 3).
    for old in channels {
        let o = old.to_string();
        let before: Option<Value> = sqlx::query_scalar(
            "SELECT p.config->'logging' FROM guild_config c
             JOIN guild_config p ON p.guild_id = c.guild_id AND p.version = c.version - 1
             WHERE c.guild_id = $1 AND c.changed_by = $3
               AND strpos((p.config->'logging')::text, '\"' || $2 || '\"') > 0
               AND strpos(coalesce((c.config->'logging')::text, ''), '\"' || $2 || '\"') = 0
             ORDER BY c.version DESC LIMIT 1",
        )
        .bind(g)
        .bind(&o)
        .bind(app.me.get() as i64)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(before) = before {
            // Only this channel's routes: the others come from their own deletion versions.
            let one = HashMap::from([(*old, map[old])]);
            n += relink_logs(&mut doc, &before, &one);
        }
    }
    let mut permit_roles = 0;
    for (old, new) in map {
        permit_roles += sqlx::query(
            "UPDATE permit_roles SET role_id = $3, missing_since = NULL WHERE guild_id = $1 AND role_id = $2",
        )
        .bind(g)
        .bind(*old as i64)
        .bind(*new as i64)
        .execute(&mut *tx)
        .await?
        .rows_affected() as usize;
        let levels: Vec<String> = sqlx::query_scalar(
            "UPDATE level_roles SET role_id = $3 WHERE guild_id = $1 AND role_id = $2 RETURNING level",
        )
        .bind(g)
        .bind(*old as i64)
        .bind(*new as i64)
        .fetch_all(&mut *tx)
        .await?;
        permit_roles += levels.len();
        // An older image could make the old Staff role again under another name, unguarded.
        if levels.iter().any(|l| l == brim_core::permits::STAFF) {
            brim_core::permits::was_staff_role(&mut *tx, g, *old as i64).await?;
        }
    }
    n += permit_roles;
    if n == 0 {
        tx.commit().await?;
        return Ok(0);
    }
    if permit_roles > 0 {
        // The members get the new role ids from the sync.
        let now = crate::app::now_secs();
        brim_core::jobs::enqueue_once(&mut *tx, g, "permit_sync", now).await?;
    }
    crate::settings::append(app, tx, gid, version, &mut doc, app.me.get()).await?;
    app.forget_cfg(gid.get());
    Ok(n)
}

/// The roles Brim gives or gives back name the new ids: reaction role menus, the roles of forms,
/// quarantine's saved roles, the roles held for verification, sticky roles and main roles that
/// wait for a timeout to end. A saved id is a quoted string in the JSON rows, so a text swap
/// cannot hit another number. A job's payload holds numbers, so it is rebuilt.
async fn given_roles(app: &App, gid: Id<GuildMarker>, map: &HashMap<u64, u64>) -> Result<()> {
    let g = gid.get() as i64;
    for (old, new) in map {
        let (o, n) = (*old as i64, *new as i64);
        let (os, ns) = (format!("\"{old}\""), format!("\"{new}\""));
        for q in [
            "UPDATE reaction_posts SET menus = replace(menus::text, $2, $3)::jsonb
             WHERE guild_id = $1 AND strpos(menus::text, $2) > 0",
            "UPDATE forms SET body = replace(body::text, $2, $3)::jsonb
             WHERE guild_id = $1 AND strpos(body::text, $2) > 0",
        ] {
            sqlx::query(q)
                .bind(g)
                .bind(&os)
                .bind(&ns)
                .execute(&app.pool)
                .await?;
        }
        // Each move alone: one failed move must not keep the others from running.
        for q in [
            "UPDATE quarantines SET saved_roles = array_replace(saved_roles, $2, $3) WHERE guild_id = $1",
            "UPDATE rr_held_roles SET roles = array_replace(roles, $2, $3) WHERE guild_id = $1",
            "UPDATE member_roles SET roles = array_replace(roles, $2, $3) WHERE guild_id = $1",
            "UPDATE scheduled_jobs SET payload = jsonb_set(payload, '{roles}',
                 to_jsonb(array_replace(ARRAY(SELECT jsonb_array_elements_text(payload->'roles')::bigint), $2, $3)))
             WHERE guild_id = $1 AND kind = 'restore_main_roles'
                 AND payload->'roles' @> to_jsonb($2::bigint)",
            "WITH o AS (DELETE FROM rr_picks WHERE guild_id = $1 AND role_id = $2 RETURNING *)
             INSERT INTO rr_picks SELECT post_id, guild_id, user_id, $3 FROM o ON CONFLICT DO NOTHING",
            "WITH o AS (DELETE FROM rr_given WHERE guild_id = $1 AND role_id = $2 RETURNING *)
             INSERT INTO rr_given SELECT guild_id, $3, user_id FROM o ON CONFLICT DO NOTHING",
            "WITH o AS (DELETE FROM rr_made_roles WHERE guild_id = $1 AND role_id = $2 RETURNING *)
             INSERT INTO rr_made_roles SELECT guild_id, $3 FROM o ON CONFLICT DO NOTHING",
            "WITH o AS (DELETE FROM rr_dropped_roles WHERE guild_id = $1 AND role_id = $2 RETURNING *)
             INSERT INTO rr_dropped_roles SELECT guild_id, $3 FROM o ON CONFLICT DO NOTHING",
        ] {
            let r = sqlx::query(q).bind(g).bind(o).bind(n).execute(&app.pool).await;
            if let Err(e) = r {
                tracing::warn!(?e, %gid, "moving a given role to its recreated role failed");
            }
        }
    }
    Ok(())
}

/// The old ids in `map` that were channels in the image.
fn channels(map: &HashMap<u64, u64>, image: &Image) -> Vec<u64> {
    image
        .channels
        .iter()
        .map(|c| c.id)
        .filter(|c| map.contains_key(c))
        .collect()
}

/// See [`brim_core::layout_file::swap_ids`].
fn swap(v: &mut Value, map: &HashMap<u64, u64>) -> usize {
    brim_core::layout_file::swap_ids(v, map)
}

/// Puts back the log routes `before` sent to a recreated channel, where the slot is still free.
fn relink_logs(doc: &mut Value, before: &Value, map: &HashMap<u64, u64>) -> usize {
    let (Ok(old), Ok(mut now)) = (
        serde_json::from_value::<LogConfig>(before.clone()),
        serde_json::from_value::<LogConfig>(doc["logging"].clone()),
    ) else {
        return 0;
    };
    let new = |c: &Id<_>| map.get(&c.get()).map(|n| Id::new(*n));
    let mut n = 0;
    if let Some(f) = old
        .fallback
        .as_ref()
        .and_then(new)
        .filter(|_| now.fallback.is_none())
    {
        now.fallback = Some(f);
        n += 1;
    }
    if let Some(f) = old
        .config_changes
        .as_ref()
        .and_then(new)
        .filter(|_| now.config_changes.is_none())
    {
        now.config_changes = Some(f);
        n += 1;
    }
    for (k, c) in &old.routes {
        if let Some(c) = new(c).filter(|_| !now.routes.contains_key(k)) {
            now.routes.insert(*k, c);
            n += 1;
        }
    }
    for (k, c) in &old.events {
        if let Some(c) = new(c).filter(|_| !now.events.contains_key(k)) {
            now.events.insert(*k, c);
            n += 1;
        }
    }
    for c in &old.custom {
        if let Some(ch) = new(&c.channel).filter(|ch| !now.custom.iter().any(|x| x.channel == *ch))
        {
            now.custom.push(brim_logging::CustomLog {
                events: c.events.clone(),
                channel: ch,
            });
            n += 1;
        }
    }
    if n > 0 {
        // Merged in, so keys LogConfig does not model survive.
        if let (Some(o), Ok(Value::Object(new))) = (
            doc["logging"].as_object_mut(),
            serde_json::to_value(now.clone()),
        ) {
            o.extend(new);
        } else if let Ok(v) = serde_json::to_value(now) {
            doc["logging"] = v;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// An image whose channels are `ids`.
    fn img(ids: &[u64]) -> Image {
        let ch = |id| brim_antinuke::ChannelImg {
            more: Default::default(),
            id,
            name: "c".into(),
            kind: 0,
            parent: None,
            position: 0,
            topic: None,
            nsfw: false,
            overwrites: vec![],
        };
        Image {
            channels: ids.iter().copied().map(ch).collect(),
            ..Default::default()
        }
    }

    #[test]
    fn every_id_moves_and_forgotten_log_routes_come_back() {
        let (old_ch, new_ch, old_role, new_role) = (
            111_111_111_111_111_111u64,
            222_222_222_222_222_222u64,
            333_333_333_333_333_333u64,
            444_444_444_444_444_444u64,
        );
        let map = HashMap::from([(old_ch, new_ch), (old_role, new_role)]);
        let mut doc = json!({
            "catch": {"channel": old_ch.to_string()},
            "tickets": {"category": old_ch.to_string()},
            "antinuke": {"quarantine_role": old_role.to_string()},
            "lockdown": {"main_roles": [old_role.to_string(), "5"]},
            "whitelist": {"roles": {old_role.to_string(): ["x"]}},
            "misc": {"count": 7},
            "logging": {"fallback": "9", "config_changes": "8"}
        });
        assert_eq!(
            channels(&map, &img(&[old_ch, 5])),
            [old_ch],
            "no log query for a role"
        );
        assert_eq!(swap(&mut doc, &map), 5);
        assert_eq!(doc["catch"]["channel"], json!(new_ch.to_string()));
        assert_eq!(
            doc["lockdown"]["main_roles"],
            json!([new_role.to_string(), "5"])
        );
        assert!(doc["whitelist"]["roles"]
            .get(new_role.to_string())
            .is_some());
        assert_eq!(doc["misc"]["count"], json!(7));
        let before =
            json!({"fallback": "9", "routes": {"anti_nuke": old_ch.to_string(), "panic": "10"}});
        assert_eq!(relink_logs(&mut doc, &before, &map), 1);
        assert_eq!(
            doc["logging"]["routes"]["anti_nuke"],
            json!(new_ch.to_string())
        );
        assert!(
            doc["logging"]["routes"].get("panic").is_none(),
            "only routes to the recreated channel"
        );
        assert_eq!(
            doc["logging"]["config_changes"],
            json!("8"),
            "a set config changes channel stays"
        );
        assert_eq!(
            relink_logs(&mut doc, &before, &map),
            0,
            "a taken slot stays"
        );
        // A forgotten config changes channel comes back like a route.
        let mut doc = json!({"logging": {"fallback": "9"}});
        let before = json!({"config_changes": old_ch.to_string()});
        assert_eq!(relink_logs(&mut doc, &before, &map), 1);
        assert_eq!(doc["logging"]["config_changes"], json!(new_ch.to_string()));
    }

    /// Sticky roles and a waiting main role restore name the role made again.
    #[tokio::test]
    async fn a_relink_moves_sticky_roles_and_waiting_restores() {
        let Some(t) = crate::test_support::T::new(39).await else {
            return;
        };
        let g = t.g(0);
        let (old, new) = (t.base * 100 + 1, t.base * 100 + 2);
        t.server_config(0, t.owner(), json!({})).await;
        t.exec("DELETE FROM member_roles WHERE guild_id = $1").await;
        t.exec("INSERT INTO member_roles (guild_id, user_id, roles, joined_at) VALUES ($1, 5, ARRAY[$1 * 100 + 1, 9], now())")
            .await;
        let job = json!({"user": 5, "roles": [old, 9], "joined_at": 1});
        let at = crate::app::now_secs() + 3600;
        brim_core::jobs::enqueue(&t.app.pool, g.get() as i64, "restore_main_roles", job, at)
            .await
            .unwrap();
        relink(&t.app, g, &HashMap::from([(old, new)]), &img(&[old])).await;
        let kept: Vec<i64> =
            sqlx::query_scalar("SELECT roles FROM member_roles WHERE guild_id = $1")
                .bind(g.get() as i64)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert_eq!(kept, [new as i64, 9]);
        let waiting = t.take("restore_main_roles").await;
        assert_eq!(waiting[0].1["roles"], json!([new, 9]));
        assert_eq!(waiting[0].1["joined_at"], json!(1));
        t.exec("DELETE FROM member_roles WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    #[tokio::test]
    async fn a_relink_is_a_config_version_with_the_permit_roles() {
        let Some(t) = crate::test_support::T::new(203).await else {
            return;
        };
        let g = t.g(0);
        let (old, new) = (t.base * 100 + 1, t.base * 100 + 2);
        t.server_config(
            0,
            t.owner(),
            json!({"logging": {"routes": {"anti_nuke": old.to_string()}}}),
        )
        .await;
        // Version 2 is the bot's forget_log_channel after the channel was deleted.
        sqlx::query("INSERT INTO guild_config (guild_id, version, config, changed_by) VALUES ($1, 2, $2, $3)")
            .bind(g.get() as i64)
            .bind(json!({"logging": {}, "catch": {"channel": old.to_string()}}))
            .bind(t.app.me.get() as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
        let pid: i64 = sqlx::query_scalar(
            "INSERT INTO permits (guild_id, name) VALUES ($1, 'Admins') RETURNING id",
        )
        .bind(g.get() as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO permit_roles (permit_id, guild_id, role_id, missing_since) VALUES ($1, $2, $3, now() - interval '8 days')")
            .bind(pid)
            .bind(g.get() as i64)
            .bind(old as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
        relink(&t.app, g, &HashMap::from([(old, new)]), &img(&[old])).await;
        let (v, c): (i32, Value) = sqlx::query_as(
            "SELECT version, config FROM guild_config WHERE guild_id = $1 ORDER BY version DESC LIMIT 1",
        )
        .bind(g.get() as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        assert_eq!(v, 3);
        assert_eq!(c["catch"]["channel"], json!(new.to_string()));
        assert_eq!(c["logging"]["routes"]["anti_nuke"], json!(new.to_string()));
        let role: i64 = sqlx::query_scalar("SELECT role_id FROM permit_roles WHERE permit_id = $1")
            .bind(pid)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
        assert_eq!(role, new as i64);
        let missing: bool = sqlx::query_scalar(
            "SELECT missing_since IS NOT NULL FROM permit_roles WHERE permit_id = $1",
        )
        .bind(pid)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        assert!(
            !missing,
            "the restored role is not missing: the sweep must not drop it"
        );
        assert_eq!(
            t.take("permit_sync").await.len(),
            1,
            "the members get the new role"
        );
        // R-h3 7: a route staff removed before the deletion stays removed, and with no deletion
        // version by the bot nothing comes back from an old version.
        let routes = |r: Value| json!({"logging": {"routes": r}});
        let o = old.to_string();
        for (i, versions, want) in [
            (
                1,
                vec![
                    (routes(json!({"anti_nuke": o, "panic": o})), None),
                    (routes(json!({"panic": o})), Some(t.owner())),
                    (routes(json!({})), Some(t.app.me.get())),
                ],
                json!({"panic": new.to_string()}),
            ),
            (
                2,
                vec![
                    (routes(json!({"anti_nuke": o})), None),
                    (routes(json!({})), Some(t.owner())),
                ],
                json!({}),
            ),
        ] {
            let gi = t.g(i).get() as i64;
            for (v, (c, by)) in versions.into_iter().enumerate() {
                sqlx::query("INSERT INTO guild_config (guild_id, version, config, changed_by) VALUES ($1, $2, $3, $4)")
                    .bind(gi)
                    .bind(v as i32 + 1)
                    .bind(c)
                    .bind(by.map(|b| b as i64))
                    .execute(&t.app.pool)
                    .await
                    .unwrap();
            }
            relink(&t.app, t.g(i), &HashMap::from([(old, new)]), &img(&[old])).await;
            let c: Value = sqlx::query_scalar(
                "SELECT config FROM guild_config WHERE guild_id = $1 ORDER BY version DESC LIMIT 1",
            )
            .bind(gi)
            .fetch_one(&t.app.pool)
            .await
            .unwrap();
            assert_eq!(c["logging"]["routes"], want, "server {i}");
        }
        // R-h3 round 2, 1: a nuke deleted two log channels, one bot version each; both come back.
        let (o2, n2) = (old + 10, new + 10);
        let gi = t.g(3).get() as i64;
        for (v, (r, by)) in [
            (
                json!({"anti_nuke": old.to_string(), "panic": o2.to_string()}),
                None,
            ),
            (json!({"panic": o2.to_string()}), Some(t.app.me.get())),
            (json!({}), Some(t.app.me.get())),
        ]
        .into_iter()
        .enumerate()
        {
            sqlx::query("INSERT INTO guild_config (guild_id, version, config, changed_by) VALUES ($1, $2, $3, $4)")
                .bind(gi)
                .bind(v as i32 + 1)
                .bind(routes(r))
                .bind(by.map(|b| b as i64))
                .execute(&t.app.pool)
                .await
                .unwrap();
        }
        relink(
            &t.app,
            t.g(3),
            &HashMap::from([(old, new), (o2, n2)]),
            &img(&[old, o2]),
        )
        .await;
        let c: Value = sqlx::query_scalar(
            "SELECT config FROM guild_config WHERE guild_id = $1 ORDER BY version DESC LIMIT 1",
        )
        .bind(gi)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        assert_eq!(
            c["logging"]["routes"],
            json!({"anti_nuke": new.to_string(), "panic": n2.to_string()})
        );
        t.cleanup().await;
    }
}
