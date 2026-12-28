//! Server layout export: the file of `brim_core::layout_file`, made from a fresh read of the
//! server. Owner and Extra Owner only. The import is a bot job, as a backup load is.
use crate::{
    access::Level,
    api::{log_by, require, Res},
    auth::Sess,
    ops, store, ApiError, AppState,
};
use axum::{
    extract::{Path, Query, State},
    routing::{get, post},
    Json, Router,
};
use brim_antinuke::{describe, plan, Change};
use brim_core::{
    layout_file::{self, LayoutFile},
    push::{access::ADMINISTRATOR, channels::normalized, layout::settings_of},
};
use serde::Deserialize;
use serde_json::{json, Value};

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/guilds/{guild}/layout-file", get(export))
        .route("/api/guilds/{guild}/layout-file/preview", post(preview))
        .route("/api/guilds/{guild}/layout-file/import", post(import))
        .route("/api/guilds/{guild}/layout-file/state", get(state))
}

#[derive(Deserialize)]
struct Parts {
    /// Brim's settings and saved messages (on by default on the page).
    #[serde(default)]
    settings: bool,
    /// The server's emojis, stickers and soundboard sounds (off by default on the page).
    #[serde(default)]
    emojis: bool,
    #[serde(default)]
    stickers: bool,
    #[serde(default)]
    sounds: bool,
}

async fn export(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Query(p): Query<Parts>,
) -> Res {
    require(&st, &s, guild, Level::Owner, false).await?;
    let (_, config) = store::current(&st.db, guild).await?;
    let l = ops::live(&st, guild, &config).await?;
    let mut image = brim_antinuke::Image {
        name: l.guild["name"].as_str().unwrap_or_default().into(),
        settings: Some(settings_of(&l.guild)),
        channels: normalized(l.image.channels.clone()),
        ..l.image.clone()
    };
    let short = brim_core::push::layout::short_lived(&st.db, guild).await?;
    // Counted now: the step below takes the temporary voice channels out itself.
    let short_here = image
        .channels
        .iter()
        .filter(|c| short.contains(&c.id))
        .count();
    // Never the state of a lock or of Auto Mod's slowmode: a load would make it permanent.
    if !brim_core::push::live::backup_image(&st.db, guild, &mut image).await? {
        let why = brim_core::protect::why(&st.db, guild).await?;
        return Err(ApiError::BadRequest(why.map_or_else(
            || "Brim could not export the layout. Try again.".into(),
            brim_core::protect::refusal,
        )));
    }
    // The server icon goes in as a picture, not as a hash of this server.
    if let Some(s) = image.settings.as_mut() {
        s.icon = None;
    }
    let mut file = layout_file::shape(image, &short, !brim_is_admin(&l.roles, guild, l.setup.bot));
    file.left_out.short_lived_channels = short_here;
    file.pictures = pictures(&st, guild, &l.guild, &l.roles, &file).await;
    file.extras = extras(&st, guild, &l.guild, &p, &layout_file::ids(&file.image)).await?;
    if p.settings {
        file.settings = Some(layout_file::settings_part(
            config.clone(),
            &layout_file::ids(&file.image),
        ));
        file.messages = Some(crate::embeds::export_list(&st.db, guild).await?);
    }
    log_by(&st, &s, guild, &config, None, "exported the server layout").await;
    Ok(Json(
        serde_json::to_value(&file).map_err(|e| ApiError::Internal(e.into()))?,
    ))
}

/// Brim holds Administrator: through its own role or @everyone. Without it Discord hides the
/// channels Brim cannot view, so the file may miss them.
fn brim_is_admin(roles: &Value, guild: i64, bot: u64) -> bool {
    roles.as_array().into_iter().flatten().any(|r| {
        let own = r["tags"]["bot_id"].as_str() == Some(&bot.to_string())
            || r["id"].as_str() == Some(&guild.to_string());
        let perms: u64 = r["permissions"]
            .as_str()
            .and_then(|p| p.parse().ok())
            .unwrap_or(0);
        own && perms & ADMINISTRATOR != 0
    })
}

