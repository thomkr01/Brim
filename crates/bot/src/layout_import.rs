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
    // The Backups list names a backup by its code, so the undo does too.
    let code: Option<String> = sqlx::query_scalar("SELECT code FROM backups WHERE id = $1")
        .bind(backup)
        .fetch_optional(&app.pool)
        .await?;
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
    let left = check(app, gid, &want, &keep, add_only).await?;
    let report = json!({
        "backup": code,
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
        b.role(members, json!({"name": "Members"}))
            .channel(general, json!({"name": "general"}));
        t.set(|m| {
            m.live.insert(from.get(), a);
            m.live.insert(to.get(), b);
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
            rs.sort_by_key(|r| r["position"].as_u64());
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
        assert_eq!(live.roles.len(), 3, "@everyone, Mod and Helper");
        assert_eq!(live.channels.len(), 4);
    }
}
