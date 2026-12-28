//! Server backups (spec 4.3): snapshot roles and channels into Postgres, and restore by syncing
//! the live server to an image. Restore uses its own HTTP client (own rate-limit bucket) so a
//! flood of normal traffic can't slow it down during a nuke.
use anyhow::Result;
use brim_antinuke::{
    map_overwrites, more_body, plan, Action, Change, ChannelImg, Image, OverwriteImg, Plan,
    RoleImg, Settings, WebhookImg, CATEGORY, DANGEROUS_PERMS,
};
use serde_json::json;
use sqlx::types::chrono::{DateTime, Utc};
use sqlx::types::Json;
use std::collections::{HashMap, HashSet};
use std::time::Duration;
use twilight_http::Client;
use twilight_model::{
    channel::{
        permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
        Channel,
    },
    guild::{
        DefaultMessageNotificationLevel, ExplicitContentFilter, Permissions, Role,
        VerificationLevel,
    },
    id::{
        marker::{GuildMarker, UserMarker},
        Id,
    },
};

use crate::app::App;
use brim_core::{backups::Former, sections::BackupsCfg};
use brim_logging::embed::{NO, YES};

/// How often the auto-backup loop looks at each guild; the guild's own interval decides.
const TICK: Duration = Duration::from_secs(600);

// Role::color is deprecated upstream in favour of `colors`, but create/update_role still take it.
#[allow(deprecated)]
pub fn role_img(r: Role) -> RoleImg {
    let more = serde_json::to_value(&r)
        .map(|v| brim_antinuke::more_of(&v, brim_antinuke::ROLE_MORE))
        .unwrap_or_default();
    RoleImg {
        more,
        id: r.id.get(),
        name: r.name,
        color: r.color,
        permissions: r.permissions.bits(),
        position: r.position,
        hoist: r.hoist,
        mentionable: r.mentionable,
        managed: r.managed,
        bot: r.tags.as_ref().is_some_and(|t| t.bot_id.is_some()),
    }
}

/// Sets the saved parts of a role or channel that the builder calls do not take (voice, slowmode,
/// forum and thread settings, role emoji and gradient). Nothing is sent when none was saved.
async fn set_more(
    http: &Client,
    path: String,
    saved: &brim_antinuke::More,
    live: Option<&brim_antinuke::More>,
    keys: &[&str],
) -> Result<()> {
    if saved.is_empty() {
        return Ok(());
    }
    let body = more_body(saved, live, keys);
    let req =
        twilight_http::request::RequestBuilder::raw(twilight_http::request::Method::Patch, path)
            .json(&body)
            .build()?;
    http.request::<()>(req).await?;
    Ok(())
}

pub fn channel_img(c: Channel) -> ChannelImg {
    let more = serde_json::to_value(&c)
        .map(|v| brim_antinuke::more_of(&v, brim_antinuke::CHANNEL_MORE))
        .unwrap_or_default();
    ChannelImg {
        more,
        id: c.id.get(),
        name: c.name.unwrap_or_default(),
        kind: u8::from(c.kind),
        parent: c.parent_id.map(|p| p.get()),
        position: c.position.map_or(0, i64::from),
        topic: c.topic,
        nsfw: c.nsfw.unwrap_or(false),
        overwrites: c
            .permission_overwrites
            .unwrap_or_default()
            .into_iter()
            .map(|o| OverwriteImg {
                target: o.id.get(),
                is_role: o.kind == PermissionOverwriteType::Role,
                allow: o.allow.bits(),
                deny: o.deny.bits(),
            })
            .collect(),
    }
}

pub async fn snapshot(http: &Client, gid: Id<GuildMarker>) -> Result<Image> {
    let g = http.guild(gid).await?.model().await?;
    let roles = crate::hierarchy::ranked(gid, http.roles(gid).await?.models().await?);
    let channels = http.guild_channels(gid).await?.models().await?;
    // Needs Manage Webhooks; without it the image has none and restores leave webhooks alone.
    let webhooks = match http.guild_webhooks(gid).await {
        Ok(r) => Some(
            r.models()
                .await?
                .into_iter()
                // twilight 0.18: channel_id is nullable; a webhook without a channel can't be restored.
                .filter_map(|w| {
                    Some(WebhookImg {
                        id: w.id.get(),
                        name: w.name.unwrap_or_default(),
                        channel: w.channel_id?.get(),
                    })
                })
                .collect(),
        ),
        Err(e) => {
            tracing::warn!(?e, "backup: listing webhooks failed");
            None
        }
    };
    let more = serde_json::to_value(&g)
        .map(|v| brim_antinuke::more_of(&v, brim_antinuke::SETTINGS_MORE))
        .unwrap_or_default();
    Ok(Image {
        guild: gid.get(),
        webhooks,
        settings: Some(Settings {
            name: g.name.clone(),
            verification: u8::from(g.verification_level),
            notifications: u8::from(g.default_message_notifications),
            content_filter: u8::from(g.explicit_content_filter),
            afk_channel: g.afk_channel_id.map(|c| c.get()),
            afk_timeout: g.afk_timeout.get().into(),
            system_channel: g.system_channel_id.map(|c| c.get()),
            locale: g.preferred_locale,
            icon: g.icon.map(|h| h.to_string()),
            more,
        }),
        name: g.name,
        roles: roles.into_iter().map(role_img).collect(),
        channels: channels.into_iter().map(channel_img).collect(),
    })
}

/// Adds a role or channel made by a whitelisted member to the latest backup, so deleting it before
/// the next backup can't make it unrecoverable. Attackers' creations are never added, or a
/// restore would keep them. Does nothing without a backup.
/// A creator who is not immune (Owner, Extra Owner, Trusted Admin) gets no dangerous permission
/// into the backup: the grant guard undoes them on Discord (S22), and a restore must not give
/// them back.
pub async fn track_created(
    app: &App,
    gid: Id<GuildMarker>,
    action: Action,
    id: u64,
    actor: Id<UserMarker>,
) -> Result<()> {
    let any: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM backups WHERE guild_id = $1)")
        .bind(gid.get() as i64)
        .fetch_one(&app.pool)
        .await?;
    if !any {
        return Ok(());
    }
    // All reads come before the row lock: a burst of waiters holds the whole pool, and a read
    // under the lock then gets no connection.
    // Unread counts as not immune: nothing dangerous goes in on a doubt.
    let mask = match app.is_immune(gid, actor).await {
        Ok(true) => 0,
        _ => DANGEROUS_PERMS,
    };
    let (role, channel) = if action == Action::RoleCreate {
        let roles = crate::hierarchy::ranked(gid, app.http.roles(gid).await?.models().await?);
        let Some(r) = roles.into_iter().find(|r| r.id.get() == id) else {
            return Ok(());
        };
        let mut r = role_img(r);
        r.permissions &= !mask;
        (Some(r), None)
    } else {
        let mut c = channel_img(app.http.channel(Id::new(id)).await?.model().await?);
        for o in &mut c.overwrites {
            o.allow &= !mask;
        }
        (None, Some(c))
    };
    let mut tx = app.pool.begin().await?;
    let row: Option<(i64, Json<Image>)> = sqlx::query_as(
        "SELECT id, image FROM backups WHERE guild_id = $1 ORDER BY created_at DESC, id DESC LIMIT 1 FOR UPDATE",
    )
    .bind(gid.get() as i64)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((row_id, Json(mut image))) = row else {
        return Ok(());
    };
    if let Some(r) = role.filter(|r| !image.roles.iter().any(|x| x.id == r.id)) {
        image.roles.push(r);
    } else if let Some(c) = channel.filter(|c| !image.channels.iter().any(|x| x.id == c.id)) {
        image.channels.push(c);
    } else {
        return Ok(());
    }
    sqlx::query("UPDATE backups SET image = $1 WHERE id = $2")
        .bind(Json(&image))
        .bind(row_id)
        .execute(&mut *tx)
        .await?;
    Ok(tx.commit().await?)
}

/// Takes a backup (`by` is None for automatic ones) and returns its 6-char code. Only automatic ones
/// rotate out the oldest past Max Images: a person taking backups never deletes one (that is the delete bar).
pub async fn save(app: &App, gid: Id<GuildMarker>, by: Option<u64>) -> Result<String> {
    save_with(app, gid, by, false).await
}

/// [`save`]; `never_set` also saves when the server never set Backups at all (a new server that
/// loads a layout file still gets its undo). A server that turned Backups off gets none.
pub(crate) async fn save_with(
    app: &App,
    gid: Id<GuildMarker>,
    by: Option<u64>,
    never_set: bool,
) -> Result<String> {
    let cfg = app.cfg(gid.get()).await?.backups.clone();
    let unset = never_set && config_now(app, gid).await?.get("backups").is_none();
    if !cfg.enabled && !unset {
        anyhow::bail!("Backups are turned off for this server. Turn on Backups status on the dashboard first.");
    }
    // Read before and after: one can start or go off during the snapshot.
    let mut slowed = brim_core::push::live::slowed(&app.pool, gid.get() as i64).await?;
    let mut image = snapshot(&app.http, gid).await?;
    slowed.extend(brim_core::push::live::slowed(&app.pool, gid.get() as i64).await?);
    brim_core::push::live::own_slowmode(&mut image, &slowed);
    // An open temporary voice channel goes by itself; a restore must not bring it back.
    let temp: Vec<i64> = brim_core::temp_voice::of_guild(&app.pool, gid.get() as i64)
        .await?
        .iter()
        .map(|r| r.channel_id)
        .collect();
    image.channels.retain(|c| !temp.contains(&(c.id as i64)));
    // After the snapshot (seconds of reads), so it also holds for the dashboard's job and the automatic
    // loop: a lock, panic or nuke may have started since the backup was asked for.
    if !crate::protecting::backup_ok(app, gid).await? || locked_or_panic(app, gid).await? {
        anyhow::bail!("The server is locked, in panic mode or under a nuke, so a backup now would save that state. End it first.");
    }
    // The CDN deletes the icon once it changes, so the restore needs Brim's copy.
    if let Some(h) = image.settings.as_ref().and_then(|s| s.icon.as_deref()) {
        if let Err(e) =
            brim_automod::discord_api::save_icon(&app.pool, app.api.client(), gid.get(), h).await
        {
            tracing::warn!(?e, "backup: saving the server icon failed");
        }
    }
    let messages = crate::msgbackup::copy(app, gid).await?;
    let (code,): (String,) = sqlx::query_as(
        "INSERT INTO backups (guild_id, image, created_by, messages) VALUES ($1, $2, $3, $4) RETURNING code",
    )
    .bind(gid.get() as i64)
    .bind(Json(&image))
    .bind(by.map(|u| u as i64))
    .bind(&messages)
    .fetch_one(&app.pool)
    .await?;
    if by.is_some() {
        return Ok(code);
    }
    sqlx::query(
        "DELETE FROM backups WHERE guild_id = $1 AND id NOT IN \
         (SELECT id FROM backups WHERE guild_id = $1 ORDER BY created_at DESC, id DESC LIMIT $2)",
    )
    .bind(gid.get() as i64)
    .bind(cfg.max_images.max(1))
    .execute(&app.pool)
    .await?;
    Ok(code)
}

/// The newest backup image, without former Staff roles' access ([`Former`]).
pub async fn latest(app: &App, gid: Id<GuildMarker>) -> Result<Option<Image>> {
    let row: Option<(Json<Image>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT image, created_at FROM backups WHERE guild_id = $1 ORDER BY created_at DESC, id DESC LIMIT 1",
    )
    .bind(gid.get() as i64)
    .fetch_optional(&app.pool)
    .await?;
    let Some((Json(i), at)) = row else {
        return Ok(None);
    };
    Ok(Some(
        Former::of(&app.pool, gid.get() as i64).await?.image(i, at),
    ))
}