/// The pictures of the kept roles and the server, from Discord's CDN. A picture that does not
/// download is left out and logged; the rest of the file still goes.
async fn pictures(
    st: &AppState,
    guild: i64,
    g: &Value,
    roles: &Value,
    file: &LayoutFile,
) -> layout_file::Pictures {
    use brim_automod::discord_api::picture_data_uri;
    let http = &st.discord.http;
    let get = |kind: &'static str, id: u64, hash: Option<String>| async move {
        let hash = hash?;
        match picture_data_uri(http, kind, id, &hash).await {
            Ok(uri) => Some(uri),
            Err(e) => {
                tracing::warn!("layout file: {kind} picture not read: {e:#}");
                None
            }
        }
    };
    let hash = |v: &Value, k: &str| v[k].as_str().map(String::from);
    let mut out = layout_file::Pictures {
        icon: get("icons", guild as u64, hash(g, "icon")).await,
        banner: get("banners", guild as u64, hash(g, "banner")).await,
        splash: get("splashes", guild as u64, hash(g, "splash")).await,
        ..Default::default()
    };
    let kept: std::collections::HashSet<u64> = file.image.roles.iter().map(|r| r.id).collect();
    for r in roles.as_array().into_iter().flatten() {
        let id: u64 = r["id"].as_str().and_then(|i| i.parse().ok()).unwrap_or(0);
        if kept.contains(&id) {
            if let Some(uri) = get("role-icons", id, hash(r, "icon")).await {
                out.roles.insert(id.to_string(), uri);
            }
        }
    }
    out
}

/// The emojis, stickers and sounds the export asked for. Ones Discord manages (from an
/// integration) and ones whose file does not download are left out.
async fn extras(
    st: &AppState,
    guild: i64,
    g: &Value,
    p: &Parts,
    layout: &std::collections::HashSet<u64>,
) -> Result<layout_file::Extras, ApiError> {
    use brim_automod::discord_api::{item_data_uri, Item};
    let http = &st.discord.http;
    let get = |item: Item, id: &Value| {
        let id: Option<u64> = id.as_str().and_then(|i| i.parse().ok());
        async move {
            let id = id?;
            match item_data_uri(http, item, id).await {
                Ok(uri) => Some(uri),
                Err(e) => {
                    tracing::warn!("layout file: {item:?} not read: {e:#}");
                    None
                }
            }
        }
    };
    let text = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().to_string();
    let mut out = layout_file::Extras::default();
    if p.emojis {
        for e in g["emojis"].as_array().into_iter().flatten() {
            if e["managed"].as_bool() == Some(true) {
                continue;
            }
            let animated = e["animated"].as_bool() == Some(true);
            let Some(data) = get(Item::Emoji { animated }, &e["id"]).await else {
                continue;
            };
            let roles = e["roles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .filter(|r| r.parse().is_ok_and(|r| layout.contains(&r)))
                .map(String::from)
                .collect();
            out.emojis.push(layout_file::EmojiItem {
                id: text(e, "id"),
                name: text(e, "name"),
                roles,
                data,
            });
        }
    }
    if p.stickers {
        for s in g["stickers"].as_array().into_iter().flatten() {
            // 1 PNG, 2 APNG, 4 GIF; 3 (Lottie) is for Discord's own stickers only.
            let gif = match s["format_type"].as_u64() {
                Some(1 | 2) => false,
                Some(4) => true,
                _ => continue,
            };
            let Some(data) = get(Item::Sticker { gif }, &s["id"]).await else {
                continue;
            };
            out.stickers.push(layout_file::StickerItem {
                name: text(s, "name"),
                description: text(s, "description"),
                tags: text(s, "tags"),
                data,
            });
        }
    }
    if p.sounds {
        let all = st
            .discord
            .get_json(&format!("/guilds/{guild}/soundboard-sounds"))
            .await?
            .unwrap_or_default();
        for s in all["items"].as_array().into_iter().flatten() {
            let Some(data) = get(Item::Sound, &s["sound_id"]).await else {
                continue;
            };
            out.sounds.push(layout_file::SoundItem {
                name: text(s, "name"),
                volume: s["volume"].as_f64().unwrap_or(1.0),
                emoji_id: s["emoji_id"].as_str().map(String::from),
                emoji_name: s["emoji_name"].as_str().map(String::from),
                data,
            });
        }
    }
    Ok(out)
}

#[derive(Deserialize)]
struct Load {
    file: LayoutFile,
    /// "add" (default) or "match".
    #[serde(default)]
    mode: String,
    /// Brim's settings and saved messages of the file.
    #[serde(default)]
    settings: bool,
}

impl Load {
    fn add_only(&self) -> bool {
        self.mode != "match"
    }
}

/// Plain names of the server features a file can need.
fn feature_text(f: &str) -> &'static str {
    match f {
        "ENHANCED_ROLE_COLORS" => "gradient role colours (they become plain colours)",
        "ROLE_ICONS" => "role icons and emojis (boost level 2)",
        "COMMUNITY" => {
            "Community (announcement and stage channels become text channels or are left out)"
        }
        "BANNER" => "a server banner (boost level 2)",
        _ => "an invite background (boost level 1)",
    }
}

