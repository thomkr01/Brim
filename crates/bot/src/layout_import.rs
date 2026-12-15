//! Loads a server layout file (`brim_core::layout_file`) that the dashboard stored in
//! `layout_imports`. It runs as a `backup_load` job (`layout: true`), so it is a backup load in
//! every rule: Owner or Extra Owner, the heavy lane, never during a lock or panic, and Brim counts
//! as protecting while it runs. Order: a backup first (the undo), the roles and channels, the
//! permissions of @everyone, the pictures, the channel topics, then Brim's settings with the new
//! ids, and last the check that the server matches the file.
use anyhow::Result;
use brim_core::layout_file::{self, LayoutFile};
use serde_json::{json, Value};
use std::collections::HashMap;
use twilight_model::id::{marker::GuildMarker, Id};

use crate::{app::App, backup};

/// One PATCH of Discord's REST API with a JSON body.
async fn patch(app: &App, path: String, body: &Value) -> Result<()> {
    let req =
        twilight_http::request::RequestBuilder::raw(twilight_http::request::Method::Patch, path)
            .json(body)
            .build()?;
    app.restore_http.request::<()>(req).await?;
    Ok(())
}

/// Runs the waiting load. Answers a refusal (nothing waits, a lock or panic, no backup) as text.
pub async fn run(app: &App, gid: Id<GuildMarker>, by: u64) -> Result<String> {
    let g = gid.get() as i64;
    type Row = (
        Option<sqlx::types::Json<LayoutFile>>,
        String,
        Value,
        Option<i64>,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT file, mode, parts, backup_id FROM layout_imports
         WHERE guild_id = $1 AND state IN ('queued', 'running')",
    )
    .bind(g)
    .fetch_optional(&app.pool)
    .await?;
    let Some((Some(sqlx::types::Json(file)), mode, parts, backup_id)) = row else {
        return Ok("No layout file waits to be loaded".into());
    };
    if backup::locked_or_panic(app, gid).await? {
        return Ok(
            "Cannot load a layout file while the server is locked or in panic mode. End it first."
                .into(),
        );
    }
    if let Err(e) = layout_file::check(&file) {
        return end(app, g, "failed", json!({"error": e})).await.map(|_| e);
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
                sqlx::query("UPDATE layout_imports SET backup_id = $2, state = 'running' WHERE guild_id = $1")
                    .bind(g)
                    .bind(id)
                    .execute(&app.pool)
                    .await?;
                id
            }
            Err(e) => {
                let why = format!("No backup could be made first, so nothing was loaded: {e}");
                return end(app, g, "failed", json!({"error": why}))
                    .await
                    .map(|_| why);
            }
        },
    };
    let add_only = mode != "match";
    let image = &file.image;
    let keep = backup::keep_set(app, gid).await?;
    let (mut sum, map) = backup::load_layout(app, gid, image, &keep, add_only).await?;
    everyone(app, gid, image, &mut sum).await;
    pictures(app, gid, &file, &map, &mut sum).await;
    topics(app, image, &map, &mut sum).await;
    let settings = parts["settings"].as_bool().unwrap_or(false);
    let mut moved = 0;
    if let (true, Some(part)) = (settings, &file.settings) {
        moved = put_settings(app, gid, part, &map, by).await?;
    }
    let left = check(app, gid, image, &keep, add_only).await?;
    let report = json!({
        "backup": backup,
        "changes": sum.total(),
        "failed": sum.failed,
        "first_error": sum.first_error,
        "settings": moved,
        "differs": left,
        "left_out": file.left_out,
    });
    end(app, g, "done", report).await?;
    let mut text = format!("Loaded the layout file ({} changes", sum.total());
    if left.is_empty() {
        text.push_str("; the server matches the file");
    } else {
        text.push_str(&format!("; {} things still differ", left.len()));
    }
    text.push(')');
    if let Some(f) = sum.failures() {
        text.push_str(&format!("\n{f}"));
    }
    Ok(text)
}

/// Writes the outcome and drops the file: it holds the whole layout and is not needed again.
async fn end(app: &App, guild: i64, state: &str, report: Value) -> Result<()> {
    sqlx::query(
        "UPDATE layout_imports SET state = $2, report = $3, file = NULL WHERE guild_id = $1",
    )
    .bind(guild)
    .bind(state)
    .bind(report)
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
    layout_file::lay_over(&mut doc, &part);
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

    #[tokio::test]
    async fn a_load_with_no_file_or_a_bad_file_changes_nothing() {
        let Some(t) = T::new(7).await else { return };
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
}