/// The server's newest saved config, as stored (the restore keep list reads its ids).
async fn config_now(app: &App, gid: Id<GuildMarker>) -> Result<serde_json::Value> {
    let cfg: Option<(serde_json::Value,)> = sqlx::query_as(
        "SELECT config FROM guild_config WHERE guild_id = $1 ORDER BY version DESC LIMIT 1",
    )
    .bind(gid.get() as i64)
    .fetch_optional(&app.pool)
    .await?;
    Ok(cfg.map(|c| c.0).unwrap_or_default())
}

/// Live ids a restore must never delete (`sections::restore_keep`, N2).
pub(crate) async fn keep_set(app: &App, gid: Id<GuildMarker>) -> Result<HashSet<u64>> {
    let cfg = config_now(app, gid).await?;
    Ok(brim_core::sections::restore_keep(&app.pool, gid.get() as i64, &cfg).await?)
}

/// Panic-mode restore: sync to the latest image and keep the server lock. `None` means there is
/// no backup yet.
pub async fn restore_latest(app: &App, gid: Id<GuildMarker>) -> Result<Option<Summary>> {
    let Some(image) = latest(app, gid).await? else {
        return Ok(None);
    };
    let keep = keep_set(app, gid).await?;
    let filters = app.cfg(gid.get()).await?.backups.clone();
    Ok(Some(
        restore(app, gid, &image, &keep, Some(&filters)).await?,
    ))
}

/// The 10 latest backups as `(code, created_at unix secs, roles, channels, author)`, newest first.
pub async fn list(
    app: &App,
    gid: Id<GuildMarker>,
) -> Result<Vec<(String, i64, i32, i32, Option<i64>)>> {
    Ok(sqlx::query_as(
        "SELECT code, EXTRACT(EPOCH FROM created_at)::BIGINT, jsonb_array_length(image->'roles')::INT, \
         jsonb_array_length(image->'channels')::INT, created_by FROM backups \
         WHERE guild_id = $1 ORDER BY created_at DESC, id DESC LIMIT 10",
    )
    .bind(gid.get() as i64)
    .fetch_all(&app.pool)
    .await?)
}

/// `t!backups ID`: who took the backup, when, and what it holds.
pub async fn info(app: &App, gid: Id<GuildMarker>, id: &str) -> Result<String> {
    let id = id.trim_start_matches('#').to_lowercase();
    type Row = (
        String,
        i64,
        Option<i64>,
        Json<Image>,
        Option<serde_json::Value>,
    );
    let row: Option<Row> =
        sqlx::query_as(
            "SELECT code, EXTRACT(EPOCH FROM created_at)::BIGINT, created_by, image, messages FROM backups \
             WHERE guild_id = $1 AND (code = $2 OR id::text = $2)",
        )
        .bind(gid.get() as i64)
        .bind(&id)
        .fetch_optional(&app.pool)
        .await?;
    let Some((code, at, by, Json(img), messages)) = row else {
        return Ok(format!("No backup `{id}`"));
    };
    Ok(info_text(&code, at, by, &img, messages.as_ref()))
}

fn info_text(
    code: &str,
    at: i64,
    by: Option<i64>,
    img: &Image,
    messages: Option<&serde_json::Value>,
) -> String {
    let by = by.map_or("Brim".into(), brim_core::people::person);
    let cats = img.channels.iter().filter(|c| c.kind == CATEGORY).count();
    let mark = |b: bool| if b { YES } else { NO };
    let saved = messages.map_or(String::new(), |m| {
        format!(" · Custom messages: {}", brim_core::backups::messages(m))
    });
    format!(
        "**Backup `{code}`**\nTaken by {by} <t:{at}:R>\nRoles: {} · Channels: {} · Categories: {cats} · Webhooks: {} · Server settings: {}",
        img.roles.len(),
        img.channels.len() - cats,
        img.webhooks.as_ref().map_or(0, Vec::len),
        mark(img.settings.is_some()),
    ) + saved.as_str()
}

/// Deletes the backup with this code (or numeric dashboard id); `None` deletes all of them.
pub async fn delete(app: &App, gid: Id<GuildMarker>, key: Option<&str>) -> Result<bool> {
    let r = sqlx::query(
        "DELETE FROM backups WHERE guild_id = $1 AND ($2::text IS NULL OR code = $2 OR id::text = $2)",
    )
    .bind(gid.get() as i64)
    .bind(key.map(|k| k.trim_start_matches('#').to_lowercase()))
        .execute(&app.pool)
        .await?;
    Ok(r.rows_affected() > 0)
}

/// `/backups load`: without `confirm` only describes what would change; with it, syncs the server
/// to the backup with this code (or numeric dashboard id).
/// `backups load confirm:true`: the same `backup_load` job as the dashboard's Load, so Push,
/// Tickets, Voice and the dashboard see it (`brim_core::protect`) and two loads never run at once.
pub async fn queue_load(app: &App, gid: Id<GuildMarker>, id: &str, by: u64) -> Result<String> {
    let id = id.trim_start_matches('#').to_lowercase();
    let guild = gid.get() as i64;
    let row: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM backups WHERE guild_id = $1 AND (code = $2 OR id::text = $2)",
    )
    .bind(guild)
    .bind(&id)
    .fetch_optional(&app.pool)
    .await?;
    let Some(n) = row else {
        return Ok(format!("No backup #{id}"));
    };
    if brim_core::push::live::busy(&app.pool, guild).await? || locked_or_panic(app, gid).await? {
        return Ok(
            "Cannot load a backup while the server is locked, in panic mode, or while a nuke revert or another load runs. Try again when it ends."
                .into(),
        );
    }
    brim_core::jobs::enqueue(
        &app.pool,
        guild,
        "backup_load",
        serde_json::json!({"id": n, "by": by}),
        crate::app::now_secs(),
    )
    .await?;
    Ok(format!(
        "Loading backup #{id}. The server log says when it is done."
    ))
}

pub async fn load(
    app: &App,
    gid: Id<GuildMarker>,
    id: &str,
    confirm: bool,
    by: u64,
) -> Result<String> {
    let id = id.trim_start_matches('#').to_lowercase();
    let row: Option<(Json<Image>, Option<serde_json::Value>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT image, messages, created_at FROM backups WHERE guild_id = $1 AND (code = $2 OR id::text = $2)",
    )
    .bind(gid.get() as i64)
    .bind(&id)
    .fetch_optional(&app.pool)
    .await?;
    let Some((Json(image), messages, at)) = row else {
        return Ok(format!("No backup #{id}"));
    };
    if !confirm {
        let live = snapshot(&app.http, gid).await?;
        let config = config_now(app, gid).await?;
        let g = gid.get() as i64;
        let p = brim_core::backups::preview(
            &app.pool,
            g,
            (image, at, messages.as_ref()),
            &live,
            &config,
        )
        .await?;
        return Ok(preview_text(&id, &p));
    }
    let image = Former::of(&app.pool, gid.get() as i64)
        .await?
        .image(image, at);
    let keep = keep_set(app, gid).await?;
    // A restore during a lock or panic would undo the locked permissions.
    if locked_or_panic(app, gid).await? {
        return Ok(
            "Cannot load a backup while the server is locked or in panic mode. End it first."
                .into(),
        );
    }
    // Before the restore, so its channel moves (`relink`) reach the loaded rows too.
    if let Some(m) = &messages {
        crate::msgbackup::load(app, gid, m, by).await?;
    }
    let sum = restore(app, gid, &image, &keep, None).await;
    let sum = match (sum, &messages) {
        (Err(e), Some(_)) => {
            return Err(e.context("the custom messages were already loaded from the backup"))
        }
        (sum, _) => sum?,
    };
    if messages.is_some() {
        let pause = async {
            let live: HashSet<u64> = app
                .http
                .guild_channels(gid)
                .await?
                .models()
                .await?
                .iter()
                .map(|c| c.id.get())
                .collect();
            // Only channels the backup knew and the server lacks now: a thread is in neither
            // list, so it is never taken for a deleted channel.
            let gone: HashSet<u64> = image
                .channels
                .iter()
                .map(|c| c.id)
                .filter(|c| !live.contains(c))
                .collect();
            crate::msgbackup::pause_gone(app, gid, &gone).await
        };
        if let Err(e) = pause.await {
            tracing::warn!(?e, "pausing messages whose channel is gone failed");
        }
    }
    let icon = if sum.icon_lost {
        "; the server icon could not be put back, Brim has no copy of it"
    } else {
        ""
    };
    // Never "Restored": the log would say that the backup is loaded.
    let what = match sum.halted {
        true => "Only a part was loaded of",
        false => "Restored",
    };
    Ok(format!(
        "{what} backup #{id} ({} changes{icon}){}",
        sum.total(),
        sum.failures().map(|f| format!("\n{f}")).unwrap_or_default()
    ))
}

/// The reply of `backups load` without confirm: what the load would change.
fn preview_text(id: &str, p: &brim_core::backups::Preview) -> String {
    if p.nothing() {
        return format!("Backup #{id} already matches the server");
    }
    let lines = &p.lines;
    let shown = lines.len().min(15);
    let mut text = if lines.is_empty() {
        format!("Loading backup #{id} changes no roles, channels or server settings.")
    } else {
        format!(
            "Loading backup #{id} would change {} things:\n{}",
            lines.len(),
            lines[..shown].join("\n")
        )
    };
    if lines.len() > shown {
        text += format!("\n...and {} more", lines.len() - shown).as_str();
    }
    if let Some(m) = p.messages_line() {
        text.push('\n');
        text.push_str(&m);
    }
    text += "\nRun again with confirm:true to apply.";
    text
}

/// One server rewrite at a time per server: a restore (backup load, panic) and an anti-nuke
/// recreate (nuke revert, `/revert`) that ran together would both make the same deleted channel.
async fn rewrite_lock(gid: Id<GuildMarker>) -> tokio::sync::OwnedMutexGuard<()> {
    rewrite_mutex(gid).lock_owned().await
}

type Locks = std::sync::Mutex<HashMap<u64, std::sync::Arc<tokio::sync::Mutex<()>>>>;
static REWRITES: std::sync::LazyLock<Locks> = std::sync::LazyLock::new(Default::default);

fn rewrite_mutex(gid: Id<GuildMarker>) -> std::sync::Arc<tokio::sync::Mutex<()>> {
    REWRITES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(gid.get())
        .or_default()
        .clone()
}

/// Waits until no restore or recreate of this server runs.
pub(crate) async fn after_rewrites(gid: Id<GuildMarker>) {
    drop(rewrite_lock(gid).await);
}

/// Servers with a nuke revert that waits for [`rewrite_lock`] (a count per server).
static REVERT_WAITS: std::sync::LazyLock<std::sync::Mutex<HashMap<u64, usize>>> =
    std::sync::LazyLock::new(Default::default);

/// A nuke revert waits for the rewrite lock while this lives: a panic restore that holds the lock
/// stops at its next step and lets the revert go first ([`halt`]).
struct RevertWaits(u64);

impl RevertWaits {
    fn new(gid: Id<GuildMarker>) -> Self {
        *REVERT_WAITS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(gid.get())
            .or_default() += 1;
        RevertWaits(gid.get())
    }
}

impl Drop for RevertWaits {
    fn drop(&mut self) {
        let mut m = REVERT_WAITS.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(n) = m.get_mut(&self.0) {
            *n -= 1;
            if *n == 0 {
                m.remove(&self.0);
            }
        }
    }
}

fn revert_waits(gid: Id<GuildMarker>) -> bool {
    REVERT_WAITS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(&gid.get())
}

/// A restore or recreate of this server runs now ([`rewrite_lock`]).
pub(crate) fn rewriting(gid: Id<GuildMarker>) -> bool {
    rewrite_mutex(gid).try_lock().is_err()
}