/// What a load of `b` would do here, and what stops it or is lost. One read for the preview and
/// the import, so the import never does more than the preview showed.
async fn plan_load(st: &AppState, guild: i64, b: &Load) -> Result<Value, ApiError> {
    layout_file::check(&b.file).map_err(ApiError::BadRequest)?;
    let (_, config) = store::current(&st.db, guild).await?;
    let l = ops::live(st, guild, &config).await?;
    let short = brim_core::push::layout::short_lived(&st.db, guild).await?;
    let mut live = l.image.clone();
    live.channels.retain(|c| !short.contains(&c.id));
    let keep = brim_core::sections::restore_keep(&st.db, guild, &config).await?;
    let mut p = plan(&b.file.image, &live, &keep, false);
    if b.add_only() {
        p.roles.retain(|c| !matches!(c, Change::Delete(_)));
        p.channels.retain(|c| !matches!(c, Change::Delete(_)));
    }
    let mut lines = describe(&p, &live);
    let everyone = |i: &brim_antinuke::Image| {
        i.roles
            .iter()
            .find(|r| r.id == i.guild)
            .map(|r| r.permissions)
    };
    if everyone(&b.file.image) != everyone(&live) {
        lines.push("~ role @everyone".into());
    }
    let pics = &b.file.pictures;
    if !pics.roles.is_empty() {
        lines.push(format!("~ {} role icons", pics.roles.len()));
    }
    if pics.icon.is_some() || pics.banner.is_some() || pics.splash.is_some() {
        lines.push("~ server pictures".into());
    }
    let mut warnings = vec![];
    let x = &b.file.extras;
    if !x.is_empty() {
        let sounds = st
            .discord
            .get_json(&format!("/guilds/{guild}/soundboard-sounds"))
            .await?
            .unwrap_or_default();
        let have = layout_file::Have::of(&l.guild, &sounds);
        let tier = l.guild["premium_tier"].as_u64().unwrap_or(0);
        let e = layout_file::extras_plan(x, &have, tier);
        for (n, one, many) in [
            (e.emojis.len(), "emoji", "emojis"),
            (e.stickers.len(), "sticker", "stickers"),
            (e.sounds.len(), "soundboard sound", "soundboard sounds"),
        ] {
            if n > 0 {
                lines.push(format!("+ {n} {}", if n == 1 { one } else { many }));
            }
        }
        if e.same_name > 0 {
            lines.push(format!(
                "= {} already here with the same name (emojis, stickers or sounds)",
                e.same_name
            ));
        }
        if e.no_room > 0 {
            warnings.push(format!(
                "This server has no room for {} of the emojis, stickers or sounds at its boost level. They are left out.",
                e.no_room
            ));
        }
    }
    if !brim_is_admin(&l.roles, guild, l.setup.bot) {
        warnings.push("Brim has no Administrator here, so it cannot give every permission in the file. Give Brim's role Administrator first.".to_string());
    }
    let have: Vec<&str> = l.guild["features"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    for f in layout_file::needs(&b.file)
        .into_iter()
        .filter(|f| !have.contains(f))
    {
        warnings.push(format!("This server has no {}.", feature_text(f)));
    }
    fn count<T>(c: &[Change<T>]) -> (usize, usize) {
        let n = |f: fn(&Change<T>) -> bool| c.iter().filter(|c| f(c)).count();
        (
            n(|c| matches!(c, Change::Create(_))),
            n(|c| matches!(c, Change::Delete(_))),
        )
    }
    let ((rm, rg), (cm, cg)) = (count(&p.roles), count(&p.channels));
    let roles_after = live.roles.len() + rm - rg;
    let chans_after = live.channels.len() + cm - cg;
    let mut blocked = None;
    if roles_after > layout_file::MAX_ROLES || chans_after > layout_file::MAX_CHANNELS {
        blocked = Some(format!("After the load the server would have {roles_after} roles and {chans_after} channels; Discord allows {} and {}.", layout_file::MAX_ROLES, layout_file::MAX_CHANNELS));
    }
    if let Some(why) = brim_core::protect::why(&st.db, guild).await? {
        blocked = Some(brim_core::protect::refusal(why));
    } else if crate::recovery::channel_lock(&st.db, guild).await? {
        blocked = Some("A channel is locked. Unlock it before loading a layout.".into());
    }
    // A server that never set Backups (a new one) still gets the undo backup; one that turned
    // Backups off does not, so the load waits.
    let off = config.get("backups").is_some_and(|v| {
        serde_json::from_value::<brim_core::sections::BackupsCfg>(v.clone())
            .is_ok_and(|c| !c.enabled)
    });
    if off {
        blocked = Some(
            "Turn on Backups first: Brim makes a backup before the load, so it can be undone."
                .into(),
        );
    }
    // Brim's settings: each section goes through the checks of a save.
    let mut sections = 0;
    if let (true, Some(part)) = (
        b.settings,
        b.file.settings.as_ref().and_then(Value::as_object),
    ) {
        for (sec, v) in part {
            if !crate::access::SECTIONS.contains(&sec.as_str()) {
                continue;
            }
            let mut v = v.clone();
            if let Err(e) = crate::api::prepare_value(sec, &mut v, &config[sec]) {
                blocked = Some(format!(
                    "The file's Brim settings for {sec} are not valid: {e:?}"
                ));
            }
            sections += 1;
        }
    }
    Ok(json!({
        "lines": lines,
        "warnings": warnings,
        "blocked": blocked,
        "sections": sections,
        "messages": b.file.messages.as_ref().filter(|_| b.settings).and_then(Value::as_array).map_or(0, Vec::len),
        "left_out": b.file.left_out,
    }))
}

async fn preview(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Load>,
) -> Res {
    require(&st, &s, guild, Level::Owner, false).await?;
    Ok(Json(plan_load(&st, guild, &b).await?))
}

/// Whether the job of the server's layout load (`$1`) still waits or runs. A job that was dropped,
/// given up or undone leaves the state of its load behind, which must not block the next file. An
/// undone job that is still running (its lease is renewed) counts.
const LOAD_WAITS: &str = "EXISTS (SELECT 1 FROM scheduled_jobs WHERE guild_id = $1
    AND kind = 'backup_load' AND payload->>'layout' = 'true' AND (NOT undone OR locked_until >= now()))";

