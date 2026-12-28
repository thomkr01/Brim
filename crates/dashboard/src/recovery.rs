//! Backups and panic mode from the dashboard. Reads go to Postgres or Discord directly; anything
//! that changes the server is queued as a job for the bot, which owns the restore code.
use crate::{
    access::Level,
    api::{log_by, require, Res},
    auth::Sess,
    store, ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use brim_antinuke::Image;
use brim_core::{jobs, sections::BackupsCfg};
use brim_logging::perm_names;
use serde_json::{json, Value};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/guilds/{guild}/backups", get(list).post(create))
        .route("/api/guilds/{guild}/backups/{id}", get(detail))
        .route("/api/guilds/{guild}/backups/{id}/preview", get(preview))
        .route("/api/guilds/{guild}/backups/{id}/load", post(load))
        .route("/api/guilds/{guild}/backups/{id}/delete", post(delete))
        .route("/api/guilds/{guild}/panic", get(panic_status))
        .route("/api/guilds/{guild}/panic/start", post(panic_start))
        .route("/api/guilds/{guild}/panic/end", post(panic_end))
}

async fn list(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    let level = require(&st, &s, guild, Level::Viewer, false).await?;
    // Viewers do not see who on the staff made a backup.
    let hide = level <= Level::Viewer;
    let rows: Vec<(i64, i64, i32, i32, String, Option<i64>)> = sqlx::query_as(
        "SELECT id, EXTRACT(EPOCH FROM created_at)::BIGINT, jsonb_array_length(image->'roles')::INT, \
         jsonb_array_length(image->'channels')::INT, code, created_by FROM backups \
         WHERE guild_id = $1 ORDER BY created_at DESC, id DESC",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    Ok(Json(Value::Array(
        rows.into_iter()
            .map(|(id, at, roles, channels, code, by)| json!({"id": id, "at": at, "roles": roles, "channels": channels, "code": code, "by": by.filter(|_| !hide)}))
            .collect(),
    )))
}

async fn queue(st: &AppState, guild: i64, kind: &str, payload: Value) -> Result<(), ApiError> {
    jobs::enqueue(&st.db, guild, kind, payload, chrono::Utc::now().timestamp()).await?;
    Ok(())
}

async fn announce(st: &AppState, s: &Sess, guild: i64, what: &str) -> Result<(), ApiError> {
    let (_, config) = store::current(&st.db, guild).await?;
    log_by(st, s, guild, &config, None, what).await;
    Ok(())
}

/// The newest backup is anti-nuke's restore source, so taking one has the delete bar minus 2FA (owner decision 11-16).
async fn create(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Owner, false).await?;
    take(&st, &s, guild).await?;
    Ok(Json(json!({"queued": true})))
}

/// Queues a backup now: the Backups page and the Overview Fix "Take one". The caller checks the level.
pub(crate) async fn take(st: &AppState, s: &Sess, guild: i64) -> Result<(), ApiError> {
    if busy(&st.db, guild).await? {
        return Err(ApiError::BadRequest(
            "The server is locked or in panic mode, so a backup now would save that state. End it first."
                .into(),
        ));
    }
    if channel_lock(&st.db, guild).await? {
        return Err(ApiError::BadRequest(
            "A channel is locked, so a backup now would save that state. Unlock it first.".into(),
        ));
    }
    let (_, config) = store::current(&st.db, guild).await?;
    let on = config
        .get("backups")
        .cloned()
        .and_then(|v| serde_json::from_value::<BackupsCfg>(v).ok())
        .unwrap_or_default()
        .enabled;
    if !on {
        return Err(ApiError::BadRequest(
            "Backups are turned off. Turn on Backups status under Settings first.".into(),
        ));
    }
    queue(st, guild, "backup_create", json!({"by": s.user_id})).await?;
    announce(st, s, guild, "took a backup").await?;
    Ok(())
}

async fn owned_image(st: &AppState, guild: i64, id: i64) -> Result<Image, ApiError> {
    let row: Option<(sqlx::types::Json<Image>,)> =
        sqlx::query_as("SELECT image FROM backups WHERE guild_id = $1 AND id = $2")
            .bind(guild)
            .bind(id)
            .fetch_optional(&st.db)
            .await?;
    row.map(|(i,)| i.0).ok_or(ApiError::NotFound)
}