/// Runs `work` as a server rewrite: under [`rewrite_lock`], one at a time with restores, nuke
/// recreates and other rewrites, then the quarantine overwrite goes on every channel again.
pub(crate) async fn as_rewrite<T>(
    app: &App,
    gid: Id<GuildMarker>,
    work: impl std::future::Future<Output = T>,
) -> T {
    let one = rewrite_lock(gid).await;
    let r = work.await;
    drop(one);
    quarantine_after(app, gid).await;
    r
}

/// After a rewrite: the quarantine overwrite, which the channel events skip while it runs, goes
/// on every channel that lacks it, in one pass.
async fn quarantine_after(app: &App, gid: Id<GuildMarker>) {
    let r = async {
        for c in app.http.guild_channels(gid).await?.models().await? {
            crate::setup::enforce_quarantine(app, &c, true).await?;
        }
        anyhow::Ok(())
    };
    if let Err(e) = r.await {
        tracing::warn!(?e, "quarantine overwrites after a restore failed");
    }
}

/// Anti-nuke: recreates the roles and channels with these backup ids (deleted by a nuker), each
/// from the newest image that has it, plus children re-parented to a recreated category. Nothing
/// else is touched.
pub async fn recreate(
    app: &App,
    gid: Id<GuildMarker>,
    ids: &HashSet<u64>,
    filters: Option<&BackupsCfg>,
) -> Result<Recreated> {
    let one = {
        let _waits = RevertWaits::new(gid);
        rewrite_lock(gid).await
    };
    let r = recreate_in(app, gid, ids, filters).await;
    drop(one);
    // Also after a failure part way: the channel events skipped the overwrite meanwhile.
    quarantine_after(app, gid).await;
    r
}

async fn recreate_in(
    app: &App,
    gid: Id<GuildMarker>,
    ids: &HashSet<u64>,
    filters: Option<&BackupsCfg>,
) -> Result<Recreated> {
    let images: Vec<(Json<Image>, DateTime<Utc>)> = sqlx::query_as(
        "SELECT image, created_at FROM backups WHERE guild_id = $1 ORDER BY created_at DESC, id DESC",
    )
    .bind(gid.get() as i64)
    .fetch_all(&app.pool)
    .await?;
    // A failed read uses the last settings loaded: a recreate during a nuke must not stop on it.
    let main = (app.cfg_or_last(gid.get()).await)
        .unwrap_or_else(|(c, _)| c)
        .lockdown
        .main_roles
        .clone();
    let staff: Vec<u64> = brim_core::permits::all_staff_roles(&app.pool, gid.get() as i64)
        .await?
        .into_iter()
        .map(|r| r as u64)
        .filter(|r| !main.iter().any(|m| m.get() == *r))
        .collect();
    let former = Former::of(&app.pool, gid.get() as i64).await?;
    let images = images.into_iter().map(|(Json(i), at)| former.image(i, at));
    let Some((image, stripped)) = newest_with(images, ids, &staff) else {
        return Ok(Recreated::default());
    };
    let live = snapshot(&app.restore_http, gid).await?;
    let keep: HashSet<u64> = live
        .roles
        .iter()
        .map(|r| r.id)
        .chain(live.channels.iter().map(|c| c.id))
        .collect();
    let mut p = plan(&image, &live, &keep, true);
    p.settings = None;
    p.roles
        .retain(|c| matches!(c, Change::Create(r) if ids.contains(&r.id)));
    // A protected channel Brim already made again counts as back (no second one).
    let mut copies: HashMap<u64, u64> = HashMap::new();
    for &i in ids {
        if let Some(n) = crate::protected::copy_of(i).await {
            copies.insert(i, n);
        }
    }
    p.channels.retain(|c| match c {
        Change::Create(c) => ids.contains(&c.id) && !copies.contains_key(&c.id),
        Change::Update { to, .. } => to.parent.is_some_and(|p| ids.contains(&p)),
        Change::Delete(_) => false,
    });
    if let Some(f) = filters {
        apply_filters(&mut p, f);
    }
    let (sum, mut id_map) = execute(app, gid, (&image, &live), p, (true, true)).await;
    for (old, new) in &copies {
        // Back into its category when that was made again (the copy went to the top level).
        let parent = image
            .channels
            .iter()
            .find(|c| c.id == *old)
            .and_then(|c| c.parent);
        if let Some(cat) = parent.and_then(|p| id_map.get(&p)) {
            let moved = app
                .http
                .update_channel(Id::new(*new))
                .parent_id(Some(Id::new(*cat)))
                .await;
            if let Err(e) = moved {
                tracing::warn!(?e, "moving a log channel copy into its category failed");
            }
        }
        id_map.insert(*old, *new);
    }
    after_rewrite(app, gid, (&image, &live), &id_map, true).await;
    let back: HashSet<u64> = ids
        .iter()
        .copied()
        .filter(|i| id_map.contains_key(i))
        .collect();
    Ok(Recreated {
        changes: sum.total(),
        stripped: stripped.intersection(&back).count(),
        back,
    })
}

/// What [`recreate`] did.
#[derive(Debug, Default)]
pub struct Recreated {
    pub changes: usize,
    /// Which of the ids exist again (recreated, or matched to a live object).
    pub back: HashSet<u64>,
    /// Roles and channels that came back from an older image, without their dangerous permissions.
    pub stripped: usize,
}

/// Discord takes a deleted role out of every channel. Puts what each role that was made again could
/// do back on the channels that are still there; a lock's own part is done
/// ([`crate::lockdown::relink_roles`]). Never more than the role had when it was deleted, so a
/// channel that staff closed since the backup stays closed. When Brim did not see the delete, the
/// backup alone says it. Returns the channels it changed; what fails is only logged.
async fn give_back(
    app: &App,
    gid: Id<GuildMarker>,
    (image, live): (&Image, &Image),
    id_map: &HashMap<u64, u64>,
) -> Vec<u64> {
    let now = |id: u64| id_map.get(&id).copied().unwrap_or(id);
    let rooms = image.channels.iter().map(|c| (c, now(c.id)));
    let rooms: Vec<_> = rooms
        .filter(|(_, id)| live.channels.iter().any(|l| l.id == *id))
        .collect();
    let mut all = vec![];
    for old in image.roles.iter().map(|r| r.id) {
        let Some(&new) = id_map.get(&old) else {
            continue;
        };
        if live.roles.iter().any(|r| r.id == new) {
            continue;
        }
        let had = app.live.had(gid, old);
        for (c, id) in &rooms {
            let saved = c.overwrites.iter().find(|o| o.is_role && o.target == old);
            let (allow, deny) = saved.map_or((0, 0), |o| (o.allow, o.deny));
            let (allow, deny) = match &had {
                None => (allow, deny),
                Some(had) => match had.iter().find(|h| h.0 == *id) {
                    Some(h) => (allow & h.1, h.2),
                    None => (0, 0),
                },
            };
            if allow | deny != 0 {
                all.push((*id, new, allow, deny));
            }
        }
    }
    crate::lockdown::give_back(app, gid, all).await
}

/// The newest image (first), plus each of `ids` it lacks from the newest older image that has it:
/// a backup taken after the delete (or mid-nuke) must not make the object unrecoverable. A role
/// or channel from an older image loses its dangerous permissions (role permissions, overwrite
/// allows: they may predate staff taking them away); their ids are the second value. A `staff`
/// role (a staff permit role that is not a main role) keeps Mention @everyone, as everywhere.
fn newest_with(
    mut images: impl Iterator<Item = Image>,
    ids: &HashSet<u64>,
    staff: &[u64],
) -> Option<(Image, HashSet<u64>)> {
    let mask = |role: u64| {
        if staff.contains(&role) {
            brim_antinuke::STAFF_DANGEROUS
        } else {
            DANGEROUS_PERMS
        }
    };
    let mut image = images.next()?;
    let mut stripped = HashSet::new();
    for old in images {
        for mut r in old.roles {
            if ids.contains(&r.id) && !image.roles.iter().any(|x| x.id == r.id) {
                // What it may do in the channels that the newer image has.
                for c in &mut image.channels {
                    let then = old.channels.iter().find(|x| x.id == c.id);
                    let mut all = then.iter().flat_map(|c| &c.overwrites);
                    if let Some(o) = all.find(|o| o.is_role && o.target == r.id) {
                        let allow = o.allow & !mask(r.id);
                        c.overwrites.push(OverwriteImg { allow, ..o.clone() });
                    }
                }
                if r.permissions & mask(r.id) != 0 {
                    r.permissions &= !mask(r.id);
                    stripped.insert(r.id);
                }
                image.roles.push(r);
            }
        }
        for mut c in old.channels {
            if ids.contains(&c.id) && !image.channels.iter().any(|x| x.id == c.id) {
                for o in &mut c.overwrites {
                    let m = if o.is_role {
                        mask(o.target)
                    } else {
                        DANGEROUS_PERMS
                    };
                    if o.allow & m != 0 {
                        o.allow &= !m;
                        stripped.insert(c.id);
                    }
                }
                image.channels.push(c);
            }
        }
    }
    Some((image, stripped))
}

pub(crate) fn overwrites(list: &[OverwriteImg]) -> Vec<PermissionOverwrite> {
    list.iter()
        .map(|o| PermissionOverwrite {
            id: Id::new(o.target),
            kind: if o.is_role {
                PermissionOverwriteType::Role
            } else {
                PermissionOverwriteType::Member
            },
            allow: Permissions::from_bits_retain(o.allow),
            deny: Permissions::from_bits_retain(o.deny),
        })
        .collect()
}

/// Drops the creates and deletes the restore filters (`anr`) turned off; updates stay unless the
/// whole restore system is off.
fn apply_filters(p: &mut Plan, f: &BackupsCfg) {
    if !f.restore {
        *p = Plan::default();
        return;
    }
    fn keep<T>(c: &Change<T>, create: bool, delete: bool) -> bool {
        match c {
            Change::Create(_) => create,
            Change::Delete(_) => delete,
            Change::Update { .. } => true,
        }
    }
    p.roles.retain(|c| keep(c, f.restore_roles, f.delete_roles));
    p.channels
        .retain(|c| keep(c, f.restore_channels, f.delete_channels));
}

/// Syncs the server to `image` and returns how many changes were made. `filters` is set for panic
/// mode: it applies the restore filters and keeps live role permissions and channel overwrites
/// (panic mode locks the server first). One failed change is logged and skipped, so a single
/// missing permission can't abort the whole restore.
pub async fn restore(
    app: &App,
    gid: Id<GuildMarker>,
    image: &Image,
    keep: &HashSet<u64>,
    filters: Option<&BackupsCfg>,
) -> Result<Summary> {
    let mut all = Summary::default();
    let mut keep = keep.clone();
    loop {
        let one = rewrite_lock(gid).await;
        let r = restore_in(app, gid, image, &keep, filters).await;
        // What is live before the revert: what it makes is kept by the next run, which would
        // otherwise delete what the revert took from an older backup. Unread: keep all.
        let before = match r.as_ref().map(|s| s.yielded) {
            Ok(true) => Some(live_ids(app, gid).await.ok()),
            _ => None,
        };
        drop(one);
        // Also after a failure part way: the channel events skipped the overwrite meanwhile.
        quarantine_after(app, gid).await;
        let sum = match r {
            Ok(s) => s,
            // A later run that fails keeps what the earlier runs did in the report.
            Err(e) if all.total() > 0 => {
                all.count(Err(e), "restore after a nuke revert");
                return Ok(all);
            }
            Err(e) => return Err(e),
        };
        all.add(sum);
        let Some(before) = before else {
            return Ok(all);
        };
        // A nuke revert goes first; then the restore goes on with what is left. It matches the
        // remade channels and roles by name, so it does not make them twice.
        after_rewrites(gid).await;
        match (before, live_ids(app, gid).await) {
            (Some(b), Ok(now)) => keep.extend(now.difference(&b)),
            (_, Ok(now)) => keep.extend(now),
            (_, Err(e)) => {
                all.count(Err(e), "restore after a nuke revert");
                return Ok(all);
            }
        }
    }
}

