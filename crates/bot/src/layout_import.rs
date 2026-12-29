//! Loads a server layout file (`brim_core::layout_file`) that the dashboard stored in
//! `layout_imports`. It runs as a `backup_load` job (`layout: true`), so it is a backup load in
//! every rule: Owner or Extra Owner, the heavy lane, never during a lock or panic, and Brim counts
//! as protecting while it runs. Order: a backup first (the undo), the roles and channels, the
//! permissions of @everyone, the pictures, the channel topics, then Brim's settings with the new
//! ids, and last the check that the server matches the file.
use anyhow::Result;
use brim_core::layout_file::{self, LayoutFile};
use serde_json::{json, Value};
use sqlx::types::chrono::{DateTime, Utc};
use std::collections::HashMap;
use twilight_model::id::{marker::GuildMarker, Id};

use crate::{app::App, backup};
use twilight_http::request::Method;

/// One PATCH of Discord's REST API with a JSON body.
async fn patch(app: &App, path: String, body: &Value) -> Result<()> {
    call(app, Method::Patch, path, Some(body)).await.map(drop)
}

/// One call of Discord's REST API, with Discord's JSON answer (Null when empty).
async fn call(app: &App, method: Method, path: String, body: Option<&Value>) -> Result<Value> {
    let mut req = twilight_http::request::RequestBuilder::raw(method, path);
    if let Some(b) = body {
        req = req.json(b);
    }
    let res = app.restore_http.request::<Value>(req.build()?).await?;
    let bytes = res.bytes().await?;
    Ok(serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// Runs the waiting load. Answers a refusal (nothing waits, a lock or panic, no backup) as text.
pub async fn run(app: &App, gid: Id<GuildMarker>, by: u64) -> Result<String> {
    let g = gid.get() as i64;
    type Row = (
        Option<sqlx::types::Json<LayoutFile>>,
        String,
        Value,
        Option<i64>,
        DateTime<Utc>,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT file, mode, parts, backup_id, created_at FROM layout_imports
         WHERE guild_id = $1 AND state IN ('queued', 'running')",
    )
    .bind(g)
    .fetch_optional(&app.pool)
    .await?;
    let Some((Some(sqlx::types::Json(file)), mode, parts, backup_id, at)) = row else {
        return Ok("No layout file waits to be loaded".into());
    };
    if backup::locked_or_panic(app, gid).await? {
        return Ok(
            "Cannot load a layout file while the server is locked or in panic mode. End it first."
                .into(),
        );
    }
    if let Err(e) = layout_file::check(&file) {
        return end(app, (g, at), "failed", json!({"error": e}))
            .await
            .map(|_| e);
    }
    // The undo, once: a retry of the job keeps the first backup.
    let backup = match backup_id {
        Some(id) => id,
        None => match backup::save_with(app, gid, Some(by), true).await {
            Ok(code) => {
                let id: i64 =
                    sqlx::query_scalar("SELECT id FROM backups WHERE guild_id = $1 AND code = $2")
                        .bind(g)
                        .bind(&code)
                        .fetch_one(&app.pool)
                        .await?;
                sqlx::query("UPDATE layout_imports SET backup_id = $2, state = 'running' WHERE guild_id = $1 AND created_at = $3")
                    .bind(g)
                    .bind(id)
                    .bind(at)
                    .execute(&app.pool)
                    .await?;
                id
            }
            Err(e) => {
                let why = format!("No backup could be made first, so nothing was loaded: {e}");
                return end(app, (g, at), "failed", json!({"error": why}))
                    .await
                    .map(|_| why);
            }
        },
    };
    // The Backups list names a backup by its code, so the undo does too.
    let code: Option<String> = sqlx::query_scalar("SELECT code FROM backups WHERE id = $1")
        .bind(backup)
        .fetch_optional(&app.pool)
        .await?;
    let add_only = mode != "match";
    // Emojis first: the forum tags of the channels name them.
    let mut pre = backup::Summary::default();
    let made = extras(app, gid, &file, at, &mut pre).await?;
    let mut image = file.image.clone();
    layout_file::emojis_mapped(&mut image, &made.emojis, &made.known);
    let image = &image;
    let keep = backup::keep_set(app, gid).await?;
    let (mut sum, mut map) = backup::load_layout(app, gid, image, &keep, add_only).await?;
    // A topic or a text or button in the settings can hold an emoji of the file.
    map.extend(&made.emojis);
    // Asked again here: `everyone` would open what a lock that started late just closed.
    if backup::halt(app, gid, false, &mut sum).await {
        let undo = code.map_or(String::new(), |c| format!(" Undo: load backup #{c}."));
        let why = format!("Brim stopped the load before the end: a lock, panic mode or a nuke revert started, or its database did not answer.{undo}");
        ended(app, (g, at), "failed", json!({"error": why})).await;
        return Ok(why);
    }
    sum.add(pre);
    everyone(app, gid, image, &mut sum).await;
    emoji_roles(app, gid, &file, &made, &map, &mut sum).await;
    pictures(app, gid, &file, &map, &mut sum).await;
    topics(app, image, &map, &mut sum).await;
    let settings = parts["settings"].as_bool().unwrap_or(false);
    let mut moved = 0;
    if let (true, Some(part)) = (settings, &file.settings) {
        moved = put_settings(app, gid, part, &map, by).await?;
    }
    // The file's topics name its own ids; the server now has them under its ids.
    let mut want = image.clone();
    for c in &mut want.channels {
        if let Some(t) = c
            .topic
            .as_deref()
            .and_then(|t| layout_file::topic_mapped(t, &map))
        {
            c.topic = Some(t);
        }
    }
    // With every step done, a failed compare does not fail the job: it would load everything again
    // over what staff changed since. With a failed step the load may miss a part, so it runs again.
    let (mut left, unchecked) = match check(app, gid, &want, &keep, add_only).await {
        Ok(left) => (left, false),
        Err(e) if sum.failed > 0 => return Err(e),
        Err(e) => {
            tracing::warn!(?e, guild = g, "a loaded layout could not be compared");
            (vec![], true)
        }
    };
    if made.no_room > 0 {
        left.push(format!(
            "+ {} emojis, stickers or sounds: no room at this boost level",
            made.no_room
        ));
    }
    let report = json!({
        "backup": code,
        "changes": sum.total(),
        "failed": sum.failed,
        "first_error": sum.first_error,
        "settings": moved,
        "extras": made.added,
        "differs": left,
        "unchecked": unchecked,
        "left_out": file.left_out,
    });
    ended(app, (g, at), "done", report).await;
    // The log says "Layout Loaded" only for a text that starts with "Loaded".
    let what = match sum.failed > 0 {
        true => "Only a part was loaded of",
        false => "Loaded",
    };
    let mut text = format!(
        "{what} the layout file ({} changes",
        sum.total() + made.added
    );
    if unchecked {
        text.push_str("; Brim could not compare the server with the file");
    } else if left.is_empty() && sum.failed == 0 {
        // A compare does not see every part (role order, emojis), so a failed step rules it out.
        text.push_str("; the server matches the file");
    } else if !left.is_empty() {
        text.push_str(&format!("; {} things still differ", left.len()));
    }
    text.push(')');
    if let Some(f) = sum.failures() {
        text.push_str(&format!("\n{f}"));
    }
    Ok(text)
}

/// The emojis, stickers and sounds a load added, and the emoji ids it found.
#[derive(Default)]
struct Made {
    /// The file's emoji id -> the emoji here: a new one, or one here with the same name.
    emojis: HashMap<u64, u64>,
    /// The new emojis (file index, new id), for their roles once the roles exist.
    new_emojis: Vec<(usize, u64)>,
    /// The emojis the server had before the load.
    known: std::collections::HashSet<u64>,
    added: usize,
    /// Emojis, stickers and sounds the server has no room for.
    no_room: usize,
}

/// Adds the file's emojis, stickers and soundboard sounds that the server does not have under the
/// same name, while it has room at its boost level ([`layout_file::extras_plan`]). A load that
/// runs again adds none twice.
async fn extras(
    app: &App,
    gid: Id<GuildMarker>,
    file: &LayoutFile,
    since: DateTime<Utc>,
    sum: &mut backup::Summary,
) -> Result<Made> {
    let guild = call(app, Method::Get, format!("guilds/{gid}"), None).await?;
    let mut made = Made {
        known: layout_file::Have::of(&guild, &Value::Null)
            .emojis
            .iter()
            .map(|e| e.0)
            .collect(),
        ..Default::default()
    };
    let x = &file.extras;
    if x.is_empty() {
        return Ok(made);
    }
    let sounds = if x.sounds.is_empty() {
        Value::Null
    } else {
        call(
            app,
            Method::Get,
            format!("guilds/{gid}/soundboard-sounds"),
            None,
        )
        .await?
    };
    let have = layout_file::Have::of(&guild, &sounds);
    let p = layout_file::extras_plan(x, &have, guild["premium_tier"].as_u64().unwrap_or(0));
    made.no_room = p.no_room;
    for &(i, here) in &p.same_emojis {
        if let Ok(old) = x.emojis[i].id.parse() {
            made.emojis.insert(old, here);
        }
        // Made by an earlier try of this load, which may have stopped before it set the roles.
        if brim_core::msgvars::snowflake_secs(here) >= since.timestamp() {
            made.new_emojis.push((i, here));
        }
    }
    for &i in &p.emojis {
        let e = &x.emojis[i];
        let body = json!({"name": e.name, "image": e.data});
        let r = call(
            app,
            Method::Post,
            format!("guilds/{gid}/emojis"),
            Some(&body),
        )
        .await;
        let r = r.and_then(|v| {
            let new: u64 = v["id"]
                .as_str()
                .and_then(|i| i.parse().ok())
                .ok_or_else(|| anyhow::anyhow!("no emoji id"))?;
            if let Ok(old) = e.id.parse() {
                made.emojis.insert(old, new);
            }
            made.new_emojis.push((i, new));
            Ok(())
        });
        made.added += usize::from(sum.count(r, "emoji"));
    }
    for &i in &p.stickers {
        let s = &x.stickers[i];
        let r = sticker(app, gid, s).await;
        made.added += usize::from(sum.count(r, "sticker"));
    }
    for &i in &p.sounds {
        let s = &x.sounds[i];
        // A custom emoji that is not here is dropped; a plain emoji stays.
        let emoji = s
            .emoji_id
            .as_deref()
            .and_then(|i| i.parse::<u64>().ok())
            .map(|old| {
                made.emojis
                    .get(&old)
                    .copied()
                    .or(made.known.contains(&old).then_some(old))
            });
        let body = json!({
            "name": s.name,
            "sound": s.data,
            "volume": s.volume,
            "emoji_id": emoji.flatten().map(|i| i.to_string()),
            "emoji_name": if emoji.is_some() { None } else { s.emoji_name.clone() },
        });
        let r = call(
            app,
            Method::Post,
            format!("guilds/{gid}/soundboard-sounds"),
            Some(&body),
        )
        .await;
        made.added += usize::from(sum.count(r.map(drop), "soundboard sound"));
    }
    Ok(made)
}

/// One sticker: Discord takes its file as a form upload, not as a `data:` URI.
async fn sticker(app: &App, gid: Id<GuildMarker>, s: &layout_file::StickerItem) -> Result<()> {
    use base64::Engine as _;
    let (head, data) = s
        .data
        .split_once(',')
        .ok_or_else(|| anyhow::anyhow!("no sticker data"))?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data)?;
    let name: &[u8] = if head.starts_with("data:image/gif") {
        b"sticker.gif"
    } else {
        b"sticker.png"
    };
    let form = twilight_http::request::Form::new()
        .part(b"name", s.name.as_bytes())
        .part(b"description", s.description.as_bytes())
        .part(b"tags", s.tags.as_bytes())
        .file_part(b"file", name, &bytes);
    let req =
        twilight_http::request::RequestBuilder::raw(Method::Post, format!("guilds/{gid}/stickers"))
            .form(form)
            .build()?;
    app.restore_http.request::<()>(req).await?;
    Ok(())
}

/// The new emojis that only some roles may use get those roles, now that they exist here.
async fn emoji_roles(
    app: &App,
    gid: Id<GuildMarker>,
    file: &LayoutFile,
    made: &Made,
    roles: &HashMap<u64, u64>,
    sum: &mut backup::Summary,
) {
    for &(i, new) in &made.new_emojis {
        let want: Vec<String> = file.extras.emojis[i]
            .roles
            .iter()
            .filter_map(|r| roles.get(&r.parse().ok()?))
            .map(u64::to_string)
            .collect();
        if want.is_empty() {
            continue;
        }
        let r = patch(
            app,
            format!("guilds/{gid}/emojis/{new}"),
            &json!({"roles": want}),
        )
        .await;
        sum.count(r, "emoji roles");
    }
}

/// Writes the outcome and drops the file: it holds the whole layout and is not needed again.
/// [`end`] once the server was changed: tried for some minutes, and an error never fails the job, which
/// would load everything again.
async fn ended(app: &App, load: (i64, DateTime<Utc>), state: &str, report: Value) {
    for wait in [1, 5, 15, 30, 60, 60, 60, 60] {
        let Err(e) = end(app, load, state, report.clone()).await else {
            return;
        };
        tracing::warn!(
            ?e,
            guild = load.0,
            "the report of a layout load was not saved"
        );
        tokio::time::sleep(std::time::Duration::from_secs(wait)).await;
    }
}

/// Ends the load that was stored at `load.1`, never a later one of the same server.
async fn end(app: &App, load: (i64, DateTime<Utc>), state: &str, report: Value) -> Result<()> {
    sqlx::query(
        "UPDATE layout_imports SET state = $2, report = $3, file = NULL
         WHERE guild_id = $1 AND created_at = $4",
    )
    .bind(load.0)
    .bind(state)
    .bind(report)
    .bind(load.1)
    .execute(&app.pool)
    .await?;
    Ok(())
}

/// @everyone always exists, so a load sets only its permissions.
async fn everyone(
    app: &App,
    gid: Id<GuildMarker>,
    image: &brim_antinuke::Image,
    sum: &mut backup::Summary,
) {
    let Some(want) = image.roles.iter().find(|r| r.id == image.guild) else {
        return;
    };
    let body = json!({"permissions": want.permissions.to_string()});
    let r = patch(app, format!("guilds/{gid}/roles/{gid}"), &body).await;
    sum.count(r, "@everyone permissions");
}

/// The role icons and the server's icon, banner and invite picture of the file. Discord refuses
/// one the server's boost level does not allow; that step is counted and the rest go on.
async fn pictures(
    app: &App,
    gid: Id<GuildMarker>,
    file: &LayoutFile,
    map: &HashMap<u64, u64>,
    sum: &mut backup::Summary,
) {
    for (id, uri) in &file.pictures.roles {
        let Some(new) = id.parse::<u64>().ok().and_then(|i| map.get(&i)) else {
            continue;
        };
        let r = patch(
            app,
            format!("guilds/{gid}/roles/{new}"),
            &json!({"icon": uri}),
        )
        .await;
        sum.count(r, "role icon");
    }
    let p = &file.pictures;
    for (key, uri) in [
        ("icon", &p.icon),
        ("banner", &p.banner),
        ("splash", &p.splash),
    ] {
        if let Some(uri) = uri {
            let r = patch(app, format!("guilds/{gid}"), &json!({key: uri})).await;
            sum.count(r, "server picture");
        }
    }
}

/// Channel topics that mention a channel or role of the file name this server's.
async fn topics(
    app: &App,
    image: &brim_antinuke::Image,
    map: &HashMap<u64, u64>,
    sum: &mut backup::Summary,
) {
    for c in &image.channels {
        let Some(new) = map.get(&c.id) else { continue };
        let Some(topic) = c
            .topic
            .as_deref()
            .and_then(|t| layout_file::topic_mapped(t, map))
        else {
            continue;
        };
        let r = patch(app, format!("channels/{new}"), &json!({"topic": topic})).await;
        sum.count(r, "channel topic");
    }
}

/// Lays the file's settings, moved to this server's ids, over this server's own (or over Brim's
/// defaults on a server with none) as one new version, and marks the server as set up so the
/// Overview does not ask for the wizard again. Returns how many sections it set.
async fn put_settings(
    app: &App,
    gid: Id<GuildMarker>,
    part: &Value,
    map: &HashMap<u64, u64>,
    by: u64,
) -> Result<usize> {
    let part = layout_file::mapped_settings(part, map);
    let n = part.as_object().map_or(0, |o| o.len());
    if n == 0 {
        return Ok(0);
    }
    let (mut tx, version, mut doc) = crate::settings::locked(app, gid).await?;
    let before = doc.clone();
    layout_file::lay_over(&mut doc, &part);
    let off = brim_core::bars::turned_off(&before, &doc);
    if !off.is_empty() {
        brim_core::protect::queue_owner_notice(
            &mut *tx,
            gid.get() as i64,
            by as i64,
            brim_core::protect::TURNED_OFF,
            &format!("{} turned off by a loaded server layout", off.join(", ")),
        )
        .await?;
    }
    sqlx::query(
        "insert into guild_setup_done (guild_id, done_by) values ($1, $2) on conflict do nothing",
    )
    .bind(gid.get() as i64)
    .bind(by as i64)
    .execute(&mut *tx)
    .await?;
    crate::settings::append(app, tx, gid, version, &mut doc, by).await?;
    Ok(n)
}

/// What still differs between the file and the server after the load, read fresh from Discord.
/// Brim's short-lived channels are not part of a layout.
async fn check(
    app: &App,
    gid: Id<GuildMarker>,
    image: &brim_antinuke::Image,
    keep: &std::collections::HashSet<u64>,
    add_only: bool,
) -> Result<Vec<String>> {
    let mut live = backup::snapshot(&app.http, gid).await?;
    let short = brim_core::push::layout::short_lived(&app.pool, gid.get() as i64).await?;
    live.channels.retain(|c| !short.contains(&c.id));
    live.roles.retain(|r| !r.managed);
    Ok(layout_file::proof(image, &live, keep, add_only))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::T;

    /// The owner hears of a protection that the file's settings turn off, and a text or button names
    /// the ids of this server.
    #[tokio::test]
    async fn loaded_settings_tell_the_owner_and_name_the_new_ids() {
        let Some(t) = T::new(111).await else { return };
        let g = t.g(0);
        let (old, new) = (t.base * 100 + 1, t.base * 100 + 2);
        t.server_config(0, t.owner(), json!({"antinuke": {"enabled": true}}))
            .await;
        t.take(brim_core::protect::OWNER_NOTICE_JOB).await;
        let part = json!({
            "antinuke": {"enabled": false},
            "giveaways": {"button_emoji": format!("<:gift:{old}>")},
        });
        let map = HashMap::from([(old, new)]);
        put_settings(&t.app, g, &part, &map, t.owner())
            .await
            .unwrap();
        let cfg = t.app.cfg(g.get()).await.unwrap();
        assert_eq!(cfg.giveaways.button_emoji, format!("<:gift:{new}>"));
        let told = t.take(brim_core::protect::OWNER_NOTICE_JOB).await;
        assert_eq!(
            told[0].1["action"],
            "Anti-nuke turned off by a loaded server layout"
        );
        t.cleanup().await;
    }

    #[tokio::test]
    async fn a_load_with_no_file_or_a_bad_file_changes_nothing() {
        let Some(t) = T::new(908).await else { return };
        t.server_config(0, t.owner(), json!({})).await;
        let g = t.g(0);
        let text = run(&t.app, g, t.owner()).await.unwrap();
        assert_eq!(text, "No layout file waits to be loaded");
        // A file of another kind: refused before any Discord call, and the file is dropped.
        sqlx::query(
            "INSERT INTO layout_imports (guild_id, file, mode, state) VALUES ($1, $2, 'add', 'queued')",
        )
        .bind(g.get() as i64)
        .bind(json!({"kind": "other", "format": 1, "image": {"guild": 1, "name": "", "roles": [], "channels": []}}))
        .execute(&t.app.pool)
        .await
        .unwrap();
        let text = run(&t.app, g, t.owner()).await.unwrap();
        assert_eq!(text, "This is not a Brim layout file");
        let (state, file): (String, Option<Value>) =
            sqlx::query_as("SELECT state, file FROM layout_imports WHERE guild_id = $1")
                .bind(g.get() as i64)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert_eq!((state.as_str(), file), ("failed", None));
        assert_eq!(t.calls("POST"), 0);
    }

    #[tokio::test]
    async fn the_files_settings_lie_over_the_servers_with_the_new_ids() {
        let Some(t) = T::new(8).await else { return };
        let g = t.g(0);
        let (file_chan, new_chan, gone) = (
            100_000_000_000_000_001u64,
            7_000_000_000_000_001u64 * 100,
            100_000_000_000_000_002u64,
        );
        t.server_config(
            0,
            t.owner(),
            json!({"automod": {"limit": 3, "words": ["x"]}}),
        )
        .await;
        let part = json!({
            "logging": {"fallback": file_chan.to_string(), "mod": gone.to_string()},
            "automod": {"limit": 9}
        });
        let map = HashMap::from([(file_chan, new_chan)]);
        assert_eq!(
            put_settings(&t.app, g, &part, &map, t.owner())
                .await
                .unwrap(),
            2
        );
        let doc: Value = sqlx::query_scalar(
            "SELECT config FROM guild_config WHERE guild_id = $1 ORDER BY version DESC LIMIT 1",
        )
        .bind(g.get() as i64)
        .fetch_one(&t.app.pool)
        .await
        .unwrap();
        // The file's values win, the server's own stay, and an id with no channel here goes.
        assert_eq!(doc["automod"], json!({"limit": 9, "words": ["x"]}));
        assert_eq!(doc["logging"], json!({"fallback": new_chan.to_string()}));
        let done: bool =
            sqlx::query_scalar("SELECT exists(SELECT 1 FROM guild_setup_done WHERE guild_id = $1)")
                .bind(g.get() as i64)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert!(
            done,
            "the server counts as set up, so the Overview does not ask for the wizard"
        );
    }

    /// The whole load against a mock server that makes, changes and deletes like Discord: a file
    /// made from one server goes onto another, first adding (Add), then deleting what the file does
    /// not have (Match). The check read fresh after each load finds nothing that differs.
    #[tokio::test]
    async fn a_file_from_one_server_loads_whole_onto_another() {
        use crate::test_support::Live;
        let Some(t) = T::new(9).await else { return };
        let (from, to) = (t.g(0), t.g(1));
        let id = |k: u64| t.base * 100 + k;
        let (mod_role, helper, brim, info, rules, help, lounge) =
            (id(1), id(2), id(3), id(11), id(12), id(13), id(14));
        let mut a = Live::new(from.get(), t.owner(), 1024 | 2048);
        a.role(mod_role, json!({"name": "Mod", "permissions": "2", "color": 0xff0000,
                "colors": {"primary_color": 0xff0000, "secondary_color": 0x00ff00, "tertiary_color": null},
                "hoist": true, "mentionable": true}))
            .role(helper, json!({"name": "Helper", "permissions": "0", "unicode_emoji": "🔥"}))
            .role(brim, json!({"name": "Brim", "managed": true, "permissions": "8",
                "tags": {"bot_id": "1"}}))
            .channel(info, json!({"name": "Info", "type": 4}))
            .channel(rules, json!({"name": "rules", "parent_id": info.to_string(),
                "topic": format!("Read <#{rules}> and ask <@&{mod_role}>"),
                "permission_overwrites": [
                    {"id": from.to_string(), "type": 0, "allow": "0", "deny": "1024"},
                    {"id": mod_role.to_string(), "type": 0, "allow": "1024", "deny": "0"}]}))
            .channel(help, json!({"name": "help", "type": 15, "flags": 16}))
            .channel(lounge, json!({"name": "Lounge", "type": 2, "bitrate": 64000,
                "user_limit": 5, "rtc_region": "rotterdam"}));
        let (members, general) = (id(21), id(22));
        let mut b = Live::new(to.get(), t.owner(), 0);
        // Brim's role stands on top, as Discord asks of a bot that places roles.
        let bot = id(23);
        b.role(members, json!({"name": "Members"}))
            .role(
                bot,
                json!({"name": "Here", "managed": true, "permissions": "8",
                "tags": {"bot_id": "1"}, "position": 9}),
            )
            .channel(general, json!({"name": "general"}));
        t.set(|m| {
            m.live.insert(from.get(), a);
            m.live.insert(to.get(), b);
            m.members
                .insert((to.get(), crate::test_support::ME), vec![bot]);
        });
        t.server_config(0, t.owner(), json!({})).await;
        t.server_config(1, t.owner(), json!({})).await;

        let image = backup::snapshot(&t.app.http, from).await.unwrap();
        let file = layout_file::shape(image, &Default::default(), false);
        assert_eq!(file.left_out.managed_roles, 1, "Brim's own role stays out");
        let load = |mode: &'static str| {
            let file = serde_json::to_value(&file).unwrap();
            let pool = t.app.pool.clone();
            async move {
                sqlx::query(
                    "INSERT INTO layout_imports (guild_id, file, mode, parts, state)
                     VALUES ($1, $2, $3, '{}', 'queued')
                     ON CONFLICT (guild_id) DO UPDATE SET file = $2, mode = $3, state = 'queued',
                       backup_id = NULL, report = NULL",
                )
                .bind(to.get() as i64)
                .bind(file)
                .bind(mode)
                .execute(&pool)
                .await
                .unwrap();
            }
        };
        let report = || async {
            sqlx::query_scalar::<_, Value>("SELECT report FROM layout_imports WHERE guild_id = $1")
                .bind(to.get() as i64)
                .fetch_one(&t.app.pool)
                .await
                .unwrap()
        };

        // Add: everything of the file is made; the server's own role and channel stay.
        load("add").await;
        let text = run(&t.app, to, t.owner()).await.unwrap();
        let r = report().await;
        assert!(
            text.contains("the server matches the file"),
            "{text}\n{r:#}"
        );
        assert_eq!(
            (r["failed"].as_u64(), r["differs"].clone()),
            (Some(0), json!([])),
            "{r:#}"
        );
        let live = t.mock.lock().unwrap().live[&to.get()].clone();
        assert!(live.named("Members").is_some() && live.named("general").is_some());
        assert!(live.named("Brim").is_none(), "no bot role is made");
        let m = live.named("Mod").unwrap();
        assert_eq!(
            (
                &m["permissions"],
                m["hoist"].as_bool(),
                &m["colors"]["secondary_color"]
            ),
            (&json!("2"), Some(true), &json!(0x00ff00)),
            "permissions, hoist and the gradient: {m}"
        );
        assert_eq!(live.named("Helper").unwrap()["unicode_emoji"], "🔥");
        let new_mod = m["id"].as_str().unwrap().to_string();
        let r_ch = live.named("rules").unwrap();
        let new_rules = r_ch["id"].as_str().unwrap();
        assert_eq!(r_ch["parent_id"], live.named("Info").unwrap()["id"]);
        assert_eq!(
            r_ch["topic"],
            json!(format!("Read <#{new_rules}> and ask <@&{new_mod}>")),
            "the topic names this server's channel and role"
        );
        let ows = r_ch["permission_overwrites"].as_array().unwrap();
        assert!(
            ows.iter()
                .any(|o| o["id"] == new_mod.as_str() && o["allow"] == "1024"),
            "the role's channel permission moves to the new role: {ows:?}"
        );
        assert!(
            ows.iter()
                .any(|o| o["id"] == to.to_string() && o["deny"] == "1024"),
            "@everyone's channel permission moves to this server: {ows:?}"
        );
        assert_eq!(live.named("help").unwrap()["flags"], 16);
        let v = live.named("Lounge").unwrap();
        assert_eq!(
            (&v["user_limit"], &v["rtc_region"]),
            (&json!(5), &json!("rotterdam"))
        );
        assert_eq!(
            live.roles[0]["permissions"], "3072",
            "@everyone's permissions"
        );
        let order: Vec<&str> = {
            let mut rs: Vec<&Value> = live.roles.iter().collect();
            // On a shared position the lower id stands higher.
            let id = |r: &Value| r["id"].as_str().and_then(|i| i.parse::<u64>().ok());
            rs.sort_by_key(|r| (r["position"].as_u64(), std::cmp::Reverse(id(r))));
            rs.iter().filter_map(|r| r["name"].as_str()).collect()
        };
        let pos = |n: &str| order.iter().position(|x| *x == n).unwrap();
        assert!(
            pos("Helper") > pos("Mod"),
            "the file's role order: {order:?}"
        );
        let code = r["backup"].as_str().unwrap();
        let listed: i64 =
            sqlx::query_scalar("SELECT count(*) FROM backups WHERE guild_id = $1 AND code = $2")
                .bind(to.get() as i64)
                .bind(code)
                .fetch_one(&t.app.pool)
                .await
                .unwrap();
        assert_eq!(
            listed, 1,
            "the undo names a backup by its code, as the Backups list does"
        );

        // Match: what the file does not have goes.
        load("match").await;
        let text = run(&t.app, to, t.owner()).await.unwrap();
        let r = report().await;
        assert!(
            text.contains("the server matches the file"),
            "{text}\n{r:#}"
        );
        assert_eq!(r["differs"], json!([]), "{r:#}");
        let live = t.mock.lock().unwrap().live[&to.get()].clone();
        assert!(live.named("Members").is_none() && live.named("general").is_none());
        assert_eq!(live.roles.len(), 4, "@everyone, Mod, Helper and the bot's");
        // Each channel is made whole, at its place: no list of places after it.
        let sent = |what: &str| t.calls(&format!("{what} /guilds/{to}/channels"));
        assert_eq!((sent("POST"), sent("PATCH")), (4, 0));
        assert_eq!(
            t.calls(&format!("PATCH /guilds/{to}/roles?"))
                + t.calls(&format!("PATCH /guilds/{to}/roles ")),
            0,
            "roles made in their order need no order call"
        );
        assert_eq!(live.channels.len(), 4);

        // Only the compare after the load fails (the last read of the channels): the load is done,
        // and its job does not run again.
        let reads = || t.calls(&format!("GET /guilds/{to}/channels"));
        load("match").await;
        let before = reads();
        run(&t.app, to, t.owner()).await.unwrap();
        let all = reads() - before;
        load("match").await;
        t.set(|m| {
            m.fail_after = Some((format!("GET /guilds/{to}/channels"), all - 1));
        });
        let text = run(&t.app, to, t.owner()).await.unwrap();
        assert!(text.starts_with("Loaded"), "{text}");
        assert!(text.contains("could not compare"), "{text}");
        assert_eq!(report().await["unchecked"], true);
        let state = || async {
            sqlx::query_scalar::<_, String>("SELECT state FROM layout_imports WHERE guild_id = $1")
                .bind(to.get() as i64)
                .fetch_one(&t.app.pool)
                .await
                .unwrap()
        };
        assert_eq!(state().await, "done");

        // A step failed too, so a part can be missing: not done, the job runs it again.
        let drop_rules = |m: &mut crate::test_support::Mock| {
            let live = m.live.get_mut(&to.get()).unwrap();
            live.channels.retain(|c| c["name"] != "rules");
        };
        load("match").await;
        t.set(|m| {
            drop_rules(m);
            m.fail_at = Some(format!("POST /guilds/{to}/channels"));
            m.fail_after = Some((format!("GET /guilds/{to}/channels"), all - 1));
        });
        assert!(run(&t.app, to, t.owner()).await.is_err());
        assert_eq!(state().await, "running");
        t.set(|m| (m.fail_at, m.fail_after) = (None, None));

        // A nuke revert starts during the load: a part is missing, so it never shows as done.
        t.app
            .nuke_runs
            .lock()
            .unwrap()
            .insert((to.get(), 77), (1, false));
        let text = run(&t.app, to, t.owner()).await.unwrap();
        t.app.nuke_runs.lock().unwrap().clear();
        assert!(text.contains("stopped the load"), "{text}");
        assert_eq!(state().await, "failed");

        // A step failed and the server still differs: the log must not say "Layout Loaded".
        load("match").await;
        t.set(|m| {
            drop_rules(m);
            m.fail_at = Some(format!("POST /guilds/{to}/channels"));
        });
        let text = run(&t.app, to, t.owner()).await.unwrap();
        t.set(|m| m.fail_at = None);
        assert!(text.starts_with("Only a part"), "{text}");

        // No role or channel to change, but a revert runs: @everyone and the rest stay untouched.
        load("match").await;
        run(&t.app, to, t.owner()).await.unwrap();
        load("match").await;
        // As if its undo backup was made just before the revert began.
        sqlx::query("UPDATE layout_imports SET backup_id = (SELECT max(id) FROM backups WHERE guild_id = $1) WHERE guild_id = $1")
            .bind(to.get() as i64)
            .execute(&t.app.pool)
            .await
            .unwrap();
        let writes = t.calls(&format!("PATCH /guilds/{to}"));
        t.app
            .nuke_runs
            .lock()
            .unwrap()
            .insert((to.get(), 77), (1, false));
        let text = run(&t.app, to, t.owner()).await.unwrap();
        t.app.nuke_runs.lock().unwrap().clear();
        assert!(text.contains("stopped the load"), "{text}");
        assert_eq!(t.calls(&format!("PATCH /guilds/{to}")), writes);

        // The end of an older load leaves the file of a later one alone.
        load("match").await;
        let old = DateTime::from_timestamp(1, 0).unwrap();
        end(&t.app, (to.get() as i64, old), "done", json!({}))
            .await
            .unwrap();
        assert_eq!(state().await, "queued");
    }

    /// Emojis, stickers and sounds of the file are added once, a forum tag and a sound name the
    /// new emoji, and an emoji for one role gets this server's role.
    #[tokio::test]
    async fn emojis_stickers_and_sounds_load_with_the_new_ids() {
        use crate::test_support::Live;
        use layout_file::{EmojiItem, SoundItem, StickerItem};
        let Some(t) = T::new(10).await else { return };
        let to = t.g(0);
        let id = |k: u64| t.base * 100 + k;
        let (vip, help, party, gone) = (id(1), id(2), id(3), id(4));
        let png = "data:image/png;base64,iVBORw0KGgo=".to_string();
        let mut forum = brim_antinuke::ChannelImg {
            id: help,
            name: "help".into(),
            kind: 15,
            parent: None,
            position: 0,
            topic: None,
            nsfw: false,
            overwrites: vec![],
            more: Default::default(),
        };
        forum.more.insert(
            "available_tags".into(),
            json!([{"name": "fun", "moderated": false, "emoji_id": party.to_string(), "emoji_name": null},
                   {"name": "old", "moderated": false, "emoji_id": gone.to_string(), "emoji_name": null}]),
        );
        let vip_role = brim_antinuke::RoleImg {
            id: vip,
            name: "VIP".into(),
            color: 0,
            hoist: false,
            mentionable: false,
            permissions: 0,
            position: 1,
            managed: false,
            bot: false,
            more: Default::default(),
        };
        let file = LayoutFile {
            kind: layout_file::KIND.into(),
            format: layout_file::FORMAT,
            image: brim_antinuke::Image {
                guild: id(99),
                name: "A".into(),
                roles: vec![vip_role],
                channels: vec![forum],
                ..Default::default()
            },
            extras: layout_file::Extras {
                emojis: vec![EmojiItem {
                    id: party.to_string(),
                    name: "party".into(),
                    roles: vec![vip.to_string()],
                    data: png.clone(),
                }],
                stickers: vec![StickerItem {
                    name: "wave".into(),
                    tags: "wave".into(),
                    data: png.clone(),
                    ..Default::default()
                }],
                sounds: vec![SoundItem {
                    name: "horn".into(),
                    volume: 0.5,
                    emoji_id: Some(party.to_string()),
                    emoji_name: None,
                    data: "data:audio/ogg;base64,T2dnUw==".into(),
                }],
            },
            ..Default::default()
        };
        let bot = id(5);
        let mut server = Live::new(to.get(), t.owner(), 0);
        server.role(
            bot,
            json!({"name": "Here", "managed": true, "permissions": "8",
                "tags": {"bot_id": "1"}, "position": 9}),
        );
        t.set(|m| {
            m.live.insert(to.get(), server);
            m.members
                .insert((to.get(), crate::test_support::ME), vec![bot]);
        });
        t.server_config(0, t.owner(), json!({})).await;
        for again in [false, true] {
            // The second load stands for a retry after a stop between the emoji and its roles: its
            // file is older than the emoji.
            if again {
                t.set(|m| m.live.get_mut(&to.get()).unwrap().emojis[0]["roles"] = json!([]));
            }
            sqlx::query(
                "INSERT INTO layout_imports (guild_id, file, mode, parts, state, created_at)
                 VALUES ($1, $2, 'add', '{}', 'queued', '2010-01-01')
                 ON CONFLICT (guild_id) DO UPDATE SET file = $2, state = 'queued', backup_id = NULL",
            )
            .bind(to.get() as i64)
            .bind(serde_json::to_value(&file).unwrap())
            .execute(&t.app.pool)
            .await
            .unwrap();
            let text = run(&t.app, to, t.owner()).await.unwrap();
            assert!(text.contains("the server matches the file"), "{text}");
        }
        let live = t.mock.lock().unwrap().live[&to.get()].clone();
        assert_eq!(
            (live.emojis.len(), live.stickers.len(), live.sounds.len()),
            (1, 1, 1),
            "the second load adds none again"
        );
        let emoji = live.emojis[0]["id"].as_str().unwrap();
        let new_vip = live.named("VIP").unwrap()["id"].as_str().unwrap();
        assert_eq!(live.emojis[0]["roles"], json!([new_vip]));
        assert_eq!(
            (&live.stickers[0]["name"], &live.stickers[0]["file"]),
            (&json!("wave"), &json!(true))
        );
        assert_eq!(live.sounds[0]["emoji_id"], emoji);
        let tags = &live.named("help").unwrap()["available_tags"];
        assert_eq!(
            (&tags[0]["emoji_id"], &tags[1]["emoji_id"]),
            (&json!(emoji), &Value::Null),
            "the tag names the new emoji; one the server does not have is taken out"
        );
    }
}