/// What a backup holds, for the detail view: server settings, roles, the channel tree, webhooks.
async fn detail(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    require(&st, &s, guild, Level::Viewer, false).await?;
    let img = owned_image(&st, guild, id).await?;
    let name = |id: Option<u64>| {
        img.channels
            .iter()
            .find(|c| Some(c.id) == id)
            .map(|c| c.name.clone())
    };
    // Discord's order: voice and stage channels after the text ones, then by position. The UI
    // groups them under their category by `parent_id` (names can repeat).
    let mut channels = img.channels.clone();
    channels.sort_by_key(|c| (matches!(c.kind, 2 | 13), c.position, c.id));
    let mut roles = img.roles.clone();
    roles.sort_by_key(|r| (std::cmp::Reverse(r.position), r.id));
    Ok(Json(json!({
        "name": img.name,
        "settings": img.settings,
        "roles": roles.iter().map(|r| json!({"name": r.name, "color": r.color, "permissions": r.permissions.to_string(), "perm_names": perm_names(r.permissions)})).collect::<Vec<_>>(),
        "channels": channels.iter().map(|c| json!({"id": c.id.to_string(), "name": c.name, "kind": c.kind, "parent_id": c.parent.map(|p| p.to_string()), "overwrites": c.overwrites.iter().map(|o| json!({
            "target": if o.is_role { img.roles.iter().find(|r| r.id == o.target).map_or_else(|| format!("role {}", o.target), |r| format!("@{}", r.name.trim_start_matches('@'))) } else { format!("member {}", o.target) },
            "allow": perm_names(o.allow),
            "deny": perm_names(o.deny),
        })).collect::<Vec<_>>()})).collect::<Vec<_>>(),
        "webhooks": img.webhooks.iter().flatten().map(|w| json!({"name": w.name, "channel": name(Some(w.channel))})).collect::<Vec<_>>(),
    })))
}

pub(crate) use brim_core::push::live::{busy, live_image, no_backup_now};

/// Whether Brim has a lock on any one channel. [`busy`] does not count it, but the bot takes and
/// loads no backup meanwhile.
pub(crate) async fn channel_lock(db: &sqlx::PgPool, guild: i64) -> sqlx::Result<bool> {
    Ok(!brim_core::protect::locked_channels(db, guild)
        .await?
        .is_empty())
}

/// What a load would change: the same core reading as the bot's `backups load` preview, with the
/// message part named (a load replaces the Message Builder's work since the backup).
async fn preview(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    require(&st, &s, guild, Level::Editor, false).await?;
    // Each preview reads the roles and channels from Discord, on the bot's shared limit.
    if !brim_core::ratelimit::take(&st.rate, &format!("preview:{guild}"), 5.0, 0.2) {
        return Err(ApiError::TooMany(
            "Too many previews. Wait a few seconds and try again.".into(),
        ));
    }
    let row: Option<(
        sqlx::types::Json<Image>,
        chrono::DateTime<chrono::Utc>,
        Option<Value>,
    )> = sqlx::query_as(
        "SELECT image, created_at, messages FROM backups WHERE guild_id = $1 AND id = $2",
    )
    .bind(guild)
    .bind(id)
    .fetch_optional(&st.db)
    .await?;
    let (image, at, messages) = row.ok_or(ApiError::NotFound)?;
    let (_, config) = store::current(&st.db, guild).await?;
    let (roles, channels) = (
        st.discord.known(&format!("/guilds/{guild}/roles")).await?,
        st.discord
            .known(&format!("/guilds/{guild}/channels"))
            .await?,
    );
    let live = live_image(guild, &roles, &channels);
    let p = brim_core::backups::preview(
        &st.db,
        guild,
        (image.0, at, messages.as_ref()),
        &live,
        &config,
    )
    .await?;
    Ok(Json(
        json!({"lines": p.lines, "messages": p.messages_line()}),
    ))
}