/// Loads a layout file's image: like a restore, but `add_only` keeps what the file does not have.
/// Returns the counts and the map of file ids to this server's ids.
pub(crate) async fn load_layout(
    app: &App,
    gid: Id<GuildMarker>,
    image: &Image,
    keep: &HashSet<u64>,
    add_only: bool,
) -> Result<(Summary, HashMap<u64, u64>)> {
    as_rewrite(app, gid, async {
        let live = snapshot(&app.restore_http, gid).await?;
        let mut p = plan(image, &live, keep, false);
        if add_only {
            p.roles.retain(|c| !matches!(c, Change::Delete(_)));
            p.channels.retain(|c| !matches!(c, Change::Delete(_)));
        }
        let (sum, id_map) = execute(app, gid, (image, &live), p, (false, false)).await;
        if sum.total() > 0 {
            let names = live_names(&live);
            if let Err(e) = crate::channel_push::after_load(app, gid, &names).await {
                tracing::warn!(
                    ?e,
                    "cancelling the push changes a layout load put back failed"
                );
            }
        }
        after_rewrite(app, gid, (image, &live), &id_map, false).await;
        Ok((sum, id_map))
    })
    .await
}

/// The names of the live channels and roles, by id.
fn live_names(live: &Image) -> HashMap<u64, String> {
    let channels = live.channels.iter().map(|c| (c.id, c.name.clone()));
    let roles = live.roles.iter().map(|r| (r.id, r.name.clone()));
    channels.chain(roles).collect()
}

/// What follows every rewrite of a server: the settings and locks move to the new ids, the roles
/// made again get back their overwrites (`give`), and what a lock covers is locked again.
async fn after_rewrite(
    app: &App,
    gid: Id<GuildMarker>,
    (image, live): (&Image, &Image),
    id_map: &HashMap<u64, u64>,
    give: bool,
) {
    crate::relink::relink(app, gid, id_map, image).await;
    crate::lockdown::relink_roles(app, gid, id_map).await;
    let given = match give {
        true => give_back(app, gid, (image, live), id_map).await,
        false => vec![],
    };
    crate::lockdown::relink_channels(app, gid, id_map).await;
    // After the overwrites are given back, so none of them opens a log channel again.
    crate::protected::lock_guild(app, gid).await;
    // Only what the rewrite made or opened: `id_map` also maps the channels and roles it found live.
    let before: HashSet<u64> = live.channels.iter().map(|c| c.id).collect();
    let made: Vec<u64> = id_map
        .values()
        .copied()
        .filter(|id| !before.contains(id))
        .chain(given)
        .collect();
    if let Err(e) = crate::lockdown::lock_new_channels(app, gid, &made).await {
        tracing::warn!(?e, "locking the channels a rewrite made again failed");
    }
}

/// The ids of the server's live channels and roles.
async fn live_ids(app: &App, gid: Id<GuildMarker>) -> Result<HashSet<u64>> {
    let live = snapshot(&app.restore_http, gid).await?;
    Ok(live
        .channels
        .iter()
        .map(|c| c.id)
        .chain(live.roles.iter().map(|r| r.id))
        .collect())
}

async fn restore_in(
    app: &App,
    gid: Id<GuildMarker>,
    image: &Image,
    keep: &HashSet<u64>,
    filters: Option<&BackupsCfg>,
) -> Result<Summary> {
    let respect_lock = filters.is_some();
    let http = &app.restore_http;
    let live = snapshot(http, gid).await?;
    // The blind lock's notice channel, by the id the lock saved (a nuker can copy its name).
    let mut keep = keep.clone();
    keep.extend(
        brim_automod::store::locks(&app.pool, gid.get())
            .await?
            .iter()
            .filter_map(|s| s.locked_channel),
    );
    let mut p = plan(image, &live, &keep, respect_lock);
    if let Some(f) = filters {
        apply_filters(&mut p, f);
    }
    let (mut sum, id_map) = execute(app, gid, (image, &live), p, (respect_lock, false)).await;
    let names = live_names(&live);
    // Only when the restore changed something: a load stopped before its first step put nothing
    // back.
    if sum.total() > 0 {
        if let Err(e) = crate::channel_push::after_load(app, gid, &names).await {
            tracing::warn!(?e, "cancelling the push changes a restore put back failed");
        }
    }
    // A full load wrote the overwrites of every channel, so only a partial restore gives back.
    after_rewrite(app, gid, (image, &live), &id_map, respect_lock).await;
    // Webhooks that did not exist in the image were made since (old images have no list).
    if let (Some(f), Some(old)) = (filters, &image.webhooks) {
        if f.restore && f.delete_webhooks {
            let mut known: HashSet<u64> = old.iter().map(|w| w.id).collect();
            // The Message Builder's webhooks stay (only they can edit the copies they posted), and
            // so do the webhooks on the webhook whitelist. Unread: delete none, rather than one of
            // them.
            let kept = async {
                anyhow::Ok((
                    crate::msghooks::ours(app, gid).await?,
                    app.cfg(gid.get()).await?,
                ))
            };
            let read = match kept.await {
                Ok((ours, cfg)) => {
                    known.extend(ours);
                    known.extend(cfg.whitelist.spam.webhooks.iter().map(|w| w.get()));
                    true
                }
                Err(e) => {
                    tracing::warn!(
                        ?e,
                        "restore: reading the webhooks to keep failed, no webhook deleted"
                    );
                    false
                }
            };
            let live_hooks = if read {
                live.webhooks.as_deref().unwrap_or_default()
            } else {
                &[]
            };
            for w in live_hooks.iter().filter(|w| !known.contains(&w.id)) {
                let r = http.delete_webhook(Id::new(w.id)).await.map(drop);
                sum.webhooks_deleted += usize::from(sum.count(r.map_err(Into::into), "webhook"));
            }
        }
    }
    Ok(sum)
}

/// Applies a plan. A failed step is logged and skipped, so one missing permission can't abort it.
/// `made_only` (a nuke revert's recreate) moves only the roles it made: staff may have moved the
/// others since the backup, and a revert must not undo that.
async fn execute(
    app: &App,
    gid: Id<GuildMarker>,
    (image, live): (&Image, &Image),
    mut p: Plan,
    (respect_lock, made_only): (bool, bool),
) -> (Summary, HashMap<u64, u64>) {
    let http = &app.restore_http;
    let mut done = Summary::default();
    let live_cats: HashSet<u64> = live
        .channels
        .iter()
        .filter(|c| c.kind == CATEGORY)
        .map(|c| c.id)
        .collect();
    let mut id_map = std::mem::take(&mut p.id_map);
    let targets: HashSet<u64> = p
        .channels
        .iter()
        .filter_map(|c| match c {
            Change::Create(c) | Change::Update { to: c, .. } => Some(c),
            Change::Delete(_) => None,
        })
        .flat_map(|c| &c.overwrites)
        .filter(|o| !o.is_role)
        .map(|o| o.target)
        .collect();
    let (held, fates) = match member_fates(app, gid, &targets).await {
        Ok(f) => f,
        Err(e) => {
            // Unread: no member overwrite from the image, rather than a nuker's own grant.
            done.count(Err(e), "reading quarantines for member overwrites");
            let none = targets.iter().map(|t| (*t, None)).collect();
            (HashSet::new(), none)
        }
    };

    // A lock or panic that starts mid-restore stops a full load: the rest would write back the
    // permissions the lock just took. Checked before each step, not only at the start.
    // (path, saved, live, is a role): the details, set after every object is made.
    let mut more: Vec<(
        String,
        &brim_antinuke::More,
        Option<&brim_antinuke::More>,
        bool,
    )> = vec![];
    // The highest role first: Discord puts each new role at the bottom, so they stand in order.
    let rank = brim_core::roles::ranks(image.roles.iter().map(|r| (r.id, r.position)), image.guild);
    p.roles.sort_by_key(|c| match c {
        Change::Create(r) => -rank.get(&r.id).copied().unwrap_or(0),
        _ => i64::MAX,
    });
    for ch in &p.roles {
        if halt(app, gid, respect_lock, &mut done).await {
            break;
        }
        let r: Result<()> = async {
            match ch {
                Change::Create(r) => {
                    let base = json!({"color": r.color, "hoist": r.hoist,
                        "mentionable": r.mentionable});
                    let extra = more_body(&r.more, None, brim_antinuke::ROLE_MORE);
                    let make = |b| crate::make::role(http, gid, &r.name, r.permissions, b);
                    let (new, whole) = whole_or_plain(base, extra, make).await?;
                    id_map.insert(r.id, new.get());
                    if !whole {
                        let path = format!("guilds/{gid}/roles/{}", new);
                        more.push((path, &r.more, None, true));
                    }
                }
                Change::Update { live, to } => {
                    http.update_role(gid, Id::new(*live))
                        .name(Some(&to.name))
                        .color(Some(to.color))
                        .permissions(Permissions::from_bits_retain(to.permissions))
                        .hoist(to.hoist)
                        .mentionable(to.mentionable)
                        .await?;
                    more.push((format!("guilds/{gid}/roles/{live}"), &to.more, None, true));
                }
                Change::Delete(id) => {
                    http.delete_role(gid, Id::new(*id)).await?;
                }
            }
            Ok(())
        }
        .await;
        if done.count(r, "role") {
            done.roles.bump(ch);
        }
    }

    for ch in &p.channels {
        if halt(app, gid, respect_lock, &mut done).await {
            break;
        }
        let r: Result<()> = async {
            match ch {
                Change::Create(c) => {
                    let ows = brim_core::make::overwrites(&guard_members(
                        map_overwrites(&c.overwrites, &id_map),
                        &fates,
                    ));
                    let parent = c.parent.and_then(|p| id_map.get(&p)).map(u64::to_string);
                    let base = json!({"nsfw": c.nsfw, "parent_id": parent, "topic": c.topic,
                        "position": c.position.max(0)});
                    let mut extra = more_body(&c.more, None, brim_antinuke::CHANNEL_MORE);
                    // Discord takes flags in an edit only.
                    let flags = extra.as_object_mut().and_then(|e| e.remove("flags"));
                    let make = |b| {
                        let own = brim_core::make::Access::Own(ows.clone());
                        let body = brim_core::make::channel(&c.name, c.kind, own, b);
                        async move { crate::make::send_channel(http, gid, &body).await }
                    };
                    let (new, whole) = whole_or_plain(base, extra, make).await?;
                    id_map.insert(c.id, new.get());
                    if !whole || flags.is_some() {
                        more.push((format!("channels/{}", new), &c.more, None, false));
                    }
                }
                Change::Update { live: lid, to } => {
                    let mut ows = guard_members(map_overwrites(&to.overwrites, &id_map), &fates);
                    if let Some(l) = live.channels.iter().find(|c| c.id == *lid) {
                        ows.extend(brim_antinuke::unlisted_managed(image, live, l));
                    }
                    // A quarantined member's live overwrite (the quarantine deny) stays.
                    ows.extend(
                        live.channels
                            .iter()
                            .filter(|c| c.id == *lid)
                            .flat_map(|c| &c.overwrites)
                            .filter(|o| !o.is_role && held.contains(&o.target))
                            .cloned(),
                    );
                    let ows = overwrites(&ows);
                    let parent = to.parent.and_then(|p| id_map.get(&p)).map(|p| Id::new(*p));
                    let mut req = http
                        .update_channel(Id::new(*lid))
                        .name(&to.name)
                        .nsfw(to.nsfw)
                        .parent_id(parent);
                    if !respect_lock {
                        req = req.permission_overwrites(&ows);
                    }
                    if let Some(t) = &to.topic {
                        req = req.topic(t);
                    }
                    req.await?;
                    let now = live.channels.iter().find(|c| c.id == *lid).map(|c| &c.more);
                    more.push((format!("channels/{lid}"), &to.more, now, false));
                }
                Change::Delete(id) => {
                    http.delete_channel(Id::new(*id)).await?;
                }
            }
            Ok(())
        }
        .await;
        if done.count(r, "channel") {
            let cat = match ch {
                Change::Create(c) => c.kind == CATEGORY,
                Change::Update { to, .. } => to.kind == CATEGORY,
                Change::Delete(id) => live_cats.contains(id),
            };
            if cat {
                &mut done.categories
            } else {
                &mut done.channels
            }
            .bump(ch);
        }
    }

    // The details of a changed object, and those a create could not take, go last, each its own
    // step: Discord may refuse one (a bitrate above the server's boost level) and the object is
    // still made or fixed.
    for (path, saved, now, role) in more {
        if halt_late(app, gid, respect_lock, &mut done).await {
            break;
        }
        let keys = if role {
            brim_antinuke::ROLE_MORE
        } else {
            brim_antinuke::CHANNEL_MORE
        };
        let r = set_more(http, path, saved, now, keys).await;
        done.count(
            r,
            if role {
                "role details"
            } else {
                "channel details"
            },
        );
    }

    // A halted load writes no settings or role order over what the lock or revert set. Each part
    // asks again: the lock may start after the last role or channel.
    let settings = match p.settings.take() {
        Some(w) if !halt_late(app, gid, respect_lock, &mut done).await => Some(w),
        _ => None,
    };
    if let Some(w) = settings {
        let map = |c: Option<u64>| {
            c.and_then(|c| id_map.get(&c).copied().or(Some(c)))
                .map(Id::new)
        };
        let live_icon = live.settings.as_ref().and_then(|s| s.icon.as_deref());
        let icon = match w.icon.as_deref().filter(|h| Some(*h) != live_icon) {
            Some(h) => match brim_automod::discord_api::stored_icon(
                &app.pool,
                app.api.client(),
                gid.get(),
                h,
            )
            .await
            {
                Ok(uri) => Some(uri),
                Err(e) => {
                    tracing::warn!(?e, "backup restore: no copy of the server icon");
                    done.icon_lost = true;
                    None
                }
            },
            None => None,
        };
        let mut req = http.update_guild(gid);
        if let Some(uri) = &icon {
            req = req.icon(Some(uri));
        }
        let r = req
            .name(&w.name)
            .verification_level(Some(VerificationLevel::from(w.verification)))
            .default_message_notifications(Some(DefaultMessageNotificationLevel::from(
                w.notifications,
            )))
            .explicit_content_filter(Some(ExplicitContentFilter::from(w.content_filter)))
            .afk_channel_id(map(w.afk_channel))
            .afk_timeout(w.afk_timeout)
            .system_channel(map(w.system_channel))
            .preferred_locale(Some(&w.locale))
            .await;
        done.settings = done.count(r.map(drop).map_err(Into::into), "server settings");
        let empty = brim_antinuke::More::new();
        let now = live.settings.as_ref().map_or(&empty, |s| &s.more);
        let body = brim_antinuke::settings_more_body(&w.more, now, &id_map);
        if body.as_object().is_some_and(|b| !b.is_empty()) {
            let r = async {
                let req = twilight_http::request::RequestBuilder::raw(
                    twilight_http::request::Method::Patch,
                    format!("guilds/{gid}"),
                )
                .json(&body)
                .build()?;
                http.request::<()>(req).await?;
                anyhow::Ok(())
            }
            .await;
            done.count(r, "server details");
        }
    }

    let moved = role_order(image, live, &id_map, made_only);
    if !moved.is_empty() && !halt_late(app, gid, respect_lock, &mut done).await {
        let r = async {
            let now = crate::make::places(http, gid, app.me).await?;
            place_roles(app, gid, &now, &moved, made_only).await
        }
        .await;
        done.count(r, ROLE_PLACES);
    }
    (done, id_map)
}