/// Stores the file of a load. False while another one waits or runs.
async fn keep_file(
    db: &mut sqlx::PgConnection,
    guild: i64,
    file: &Value,
    mode: &str,
    parts: &Value,
) -> sqlx::Result<bool> {
    // Two at once: the second waits here and then sees the job of the first.
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('layout_imports:' || $1::text, 0))")
        .bind(guild)
        .execute(&mut *db)
        .await?;
    let done = sqlx::query(sqlx::AssertSqlSafe(format!(
        "INSERT INTO layout_imports (guild_id, file, mode, parts, state) VALUES ($1, $2, $3, $4, 'queued')
         ON CONFLICT (guild_id) DO UPDATE SET file = $2, mode = $3, parts = $4, state = 'queued',
           backup_id = NULL, report = NULL, created_at = now()
         WHERE layout_imports.state NOT IN ('queued', 'running') OR NOT {LOAD_WAITS}"
    )))
    .bind(guild)
    .bind(file)
    .bind(mode)
    .bind(parts)
    .execute(db)
    .await?;
    Ok(done.rows_affected() == 1)
}

/// Stores the file and queues the load. Owner or Extra Owner with a fresh 2FA, as a backup load.
async fn import(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<Load>,
) -> Res {
    require(&st, &s, guild, Level::Owner, true).await?;
    let p = plan_load(&st, guild, &b).await?;
    if let Some(why) = p["blocked"].as_str() {
        return Err(ApiError::BadRequest(why.into()));
    }
    let mut messages = Value::Null;
    if let (true, Some(list)) = (b.settings, &b.file.messages) {
        messages = crate::embeds::import_list(&st, &s, guild, list, true).await?;
    }
    let mut tx = st.db.begin().await?;
    let mode = if b.add_only() { "add" } else { "match" };
    let file = serde_json::to_value(&b.file).map_err(anyhow::Error::from)?;
    let parts = json!({"settings": b.settings});
    let stored = keep_file(&mut tx, guild, &file, mode, &parts).await?;
    if !stored {
        return Err(ApiError::Busy("A layout file is already loading"));
    }
    brim_core::jobs::enqueue(
        &mut *tx,
        guild,
        "backup_load",
        json!({"layout": true, "by": s.user_id}),
        chrono::Utc::now().timestamp(),
    )
    .await?;
    tx.commit().await?;
    let (_, config) = store::current(&st.db, guild).await?;
    log_by(&st, &s, guild, &config, None, "loaded a server layout file").await;
    Ok(Json(json!({"queued": true, "messages": messages})))
}