async fn load(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    // Owner level as `t!backups load`; the bot refuses it again during a lock or panic.
    require(&st, &s, guild, Level::Owner, true).await?;
    owned_image(&st, guild, id).await?;
    if busy(&st.db, guild).await? {
        return Err(ApiError::BadRequest(
            "The server is locked or in panic mode. End it before loading a backup.".into(),
        ));
    }
    if channel_lock(&st.db, guild).await? {
        return Err(ApiError::BadRequest(
            "A channel is locked. Unlock it before loading a backup.".into(),
        ));
    }
    queue(
        &st,
        guild,
        "backup_load",
        json!({"id": id, "by": s.user_id}),
    )
    .await?;
    announce(&st, &s, guild, &format!("loaded backup #{id}")).await?;
    Ok(Json(json!({"queued": true})))
}

/// How a log names the backup a dashboard fix or push took first ([`no_backup_now`] skips it).
pub(crate) fn backup_named(b: Option<i64>) -> String {
    b.map_or(
        "no backup (the server is locked, in panic mode or under attack)".into(),
        |b| format!("backup #{b}"),
    )
}

/// Ten deletes clear anti-nuke's restore source, so the bar of `t!backups clear` (S-h3 2).
async fn delete(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    require(&st, &s, guild, Level::Owner, true).await?;
    if busy(&st.db, guild).await? {
        return Err(ApiError::BadRequest(
            "The server is locked or in panic mode. End it before deleting a backup.".into(),
        ));
    }
    let done = sqlx::query("DELETE FROM backups WHERE guild_id = $1 AND id = $2")
        .bind(guild)
        .bind(id)
        .execute(&st.db)
        .await?;
    if done.rows_affected() == 0 {
        return Err(ApiError::NotFound);
    }
    announce(&st, &s, guild, &format!("deleted backup #{id}")).await?;
    Ok(Json(json!({"deleted": true})))
}

async fn panic_status(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Viewer, false).await?;
    let ends: Option<i64> = sqlx::query_scalar(
        "SELECT EXTRACT(EPOCH FROM run_at)::BIGINT FROM scheduled_jobs WHERE guild_id = $1 AND kind = 'panic_end'",
    )
    .bind(guild)
    .fetch_optional(&st.db)
    .await?;
    Ok(Json(json!({"active": ends.is_some(), "ends_at": ends})))
}

async fn panic_start(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Admin, true).await?;
    // Who started it: the bot loads a backup during it only for an Owner level (as `load`).
    queue(&st, guild, "panic_start", json!({"by": s.user_id})).await?;
    announce(&st, &s, guild, "started panic mode").await?;
    Ok(Json(json!({"queued": true})))
}

/// Moves the pending `panic_end` job to now, so the bot ends panic mode with the unlock settings it stored.
async fn panic_end(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    // While an anti-nuke case is open only the Owner and Extra Owners end it early; a Trusted Admin
    // otherwise (owner decision 2026-12-09). The bot checks it again when it runs.
    let level = require(&st, &s, guild, Level::Admin, true).await?;
    if level < Level::Owner && brim_core::protect::nuke_case_open(&st.db, guild).await? {
        return Err(ApiError::Forbidden(
            "an anti-nuke incident is open: only the Owner and Extra Owners can end panic mode early now",
        ));
    }
    // Who ended it goes into the panic log: a Trusted Admin may end it, not change it. The bot
    // puts the timed end back if the asker lost the level by then.
    if !jobs::end_panic_now(&st.db, guild, s.user_id as u64).await? {
        return Err(ApiError::BadRequest("panic mode is not running".into()));
    }
    announce(&st, &s, guild, "ended panic mode").await?;
    Ok(Json(json!({"queued": true})))
}

#[cfg(test)]
mod tests {
    use super::*;
    use brim_antinuke::OverwriteImg;