/// The name of the step of [`place_roles`] in [`Summary::count`].
const ROLE_PLACES: &str = "role positions";

/// Makes an object with all its parts in one call. When Discord refuses that, it makes it with the
/// plain ones only (false): the rest go one by one, so one refused part does not cost the object.
async fn whole_or_plain<T, F: std::future::Future<Output = Result<T>>>(
    base: serde_json::Value,
    extra: serde_json::Value,
    make: impl Fn(serde_json::Value) -> F,
) -> Result<(T, bool)> {
    let extra = extra.as_object().cloned().unwrap_or_default();
    if !extra.is_empty() {
        let mut all = base.clone();
        all.as_object_mut()
            .into_iter()
            .for_each(|b| b.extend(extra.clone()));
        match make(all).await {
            Err(e) if crate::http_err::refused(&e) => {}
            r => return r.map(|t| (t, true)),
        }
    }
    Ok((make(base).await?, extra.is_empty()))
}

/// Puts the roles in the wanted order with one call, or none when they stand right (the one rule
/// is `brim_core::roles::order`). `moved`: the image's roles, highest first; with `made_only` all
/// others keep their order and a made role goes in between them, else the image's order leads.
async fn place_roles(
    app: &App,
    gid: Id<GuildMarker>,
    now: &crate::make::Places,
    moved: &[(u64, bool)],
    made_only: bool,
) -> Result<()> {
    use brim_core::roles::{below, order, refused, top_of, Order};
    let (g, raw) = (gid.get(), &now.raw);
    let top = top_of(raw, g, &now.mine);
    let want = wanted_roles(&below(raw, g, top), moved, made_only);
    match order(raw, g, top, &want) {
        Order::Right => Ok(()),
        Order::Send(list) => {
            let sent = crate::make::role_places(&app.restore_http, gid, &list).await;
            sent.map_err(|e| match crate::http_err::code(&e) {
                Some(50013) => e.context(refused(now.may)),
                _ => e,
            })
        }
    }
}

/// The roles below Brim's (`now`, highest first) in the order [`place_roles`] sends.
fn wanted_roles(now: &[u64], moved: &[(u64, bool)], made_only: bool) -> Vec<u64> {
    let image: Vec<u64> = moved.iter().map(|m| m.0).collect();
    let mut want = if made_only {
        let stay = |r: &&u64| !moved.contains(&(**r, true));
        let rest: Vec<u64> = now.iter().filter(stay).copied().collect();
        brim_core::roles::weave(&rest, &image)
    } else {
        brim_core::roles::weave(&image, now)
    };
    // Discord takes only roles below Brim's own.
    want.retain(|r| now.contains(r));
    want
}

/// The live ids of the image's roles, highest first, each with whether this restore made it.
/// Empty when `made_only` and none was made.
fn role_order(
    image: &Image,
    live: &Image,
    id_map: &HashMap<u64, u64>,
    made_only: bool,
) -> Vec<(u64, bool)> {
    let rank = brim_core::roles::ranks(image.roles.iter().map(|r| (r.id, r.position)), image.guild);
    let movable = |r: &&RoleImg| r.id != image.guild && !r.managed;
    let mut all: Vec<&RoleImg> = image.roles.iter().filter(movable).collect();
    all.sort_by_key(|r| -rank[&r.id]);
    let list: Vec<(u64, bool)> = all
        .iter()
        .filter_map(|r| id_map.get(&r.id))
        .map(|&id| (id, !live.roles.iter().any(|r| r.id == id)))
        .collect();
    match made_only && !list.iter().any(|l| l.1) {
        true => vec![],
        false => list,
    }
}

/// What a restore does with a member overwrite of the image, per user: None drops it (quarantined,
/// or no longer in the server), Some(true) keeps it (immune, or Brim), Some(false) keeps it
/// without dangerous allows. Also returns the quarantined user ids.
async fn member_fates(
    app: &App,
    gid: Id<GuildMarker>,
    targets: &HashSet<u64>,
) -> Result<(HashSet<u64>, HashMap<u64, Option<bool>>)> {
    let held: HashSet<u64> =
        sqlx::query_scalar("SELECT user_id FROM quarantines WHERE guild_id = $1")
            .bind(gid.get() as i64)
            .fetch_all(&app.pool)
            .await?
            .into_iter()
            .map(|u: i64| u as u64)
            .collect();
    let mut out = HashMap::new();
    for &t in targets {
        let Some(uid) = Id::new_checked(t) else {
            out.insert(t, None);
            continue;
        };
        let fate = if held.contains(&t) {
            None
        } else if uid == app.me {
            Some(true)
        } else {
            match crate::http_err::member(&app.http, gid, uid).await {
                Ok(None) => None,
                Ok(Some(m)) => {
                    // The member is in hand: no second read for their level.
                    let level = async {
                        let owner = app.guild_info(gid).await?.owner;
                        app.level_of(gid, owner, uid, Some(&m)).await
                    };
                    Some(level.await.is_ok_and(|l| l.immune()))
                }
                Err(e) => {
                    tracing::warn!(
                        ?e,
                        user = t,
                        "restore: member read failed, overwrite kept without dangerous allows"
                    );
                    Some(false)
                }
            }
        };
        out.insert(t, fate);
    }
    Ok((held, out))
}

/// Applies [`member_fates`] to a channel's overwrites; a member missing from `fates` is not immune.
fn guard_members(ows: Vec<OverwriteImg>, fates: &HashMap<u64, Option<bool>>) -> Vec<OverwriteImg> {
    ows.into_iter()
        .filter_map(|mut o| {
            if o.is_role {
                return Some(o);
            }
            match fates.get(&o.target).copied().unwrap_or(Some(false)) {
                None => None,
                Some(immune) => {
                    if !immune {
                        o.allow &= !DANGEROUS_PERMS;
                    }
                    Some(o)
                }
            }
        })
        .collect()
}

/// Successful changes of one object type.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub created: usize,
    pub deleted: usize,
    pub updated: usize,
}

impl Counts {
    fn bump<T>(&mut self, c: &Change<T>) {
        match c {
            Change::Create(_) => self.created += 1,
            Change::Delete(_) => self.deleted += 1,
            Change::Update { .. } => self.updated += 1,
        }
    }
}

/// What a restore changed, for the panic report.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub roles: Counts,
    pub channels: Counts,
    pub categories: Counts,
    pub webhooks_deleted: usize,
    pub settings: bool,
    /// The backup names a server icon that Brim has no copy of (pruned), so it was not put back.
    pub icon_lost: bool,
    /// Steps Discord refused or that failed, and the first one's reason.
    pub failed: usize,
    pub first_error: Option<String>,
    /// A panic restore stopped for a nuke revert; [`restore`] runs it again after the revert.
    pub yielded: bool,
    /// A lock, panic mode or a nuke revert stopped the load: the rest was not done.
    pub halted: bool,
}

impl Summary {
    /// Logs and counts a failed step; true when it went through.
    pub(crate) fn count(&mut self, r: Result<()>, what: &str) -> bool {
        let Err(e) = r else { return true };
        tracing::warn!(?e, what, "restore step failed");
        self.failed += 1;
        self.first_error.get_or_insert_with(|| {
            let why = match crate::http_err::code(&e) {
                // What `place_roles` says about it.
                Some(50013) if what == ROLE_PLACES => e.to_string(),
                Some(50013) => "missing permissions (Manage Roles, Manage Channels or Manage Server, or the role is above Brim's top role)".into(),
                _ => crate::http_err::why(&e),
            };
            format!("{what}: {why}")
        });
        false
    }

    /// "N steps failed: reason" when any step failed.
    pub fn failures(&self) -> Option<String> {
        let why = self.first_error.as_deref()?;
        let n = self.failed;
        Some(format!(
            "{n} step{} failed, first: {why}",
            if n == 1 { "" } else { "s" }
        ))
    }