/// The last load: queued, running, done or failed, and its report.
async fn state(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    require(&st, &s, guild, Level::Owner, false).await?;
    Ok(Json(last_load(&st.db, guild).await?))
}

async fn last_load(db: &sqlx::PgPool, guild: i64) -> sqlx::Result<Value> {
    let row: Option<(String, Option<Value>, bool)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT state, report, {LOAD_WAITS} FROM layout_imports WHERE guild_id = $1"
    )))
    .bind(guild)
    .fetch_optional(db)
    .await?;
    Ok(match row {
        Some((state, _, false)) if state == "queued" => {
            json!({"state": "failed", "report": {"error": "it did not start. The Server log may say why."}})
        }
        Some((state, _, false)) if state == "running" => {
            json!({"state": "failed", "report": {"error": "Brim cannot tell if it was finished. Look at the server before you load the file again."}})
        }
        Some((state, report, _)) => json!({"state": state, "report": report}),
        None => json!({"state": null}),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn brim_counts_as_admin_only_through_its_own_role_or_everyone() {
        let roles = |own: u64, everyone: u64, other: u64| {
            json!([
                {"id": "1", "permissions": everyone.to_string()},
                {"id": "5", "permissions": own.to_string(), "tags": {"bot_id": "9"}},
                {"id": "6", "permissions": other.to_string(), "tags": {"bot_id": "7"}},
            ])
        };
        assert!(brim_is_admin(&roles(8, 0, 0), 1, 9));
        assert!(brim_is_admin(&roles(0, 8, 0), 1, 9));
        // Another bot's Administrator does not count.
        assert!(!brim_is_admin(&roles(1024, 0, 8), 1, 9));
    }

    /// The export never holds what a lock or Auto Mod's slowmode set for a time, and there is
    /// no file while Brim protects the server.
    #[tokio::test]
    async fn an_export_has_no_lock_and_no_automatic_slowmode() {
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_703_000_000).await else {
            return;
        };
        // One channel, with an id no other server has (it is the key of `auto_slowmode`).
        let ch = g + 1;
        let app = Router::new().fallback(move |uri: axum::http::Uri| async move {
            let body = match uri.path().rsplit('/').next() {
                Some("roles") => json!([{"id": g.to_string(), "name": "@everyone",
                    "permissions": "0", "position": 0}]),
                Some("channels") => {
                    json!([{"id": ch.to_string(), "type": 0, "name": "a", "position": 0,
                    "rate_limit_per_user": 30, "permission_overwrites": [
                        {"id": g.to_string(), "type": 0, "allow": "0", "deny": "2048"}]},
                    {"id": (ch + 1).to_string(), "type": 2, "name": "temp", "position": 1}])
                }
                Some("@me") => json!({"id": "1"}),
                Some("1") => json!({"roles": []}),
                _ => json!({"id": g.to_string(), "owner_id": "7", "name": "T"}),
            };
            body.to_string()
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        let clean = [
            "DELETE FROM lock_snapshots WHERE guild_id = $1",
            "DELETE FROM auto_slowmode WHERE guild_id = $1",
            "DELETE FROM temp_voice_channels WHERE guild_id = $1",
            "DELETE FROM server_layouts WHERE guild_id = $1",
        ];
        for sql in clean {
            sqlx::query(sql).bind(g).execute(&st.db).await.unwrap();
        }
        let lock = |kind: Value| {
            json!({"kind": kind, "role_perms": [], "channel_denies": [[ch, g]],
                "join_lock": false, "invites_paused": false, "prior": []})
        };
        let add = "INSERT INTO lock_snapshots (guild_id, kind, snapshot, state)
             VALUES ($1, $2, $3::jsonb, 'locked')";
        sqlx::query(add)
            .bind(g)
            .bind("channel")
            .bind(lock(json!({"Channel": ch})).to_string())
            .execute(&st.db)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO auto_slowmode (channel_id, guild_id, prior_secs, set_secs, state)
             VALUES ($1, $2, 5, 30, 'on')",
        )
        .bind(ch)
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO temp_voice_channels (channel_id, guild_id, creator_id, owner_id)
             VALUES ($1, $2, 1, 5)",
        )
        .bind(ch + 1)
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
        let ask = || {
            let parts = Parts {
                settings: false,
                emojis: false,
                stickers: false,
                sounds: false,
            };
            export(State(st.clone()), s.clone(), Path(g), Query(parts))
        };
        let file = ask().await.unwrap().0;
        let c = &file["image"]["channels"][0];
        assert_eq!(c["more"]["rate_limit_per_user"], 5, "{file}");
        assert_eq!(c["overwrites"], json!([]), "{file}");
        assert_eq!(file["left_out"]["short_lived_channels"], 1, "{file}");

        // Nor does the saved layout, and the page does not call them a difference.
        let (_, config) = store::current(&st.db, g).await.unwrap();
        let l = ops::live(&st, g, &config).await.unwrap();
        let image = crate::layout::image_of(&st, g, &l).await.unwrap();
        let c = &image.channels[0];
        assert_eq!(c.more["rate_limit_per_user"], 5);
        assert!(c.overwrites.is_empty());
        sqlx::query(
            "INSERT INTO server_layouts (guild_id, version, image, source, created_by)
             VALUES ($1, 1, $2, 'import', 7)",
        )
        .bind(g)
        .bind(sqlx::types::Json(&image))
        .execute(&st.db)
        .await
        .unwrap();
        let page = crate::layout::get_layout(State(st.clone()), s.clone(), Path(g));
        let page = page.await.unwrap().0;
        assert_eq!(page["differences"], json!([]), "{page}");

        sqlx::query(add)
            .bind(g)
            .bind("server")
            .bind(lock(json!("Server")).to_string())
            .execute(&st.db)
            .await
            .unwrap();
        let refused = ask().await;
        assert!(
            matches!(&refused, Err(ApiError::BadRequest(t)) if t.contains("protecting")),
            "{:?}",
            refused.map(|j| j.0)
        );
        for sql in clean {
            sqlx::query(sql).bind(g).execute(&st.db).await.unwrap();
        }
    }

    /// A load whose job is gone (dropped, given up, undone) shows as failed, and the next file loads.
    #[tokio::test]
    async fn a_stopped_load_does_not_block_the_next_file() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let pool = brim_core::db::connect(&url).await.unwrap();
        let guild = 9_100_000_000_000_425_i64;
        for sql in [
            "DELETE FROM layout_imports WHERE guild_id = $1",
            "DELETE FROM scheduled_jobs WHERE guild_id = $1",
        ] {
            sqlx::query(sql).bind(guild).execute(&pool).await.unwrap();
        }
        let mut db = pool.acquire().await.unwrap();
        let (file, parts) = (json!({}), json!({"settings": false}));
        assert!(keep_file(&mut db, guild, &file, "add", &parts)
            .await
            .unwrap());
        let payload = json!({"layout": true, "by": 1});
        // Far in the future: no worker of another test takes it.
        let at = chrono::Utc::now().timestamp() + 86_400;
        let job = brim_core::jobs::enqueue(&pool, guild, "backup_load", payload, at)
            .await
            .unwrap();
        assert_eq!(last_load(&pool, guild).await.unwrap()["state"], "queued");
        assert!(!keep_file(&mut db, guild, &file, "add", &parts)
            .await
            .unwrap());
        // Undone while it runs: its load goes on until the lease ends.
        for (lease, state) in [("1 minute", "queued"), ("-1 minute", "failed")] {
            sqlx::query("UPDATE scheduled_jobs SET undone = true, locked_until = now() + $2::text::interval WHERE id = $1")
                .bind(job)
                .bind(lease)
                .execute(&pool)
                .await
                .unwrap();
            assert_eq!(last_load(&pool, guild).await.unwrap()["state"], state);
        }
        sqlx::query("DELETE FROM scheduled_jobs WHERE id = $1")
            .bind(job)
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(last_load(&pool, guild).await.unwrap()["state"], "failed");
        assert!(keep_file(&mut db, guild, &file, "add", &parts)
            .await
            .unwrap());
        sqlx::query("DELETE FROM layout_imports WHERE guild_id = $1")
            .bind(guild)
            .execute(&pool)
            .await
            .unwrap();
    }
}