    /// The bot refuses a backup and a load while one channel is locked, so the page does too.
    #[tokio::test]
    async fn a_locked_channel_stops_a_backup_and_a_load() {
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(9_896_500_000).await else {
            return;
        };
        let id: i64 = sqlx::query_scalar(r#"insert into backups (guild_id, image, code) values ($1, '{"guild": 0, "name": "x", "roles": [], "channels": []}', 'lock1') returning id"#)
            .bind(g).fetch_one(&st.db).await.unwrap();
        sqlx::query("insert into lock_snapshots (guild_id, kind, snapshot, state) values ($1, 'c', '{\"kind\": {\"Channel\": 5}}', 'locked')")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        for said in [
            format!("{:?}", take(&st, &s, g).await),
            format!(
                "{:?}",
                load(State(st.clone()), s.clone(), Path((g, id))).await
            ),
        ] {
            assert!(said.contains("A channel is locked"), "{said}");
        }
        for sql in [
            "delete from lock_snapshots where guild_id = $1",
            "delete from backups where guild_id = $1",
        ] {
            sqlx::query(sql).bind(g).execute(&st.db).await.unwrap();
        }
    }

    /// S-h3 2: a dashboard delete has the bar of a clear: Owner, 2FA, and no lock or panic.
    #[tokio::test]
    async fn deleting_a_backup_needs_the_owner_and_no_panic() {
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(9_896_000_000).await else {
            return;
        };
        let run = |sql: &'static str| sqlx::query(sql).bind(g).execute(&st.db);
        for sql in [
            "delete from backups where guild_id = $1",
            "delete from trusted_admins where guild_id = $1",
            "delete from scheduled_jobs where guild_id = $1",
        ] {
            run(sql).await.unwrap();
        }
        let id: i64 = sqlx::query_scalar(r#"insert into backups (guild_id, image, code) values ($1, '{"guild": 0, "name": "x", "roles": [], "channels": []}', 'h3del') returning id"#)
            .bind(g).fetch_one(&st.db).await.unwrap();
        run("insert into trusted_admins (guild_id, user_id) values ($1, 8)")
            .await
            .unwrap();
        st.discord.memo.lock().unwrap().insert(
            format!("/guilds/{g}/members/8"),
            (std::time::Instant::now(), Some(json!({"roles": []}))),
        );
        let del = |s: Sess| delete(State(st.clone()), s, Path((g, id)));
        let ta = Sess {
            user_id: 8,
            ..s.clone()
        };
        assert!(matches!(del(ta).await, Err(ApiError::Forbidden(_))));
        run("insert into scheduled_jobs (guild_id, kind, payload, run_at) values ($1, 'panic_end', '{}', now() + interval '1 hour')").await.unwrap();
        assert!(matches!(del(s.clone()).await, Err(ApiError::BadRequest(_))));
        run("delete from scheduled_jobs where guild_id = $1")
            .await
            .unwrap();
        assert!(del(s.clone()).await.is_ok());
        for sql in [
            "delete from backups where guild_id = $1",
            "delete from trusted_admins where guild_id = $1",
        ] {
            run(sql).await.unwrap();
        }
    }

    #[test]
    fn live_image_reads_discord_json() {
        let roles = json!([{"id": "5", "name": "Mod", "color": 255, "permissions": "8", "position": 2,
            "hoist": true, "mentionable": false, "managed": false}]);
        let channels = json!([{"id": "9", "name": "chat", "type": 0, "parent_id": "4", "position": 1,
            "topic": null, "nsfw": true,
            "permission_overwrites": [{"id": "5", "type": 0, "allow": "2048", "deny": "0"},
                                       {"id": "6", "type": 1, "allow": "0", "deny": "1024"}]}]);
        let img = live_image(1, &roles, &channels);
        assert_eq!(
            (
                img.roles[0].id,
                img.roles[0].permissions,
                img.roles[0].color
            ),
            (5, 8, 255)
        );
        let c = &img.channels[0];
        assert_eq!((c.id, c.parent, c.kind, c.nsfw), (9, Some(4), 0, true));
        assert_eq!(
            c.overwrites,
            vec![
                OverwriteImg {
                    target: 5,
                    is_role: true,
                    allow: 2048,
                    deny: 0
                },
                OverwriteImg {
                    target: 6,
                    is_role: false,
                    allow: 0,
                    deny: 1024
                },
            ]
        );
    }
}