    /// Adds the counts of a later run of the same restore.
    pub(crate) fn add(&mut self, o: Summary) {
        for (a, b) in [
            (&mut self.roles, o.roles),
            (&mut self.channels, o.channels),
            (&mut self.categories, o.categories),
        ] {
            a.created += b.created;
            a.deleted += b.deleted;
            a.updated += b.updated;
        }
        self.webhooks_deleted += o.webhooks_deleted;
        self.settings |= o.settings;
        self.icon_lost |= o.icon_lost;
        self.halted |= o.halted;
        self.failed += o.failed;
        if self.first_error.is_none() {
            self.first_error = o.first_error;
        }
    }

    pub fn total(&self) -> usize {
        [self.roles, self.channels, self.categories]
            .iter()
            .map(|c| c.created + c.deleted + c.updated)
            .sum::<usize>()
            + self.webhooks_deleted
            + usize::from(self.settings)
    }
}

/// Every 10 minutes: queues one `auto_backup` job for each server whose backups setting is on.
/// The jobs run on the heavy lane: a few servers at once, one server in order, retried after a
/// failure, and a restart takes up the rest instead of starting the list over.
pub async fn auto_backup(app: std::sync::Arc<App>) {
    let mut tick = tokio::time::interval(TICK);
    loop {
        tick.tick().await;
        match all_guilds(&app).await {
            Ok(list) => {
                let now = crate::app::now_secs();
                for gid in list {
                    let Ok(cfg) = app.cfg(gid.get()).await else {
                        continue;
                    };
                    if !cfg.backups.auto
                        || !cfg.backups.enabled
                        || !matches!(crate::protecting::backup_ok(&app, gid).await, Ok(true))
                    {
                        continue;
                    }
                    if let Err(e) =
                        brim_core::jobs::enqueue_once(&app.pool, gid.get() as i64, JOB, now).await
                    {
                        tracing::warn!(?e, guild = gid.get(), "queueing an auto backup failed");
                    }
                }
            }
            Err(e) => tracing::warn!(?e, "listing guilds for backup failed"),
        }
    }
}

/// The job kind of one server's automatic backup.
const JOB: &str = "auto_backup";

/// One server's automatic backup, when it is on, due, and nothing makes a backup unsafe. A server
/// under attack or locked is left for the next round.
pub async fn auto_job(app: &App, gid: Id<GuildMarker>) -> Result<()> {
    let cfg = app.cfg(gid.get()).await?;
    if !cfg.backups.auto
        || !cfg.backups.enabled
        || !matches!(crate::protecting::backup_ok(app, gid).await, Ok(true))
    {
        return Ok(());
    }
    // A setup is half done: the run queues a backup of its own at its end.
    if brim_core::setup_run::going(&app.pool, gid.get() as i64).await? {
        return Ok(());
    }
    // A lock is saved state too: its overwrites would become the restore source.
    if !matches!(locked_or_panic(app, gid).await, Ok(false)) {
        return Ok(());
    }
    if !due(app, gid, cfg.backups.interval_hours).await? {
        return Ok(());
    }
    save(app, gid, None).await?;
    Ok(())
}

/// Every server Brim is in, from its own table (the gateway keeps it): no paged read from Discord
/// every 10 minutes.
async fn all_guilds(app: &App) -> Result<Vec<Id<GuildMarker>>> {
    let ids: Vec<i64> = sqlx::query_scalar(
        "SELECT o.guild_id FROM guild_owners o
         WHERE NOT EXISTS (SELECT 1 FROM guild_left l WHERE l.guild_id = o.guild_id)",
    )
    .fetch_all(&app.pool)
    .await?;
    Ok(ids
        .into_iter()
        .filter_map(|g| Id::new_checked(g as u64))
        .collect())
}

/// The server is in panic mode or has a lock on: a restore or a backup delete waits until it ends.
pub(crate) async fn locked_or_panic(app: &App, gid: Id<GuildMarker>) -> Result<bool> {
    Ok(app.panic_runs.lock().unwrap().contains_key(&gid.get())
        || !brim_automod::store::locks(&app.pool, gid.get())
            .await?
            .is_empty())
}

/// True once a full load (`respect_lock` false) must stop because a lock, panic mode or nuke
/// revert started; counts that as one failed step, so the reply and log say the rest was not done.
pub(crate) async fn halt(
    app: &App,
    gid: Id<GuildMarker>,
    respect_lock: bool,
    done: &mut Summary,
) -> bool {
    // A nuke revert now runs beside heavy jobs: both recreating the same channels makes doubles.
    let reverting = || {
        app.nuke_runs
            .lock()
            .unwrap()
            .keys()
            .any(|k| k.0 == gid.get())
    };
    if done.halted || done.yielded {
        return true;
    }
    // A panic restore holds the server lock and goes on, but a nuke revert goes first: it stops
    // here and runs again after the revert.
    if respect_lock && revert_waits(gid) {
        done.yielded = true;
    }
    if !respect_lock && (reverting() || locked_or_panic(app, gid).await.unwrap_or(true)) {
        let e =
            anyhow::anyhow!("a lock, panic mode or nuke revert started, the rest was not restored");
        done.count(Err(e), "restore stopped");
        done.halted = true;
    }
    done.halted || done.yielded
}

/// [`halt`] after the last role or channel. A restore under a lock ends its last steps before it
/// lets a nuke revert go first: a revert itself is not run again, so it would lose them.
async fn halt_late(
    app: &App,
    gid: Id<GuildMarker>,
    respect_lock: bool,
    done: &mut Summary,
) -> bool {
    done.yielded || (!respect_lock && halt(app, gid, false, done).await)
}

/// True when the newest backup is older than `hours` (or there is none).
async fn due(app: &App, gid: Id<GuildMarker>, hours: u64) -> Result<bool> {
    Ok(sqlx::query_scalar(
        "SELECT NOT EXISTS (SELECT 1 FROM backups WHERE guild_id = $1 \
         AND created_at > now() - make_interval(hours => $2))",
    )
    .bind(gid.get() as i64)
    .bind(i32::try_from(hours.max(1)).unwrap_or(i32::MAX))
    .fetch_one(&app.pool)
    .await?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_channel_keeps_its_forum_and_voice_parts_through_the_model() {
        let c: Channel = serde_json::from_value(serde_json::json!({
            "id": "9", "type": 15, "guild_id": "1", "name": "help", "position": 0,
            "rate_limit_per_user": 30, "default_sort_order": 1,
            "available_tags": [{"id": "4", "name": "bug", "moderated": false, "emoji_id": null, "emoji_name": null}]
        }))
        .unwrap();
        let more = channel_img(c).more;
        assert_eq!(more["rate_limit_per_user"], 30);
        assert_eq!(more["default_sort_order"], 1);
        assert_eq!(more["available_tags"][0]["id"], "4");
        // A forum's "require a tag" flag comes through the model too.
        let c: Channel = serde_json::from_value(serde_json::json!({
            "id": "9", "type": 15, "guild_id": "1", "name": "help", "position": 0, "flags": 16
        }))
        .unwrap();
        assert_eq!(channel_img(c).more["flags"], 16);
        let c: Channel = serde_json::from_value(serde_json::json!({
            "id": "8", "type": 2, "guild_id": "1", "name": "talk", "position": 0,
            "rtc_region": "rotterdam", "video_quality_mode": 2
        }))
        .unwrap();
        let more = channel_img(c).more;
        assert_eq!(
            (&more["rtc_region"], &more["video_quality_mode"]),
            (&serde_json::json!("rotterdam"), &serde_json::json!(2))
        );
    }

    #[test]
    fn the_server_details_read_the_same_through_the_model_as_from_discord() {
        let raw = serde_json::json!({
            "id": "1", "name": "S", "owner_id": "2", "afk_timeout": 300,
            "default_message_notifications": 0, "emojis": [], "explicit_content_filter": 0,
            "features": ["COMMUNITY"], "large": false, "mfa_level": 0, "nsfw_level": 0,
            "preferred_locale": "en-US", "premium_progress_bar_enabled": true, "roles": [],
            "stickers": [], "stage_instances": [], "system_channel_flags": 5,
            "verification_level": 1, "description": "Hi", "rules_channel_id": "20",
            "public_updates_channel_id": "21", "safety_alerts_channel_id": "22"
        });
        let g: twilight_model::guild::Guild = serde_json::from_value(raw.clone()).unwrap();
        let through = brim_antinuke::more_of(
            &serde_json::to_value(&g).unwrap(),
            brim_antinuke::SETTINGS_MORE,
        );
        let direct = brim_antinuke::more_of(&raw, brim_antinuke::SETTINGS_MORE);
        assert_eq!(through, direct);
        assert_eq!(direct.len(), brim_antinuke::SETTINGS_MORE.len());
    }

    #[test]
    fn a_revert_that_waits_is_seen_until_it_has_the_lock() {
        let gid = Id::new(6_490_000_000 + u64::from(std::process::id()));
        assert!(!revert_waits(gid));
        let a = RevertWaits::new(gid);
        let b = RevertWaits::new(gid);
        drop(a);
        assert!(revert_waits(gid));
        drop(b);
        assert!(!revert_waits(gid));
    }

    #[test]
    fn a_restore_run_twice_adds_its_counts() {
        let mut all = Summary::default();
        all.roles.created = 1;
        let mut more = Summary {
            failed: 2,
            first_error: Some("role: x".into()),
            settings: true,
            yielded: true,
            ..Default::default()
        };
        more.roles.created = 2;
        more.channels.deleted = 1;
        all.add(more);
        assert_eq!(
            (all.roles.created, all.channels.deleted, all.failed),
            (3, 1, 2)
        );
        assert!(all.settings && !all.yielded);
        assert_eq!(all.first_error.as_deref(), Some("role: x"));
    }

    /// A role that was the Staff role gets no channel access back from a restore while it is no
    /// level role (it is no longer guarded); while it is the Staff role again, it does.
    #[tokio::test]
    async fn a_restore_sorts_a_server_nobody_sorted() {
        use crate::test_support::{Live, ME, T};
        let Some(t) = T::new(750).await else { return };
        let g = t.g(0).get();
        t.set(|m| {
            let mut l = Live::new(g, t.owner(), 0);
            // 20 is older than Brim, so it stands above.
            for id in [20u64, 30, 31, 32, 33] {
                let tags = match id {
                    30 => json!({"bot_id": ME.to_string()}),
                    _ => json!({}),
                };
                l.role(id, json!({"position": 1, "tags": tags}));
            }
            m.live.insert(g, l);
        });
        let places = || {
            let mut raw = HashMap::new();
            t.set(|m| {
                let id = |r: &serde_json::Value| r["id"].as_str().unwrap().parse().unwrap();
                let l = m.live[&g].roles.iter();
                raw = l
                    .map(|r| (id(r), r["position"].as_i64().unwrap()))
                    .collect();
            });
            raw
        };
        let now = |may| crate::make::Places {
            raw: places(),
            mine: vec![30],
            may,
        };
        let moved = [(33, true), (32, false), (31, false)];
        for made_only in [false, true] {
            // The second time they stand right, though the numbers of all roles changed.
            place_roles(&t.app, t.g(0), &now(8), &moved, made_only)
                .await
                .unwrap();
            assert_eq!(t.calls("PATCH /guilds/"), 1);
        }
        let want = [(g, 0), (31, 1), (32, 2), (33, 3), (30, 4), (20, 5)];
        assert_eq!(places(), HashMap::from(want));

        let moved = [(31, true), (32, false), (33, false)];
        for (may, say) in [
            (8, brim_core::roles::NO_ROOM),
            (0, brim_core::roles::NO_MANAGE),
        ] {
            t.set(|m| m.fail_writes = Some((0, 1, 403)));
            let r = place_roles(&t.app, t.g(0), &now(may), &moved, false).await;
            let mut s = Summary::default();
            s.count(r, ROLE_PLACES);
            let why = s.failures().unwrap();
            assert!(why.contains(say), "{why}");
        }
    }

    #[tokio::test]
    async fn a_layout_load_keeps_the_channel_access_of_bot_roles() {
        use crate::test_support::{Live, ME, T};
        let Some(t) = T::new(751).await else { return };
        let g = t.g(0).get();
        t.server_config(0, t.owner(), json!({})).await;
        t.set(|m| {
            let mut l = Live::new(g, t.owner(), 0);
            l.role(
                30,
                json!({"managed": true, "tags": {"bot_id": ME.to_string()}}),
            );
            let ow = json!({"id": "30", "type": 0, "allow": "1024", "deny": "0"});
            l.channel(
                40,
                json!({"name": "general", "permission_overwrites": [ow]}),
            );
            m.live.insert(g, l);
        });
        // The file lists no bot role and nothing for one.
        let image: Image = serde_json::from_value(json!({"guild": g, "name": "x", "roles": [],
            "channels": [{"id": 40, "name": "general", "kind": 0, "parent": null, "position": 0,
                "topic": "new", "nsfw": false, "overwrites": []}]}))
        .unwrap();
        load_layout(&t.app, t.g(0), &image, &HashSet::new(), false)
            .await
            .unwrap();
        t.set(|m| {
            let c = m.live[&g].named("general").unwrap();
            assert_eq!(c["topic"], "new");
            assert_eq!(c["permission_overwrites"][0]["id"], "30", "{c}");
        });
        t.cleanup().await;
    }

    #[tokio::test]
    async fn a_layout_load_moves_settings_and_keeps_quarantine_out() {
        use crate::test_support::{Live, T};
        let Some(t) = T::new(752).await else { return };
        let g = t.g(0).get();
        let an = json!({"antinuke": {"quarantine_role": "31"},
            "misc": {"enforce_quarantine_perms": true},
            "tickets": {"log_channel": "41"}});
        t.server_config(0, t.owner(), an).await;
        t.set(|m| {
            let mut l = Live::new(g, t.owner(), 0);
            l.role(31, json!({"name": "Quarantine", "position": 1}));
            m.live.insert(g, l);
        });
        // Channel 41 was deleted here: the load makes it again with a new id.
        let image: Image = serde_json::from_value(json!({"guild": g, "name": "x",
            "roles": [], "channels": [{"id": 41, "name": "ticket-log", "kind": 0,
                "parent": null, "position": 0, "topic": null, "nsfw": false,
                "overwrites": []}]}))
        .unwrap();
        let (_, map) = load_layout(&t.app, t.g(0), &image, &HashSet::new(), true)
            .await
            .unwrap();
        t.app.forget_cfg(g);
        let cfg = t.app.cfg(g).await.unwrap();
        assert_eq!(cfg.tickets.log_channel.map(|c| c.get()), Some(map[&41]));
        t.set(|m| {
            let c = m.live[&g].named("ticket-log").unwrap();
            let all = c["permission_overwrites"].as_array().unwrap();
            assert!(all.iter().any(|o| o["id"] == "31"), "{c}");
        });
        t.cleanup().await;
    }

    /// A webhook on the webhook whitelist stays, also when it is newer than the backup.
    #[tokio::test]
    async fn a_restore_keeps_a_whitelisted_webhook() {
        let Some(t) = crate::test_support::T::new(872).await else {
            return;
        };
        let cfg = serde_json::json!({"whitelist": {"webhooks": ["72"]}});
        t.server_config(0, t.owner(), cfg).await;
        let image = Image {
            webhooks: Some(vec![]),
            ..Default::default()
        };
        let filters = BackupsCfg {
            restore: true,
            delete_webhooks: true,
            restore_roles: false,
            delete_roles: false,
            restore_channels: false,
            delete_channels: false,
            ..Default::default()
        };
        restore(&t.app, t.g(0), &image, &HashSet::new(), Some(&filters))
            .await
            .unwrap();
        assert_eq!(t.calls("DELETE /webhooks/71"), 1);
        assert_eq!(t.calls("DELETE /webhooks/72"), 0);
        t.cleanup().await;
    }

    #[tokio::test]
    async fn a_restore_reads_each_overwrite_member_once() {
        let Some(t) = crate::test_support::T::new(125).await else {
            return;
        };
        let (g, user) = (t.g(0), t.base + 5);
        t.server_config(0, t.owner(), serde_json::json!({})).await;
        t.set(|m| {
            m.members.insert((g.get(), user), vec![]);
        });
        let targets = HashSet::from([user]);
        let (_, fates) = member_fates(&t.app, g, &targets).await.unwrap();
        assert_eq!(fates[&user], Some(false));
        assert_eq!(t.calls(&format!("GET /guilds/{g}/members/{user}")), 1);
        t.cleanup().await;
    }

    #[tokio::test]
    async fn a_restore_gives_a_former_staff_role_no_access() {
        let Some(t) = crate::test_support::T::new(972).await else {
            return;
        };
        let g = t.g(0);
        let gi = g.get() as i64;
        let ow = |target, is_role| OverwriteImg {
            target,
            is_role,
            allow: 1 << 10,
            deny: 0,
        };
        let image = Image {
            channels: vec![ChannelImg {
                more: Default::default(),
                id: t.base + 5,
                name: "staff-chat".into(),
                kind: 0,
                parent: None,
                position: 0,
                topic: None,
                nsfw: false,
                overwrites: vec![ow(1000, true), ow(11, true), ow(1000, false)],
            }],
            ..Default::default()
        };
        let at = |secs| DateTime::<Utc>::from_timestamp(secs, 0).unwrap();
        let before = at(1_000_000_000);
        brim_core::permits::was_staff_role(&t.app.pool, gi, 1000)
            .await
            .unwrap();
        let former = Former::of(&t.app.pool, gi).await.unwrap();
        let got = former.image(image.clone(), before);
        let targets: Vec<(u64, bool)> = got.channels[0]
            .overwrites
            .iter()
            .map(|o| (o.target, o.is_role))
            .collect();
        assert_eq!(
            targets,
            vec![(11, true), (1000, false)],
            "a member overwrite with the same id stays"
        );
        // An image taken after off holds access given later: it stays.
        assert_eq!(former.image(image.clone(), at(4_000_000_000)), image);
        // A ticket that staff closed does not come back; one that only lost its channel does.
        for (closed_by, kept) in [(Some(2_i64), 0), (None, 1)] {
            sqlx::query("INSERT INTO tickets (guild_id, number, user_id, channel_id, status, closed_by) VALUES ($1, 1, 2, $3, 'closed', $2)")
                .bind(gi)
                .bind(closed_by)
                .bind(image.channels[0].id as i64)
                .execute(&t.app.pool)
                .await
                .unwrap();
            let now = Former::of(&t.app.pool, gi).await.unwrap();
            assert_eq!(now.image(image.clone(), before).channels.len(), kept);
            sqlx::query("DELETE FROM tickets WHERE guild_id = $1")
                .bind(gi)
                .execute(&t.app.pool)
                .await
                .unwrap();
        }
        // The Staff role again, or a permit role now: guarded, so it keeps its access.
        sqlx::query(
            "INSERT INTO level_roles (guild_id, level, role_id) VALUES ($1, 'staff', 1000)",
        )
        .bind(gi)
        .execute(&t.app.pool)
        .await
        .unwrap();
        assert_eq!(
            Former::of(&t.app.pool, gi)
                .await
                .unwrap()
                .image(image.clone(), before),
            image
        );
        for q in [
            "DELETE FROM level_roles WHERE guild_id = $1",
            "DELETE FROM former_staff_roles WHERE guild_id = $1",
        ] {
            sqlx::query(q).bind(gi).execute(&t.app.pool).await.unwrap();
        }
        t.cleanup().await;
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres. A backup during panic, a person's or
    /// an automatic one, is refused before anything is saved or deleted.
    #[tokio::test]
    async fn no_backup_by_hand_during_panic() {
        let Some(t) = crate::test_support::T::new(971).await else {
            return;
        };
        t.server_config(
            0,
            t.owner(),
            serde_json::json!({"backups": {"enabled": true}}),
        )
        .await;
        let g = t.g(0).get();
        t.app.panic_runs.lock().unwrap().insert(
            g,
            crate::app::PanicRun {
                lock_mod_commands: false,
                starting: 0,
            },
        );
        let e = save(&t.app, t.g(0), Some(7)).await.unwrap_err();
        assert!(e.to_string().contains("panic"), "{e}");
        assert!(save(&t.app, t.g(0), None).await.is_err(), "automatic too");
        t.app.panic_runs.lock().unwrap().remove(&g);
        t.cleanup().await;
    }

    /// A backup during an auto slowmode saves the channel's own slowmode: a load must not make the
    /// one that Auto Mod set permanent. A value that staff set meanwhile is kept.
    #[tokio::test]
    async fn a_backup_saves_the_slowmode_from_before_the_flood() {
        let Some(t) = crate::test_support::T::new(323).await else {
            return;
        };
        let cfg = serde_json::json!({"backups": {"enabled": true}});
        t.server_config(0, t.owner(), cfg).await;
        let (gid, a, b) = (t.g(0), t.base + 21, t.base + 22);
        t.exec("DELETE FROM auto_slowmode WHERE guild_id = $1")
            .await;
        t.exec(
            "INSERT INTO auto_slowmode (channel_id, guild_id, prior_secs, set_secs)
             VALUES ($1 + 21, $1, 5, 30), ($1 + 22, $1, 5, 30)",
        )
        .await;
        t.set(|m| {
            let ch = |id: u64, secs: u64| {
                serde_json::json!({"id": id.to_string(), "name": "c", "type": 0, "position": 0,
                    "permission_overwrites": [], "rate_limit_per_user": secs})
            };
            m.channels
                .insert(gid.get(), serde_json::json!([ch(a, 30), ch(b, 60)]));
        });
        save(&t.app, gid, Some(7)).await.unwrap();
        let Json(image): Json<Image> =
            sqlx::query_scalar("SELECT image FROM backups WHERE guild_id = $1")
                .bind(gid.get() as i64)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        let slow = |id: u64| {
            let c = image.channels.iter().find(|c| c.id == id).unwrap();
            c.more["rate_limit_per_user"].as_i64()
        };
        assert_eq!((slow(a), slow(b)), (Some(5), Some(60)));
        t.exec("DELETE FROM auto_slowmode WHERE guild_id = $1")
            .await;
        t.exec("DELETE FROM backups WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    /// The reads come before the row lock: a burst of new channels once held every database
    /// connection on the lock while its holder waited for one.
    #[tokio::test]
    async fn a_new_role_is_read_before_the_backup_row_is_locked() {
        let Some(t) = crate::test_support::T::new(33).await else {
            return;
        };
        let cfg = serde_json::json!({"backups": {"enabled": true}});
        t.server_config(0, t.owner(), cfg).await;
        let (gid, role) = (t.g(0), t.base + 31);
        t.exec("DELETE FROM backups WHERE guild_id = $1").await;
        save(&t.app, gid, Some(7)).await.unwrap();
        t.set(|m| {
            m.roles.insert(gid.get(), vec![(role, false, 0, 1)]);
        });
        let before = t.calls("/roles");
        let mut held = t.app.pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM backups WHERE guild_id = $1 FOR UPDATE")
            .bind(gid.get() as i64)
            .execute(&mut *held)
            .await
            .unwrap();
        let actor = Id::new(t.owner());
        let add = track_created(&t.app, gid, Action::RoleCreate, role, actor);
        let read = async {
            for _ in 0..200 {
                if t.calls("/roles") > before {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            let read = t.calls("/roles") > before;
            held.rollback().await.unwrap();
            read
        };
        let (added, read) = tokio::join!(add, read);
        added.unwrap();
        assert!(read, "the role is read while the row is still locked");
        let Json(image): Json<Image> =
            sqlx::query_scalar("SELECT image FROM backups WHERE guild_id = $1")
                .bind(gid.get() as i64)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert!(image.roles.iter().any(|r| r.id == role));
        t.exec("DELETE FROM backups WHERE guild_id = $1").await;
        t.cleanup().await;
    }

    /// A panic that starts while a full load runs stops the load before its next step, so the load
    /// cannot write back the permissions panic just locked (found by the 11-18 security pass).
    #[tokio::test]
    async fn a_full_load_stops_when_panic_or_a_nuke_revert_starts() {
        let Some(t) = crate::test_support::T::new(996).await else {
            return;
        };
        t.server_config(0, t.owner(), serde_json::json!({})).await;
        let g = t.g(0).get();
        let image: Image = serde_json::from_value(serde_json::json!({"guild": g, "name": "x",
            "roles": [{"id": 5, "name": "open", "color": 0, "permissions": 2048, "position": 1,
                "hoist": false, "mentionable": false, "managed": false}],
            "channels": []}))
        .unwrap();
        for nuke in [false, true] {
            if nuke {
                t.app.nuke_runs.lock().unwrap().insert((g, 77), (1, false));
            } else {
                let run = crate::app::PanicRun {
                    lock_mod_commands: false,
                    starting: 0,
                };
                t.app.panic_runs.lock().unwrap().insert(g, run);
            }
            let sum = restore(&t.app, t.g(0), &image, &HashSet::new(), None)
                .await
                .unwrap();
            t.app.panic_runs.lock().unwrap().remove(&g);
            t.app.nuke_runs.lock().unwrap().clear();
            let made = t.calls(&format!("POST /guilds/{g}/roles"));
            assert_eq!(made, 0, "no role made (nuke run: {nuke})");
            let why = sum.failures().unwrap_or_default();
            assert!(sum.halted && why.contains("restore stopped"), "{why}");
        }
        t.cleanup().await;
    }

    #[test]
    fn filters_drop_creates_and_deletes_only() {
        let role = RoleImg {
            more: Default::default(),
            id: 1,
            name: "a".into(),
            color: 0,
            permissions: 0,
            position: 1,
            hoist: false,
            mentionable: false,
            managed: false,
            bot: false,
        };
        let mut p = Plan {
            roles: vec![
                Change::Create(role.clone()),
                Change::Update { live: 1, to: role },
                Change::Delete(2),
            ],
            channels: vec![Change::Delete(3)],
            ..Default::default()
        };
        let f = BackupsCfg {
            restore_roles: false,
            delete_channels: false,
            ..Default::default()
        };
        apply_filters(&mut p, &f);
        assert_eq!(p.roles.len(), 2);
        assert!(matches!(p.roles[0], Change::Update { .. }));
        assert!(p.channels.is_empty());
    }

    /// B11: a nuke revert moves only the roles it made; a full load puts every role in order.
    #[test]
    fn a_revert_moves_only_the_roles_it_made() {
        let role = |id, position| RoleImg {
            more: Default::default(),
            id,
            name: String::new(),
            color: 0,
            permissions: 0,
            position,
            hoist: false,
            mentionable: false,
            managed: false,
            bot: false,
        };
        let image = Image {
            roles: vec![role(1, 5), role(2, 4), role(3, 3), role(4, 2)],
            ..Default::default()
        };
        // 1, 3 and 4 are live (staff put 4 on top since); role 2 was deleted and made again as 20.
        let live = Image {
            roles: vec![role(4, 3), role(1, 2), role(3, 1)],
            ..Default::default()
        };
        let map = HashMap::from([(1, 1), (2, 20), (3, 3), (4, 4)]);
        let moved = |made_only| {
            let list = role_order(&image, &live, &map, made_only);
            wanted_roles(&[4, 1, 3, 20], &list, made_only)
        };
        assert_eq!(moved(true), [4, 1, 20, 3]);
        assert_eq!(moved(false), [1, 20, 3, 4]);
        // Nothing made: nothing to place.
        let same = HashMap::from([(1, 1)]);
        assert!(role_order(&image, &live, &same, true).is_empty());
        // A role above Brim's is not in `now`: Discord would refuse it.
        assert_eq!(
            wanted_roles(&[3, 20], &role_order(&image, &live, &map, false), false),
            [20, 3]
        );
    }

    #[test]
    fn a_deleted_object_comes_from_the_newest_image_that_has_it() {
        // Administrator (1 << 3) and Send Messages (1 << 11).
        let role = |id, name: &str| RoleImg {
            more: Default::default(),
            id,
            name: name.into(),
            color: 0,
            permissions: (1 << 3) | if id == 2 { 1 << 11 } else { 0 },
            position: 1,
            hoist: false,
            mentionable: false,
            managed: false,
            bot: false,
        };
        let img = |roles| Image {
            roles,
            ..Default::default()
        };
        // Newest first: role 1 is in the newest image, role 2 only in the older ones.
        let images = vec![
            img(vec![role(1, "new")]),
            img(vec![role(1, "old"), role(2, "mid")]),
            img(vec![role(2, "oldest"), role(3, "not asked")]),
        ];
        let (got, stripped) =
            newest_with(images.clone().into_iter(), &HashSet::from([1, 2]), &[]).unwrap();
        let names: Vec<_> = got.roles.iter().map(|r| (r.id, r.name.as_str())).collect();
        assert_eq!(names, [(1, "new"), (2, "mid")]);
        // Role 2 came from an older image: Administrator is gone, Send Messages stays.
        assert_eq!(got.roles[1].permissions, 1 << 11);
        assert_eq!(stripped, HashSet::from([2]));
        assert_eq!(
            got.roles[0].permissions,
            1 << 3,
            "the newest image keeps its perms"
        );
        // A staff permit role keeps Mention @everyone, and loses the rest.
        let mut images = images;
        images[1].roles[1].permissions = (1 << 17) | (1 << 3);
        let (got, _) = newest_with(images.into_iter(), &HashSet::from([2]), &[2]).unwrap();
        assert_eq!(got.roles[1].permissions, 1 << 17);
        assert!(newest_with(std::iter::empty(), &HashSet::from([1]), &[]).is_none());
        // A channel from an older image loses dangerous overwrite allows, keeps the rest.
        let ow = OverwriteImg {
            target: 9,
            is_role: true,
            allow: (1 << 13) | (1 << 11), // Manage Messages, Send Messages
            deny: 0,
        };
        let chan = ChannelImg {
            more: Default::default(),
            id: 5,
            name: "c".into(),
            kind: 0,
            parent: None,
            position: 0,
            topic: None,
            nsfw: false,
            overwrites: vec![ow],
        };
        let older = Image {
            channels: vec![chan],
            ..Default::default()
        };
        let (got, stripped) = newest_with(
            [Image::default(), older].into_iter(),
            &HashSet::from([5]),
            &[],
        )
        .unwrap();
        assert_eq!(got.channels[0].overwrites[0].allow, 1 << 11);
        assert_eq!(stripped, HashSet::from([5]));
    }

    #[test]
    fn a_restore_drops_a_quarantined_members_overwrite_and_strips_the_rest() {
        let ow = |target, is_role| OverwriteImg {
            target,
            is_role,
            allow: (1 << 29) | (1 << 10), // Manage Webhooks, View Channel
            deny: 0,
        };
        // 7 is quarantined, 8 a plain member, 9 immune, 10 not listed (unknown).
        let fates = HashMap::from([(7, None), (8, Some(false)), (9, Some(true))]);
        let got = guard_members(
            vec![
                ow(1, true),
                ow(7, false),
                ow(8, false),
                ow(9, false),
                ow(10, false),
            ],
            &fates,
        );
        let view = 1 << 10;
        assert_eq!(
            got.iter().map(|o| (o.target, o.allow)).collect::<Vec<_>>(),
            [
                (1, (1 << 29) | view),
                (8, view),
                (9, (1 << 29) | view),
                (10, view)
            ]
        );
    }

    #[test]
    fn info_counts_categories_apart() {
        let ch = |id, kind| ChannelImg {
            more: Default::default(),
            id,
            name: "c".into(),
            kind,
            parent: None,
            position: 0,
            topic: None,
            nsfw: false,
            overwrites: vec![],
        };
        let img = Image {
            channels: vec![ch(1, 4), ch(2, 0), ch(3, 2)],
            webhooks: Some(vec![]),
            ..Default::default()
        };
        let t = info_text("abc123", 10, None, &img, None);
        assert!(t.contains("Backup `abc123`") && t.contains("Taken by Brim <t:10:R>"));
        assert!(
            t.contains("Roles: 0 · Channels: 2 · Categories: 1 · Webhooks: 0 · Server settings: ")
        );
    }

    /// D10: load and clear need owner level plus a fresh 2FA, and load is refused in panic.
    #[tokio::test]
    async fn load_and_clear_need_an_owner_with_2fa_and_no_panic() {
        use crate::{commands::backup_cmd, slash::BackupCmd, test_support::T};
        use brim_core::permits::Level;
        let Some(t) = T::new(200).await else { return };
        let (g, user) = (t.g(0), Id::new(t.base + 1));
        t.server_config(
            0,
            t.owner(),
            serde_json::json!({"backups": {"enabled": true}}),
        )
        .await;
        t.exec("DELETE FROM backups WHERE guild_id = $1").await;
        t.exec(r#"INSERT INTO backups (guild_id, image, code) VALUES ($1, '{"guild": 0, "name": "x", "roles": [], "channels": []}', 'h3load')"#).await;
        let custom = Level::Custom {
            rank: 1,
            perms: vec!["backups".into()],
            whitelist: vec![],
            limits: Default::default(),
        };
        let clear = || BackupCmd::Clear;
        let load = |confirm| BackupCmd::Load {
            id: "h3load".into(),
            confirm,
        };
        let run = |l: Level, c| {
            let app = &t.app;
            async move { backup_cmd(app, g, (user, &l), c).await.unwrap().text }
        };
        assert!(run(custom.clone(), clear())
            .await
            .starts_with("Only the owner"));
        assert!(run(custom.clone(), load(true))
            .await
            .starts_with("Only the owner"));
        assert!(run(Level::ExtraOwner, clear()).await.contains("needs 2FA"));
        t.exec("INSERT INTO dash_session (id, user_id, username, access_token, csrf, step_up_until, expires_at, step_up_guild) VALUES ('h3-' || $1::text, $1 + 1, 'o', 'x', 'x', now() + interval '5 minutes', now() + interval '1 day', $1)").await;
        t.app.panic_runs.lock().unwrap().insert(
            g.get(),
            crate::app::PanicRun {
                lock_mod_commands: false,
                starting: 0,
            },
        );
        assert!(run(Level::ExtraOwner, load(true))
            .await
            .starts_with("Cannot load a backup while"));
        // A backup delete is a clear one at a time (S-h3 2): the same bar.
        let delete = || BackupCmd::Delete {
            id: "h3load".into(),
        };
        assert!(run(Level::ExtraOwner, delete())
            .await
            .starts_with("Cannot delete backups while"));
        assert!(run(Level::ExtraOwner, clear())
            .await
            .starts_with("Cannot delete backups while"));
        t.app.panic_runs.lock().unwrap().clear();
        assert!(run(custom.clone(), delete())
            .await
            .starts_with("Only the owner"));
        t.exec("UPDATE dash_session SET step_up_until = now() - interval '1 minute' WHERE id = 'h3-' || $1::text").await;
        assert!(run(Level::Owner, delete()).await.contains("needs 2FA"));
        // security review: a step-up done for another server does not count here.
        t.exec("UPDATE dash_session SET step_up_until = now() + interval '5 minutes', step_up_guild = $1 + 1 WHERE id = 'h3-' || $1::text").await;
        assert!(run(Level::Owner, delete()).await.contains("needs 2FA"));
        t.exec("UPDATE dash_session SET step_up_guild = $1 WHERE id = 'h3-' || $1::text")
            .await;
        assert_eq!(run(Level::Owner, delete()).await, "Deleted backup `h3load`");
        assert_eq!(run(Level::Owner, clear()).await, "Deleted all backups");
        t.exec("DELETE FROM backups WHERE guild_id = $1").await;
    }
}
