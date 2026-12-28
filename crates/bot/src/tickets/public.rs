//! The public ticket channel (#open-a-ticket): made in the ticket category with the panel
//! message, where members can only look and press the button. Turned off, it is deleted.

use super::staff_roles;
use crate::{app::App, http_err, settings};
use anyhow::Result;
use brim_core::keyed::Keyed;
use brim_core::sections::{
    default_panels, panel_message, type_hash, TicketPanel, TicketsCfg, VerificationCfg,
};
use serde_json::{json, Value};
use std::sync::LazyLock;
use twilight_model::{
    channel::{
        message::{AllowedMentions, Component, Embed},
        permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
        Channel, ChannelType,
    },
    guild::Permissions,
    id::{
        marker::{ChannelMarker, GuildMarker, RoleMarker},
        Id,
    },
};

pub(crate) const NAME: &str = "open-a-ticket";
/// How long a change of the channel waits while Brim protects the server.
const AFTER_PROTECTION: i64 = 300;

/// One check at a time per server, so two saves in a row never make two channels.
static LOCKS: LazyLock<Keyed<u64>> = LazyLock::new(Default::default);

/// Everything a member could do in a text channel besides reading and pressing a button.
const MEMBER_DENY: Permissions = Permissions::SEND_MESSAGES
    .union(Permissions::SEND_MESSAGES_IN_THREADS)
    .union(Permissions::CREATE_PUBLIC_THREADS)
    .union(Permissions::CREATE_PRIVATE_THREADS)
    .union(Permissions::ADD_REACTIONS)
    .union(Permissions::ATTACH_FILES)
    .union(Permissions::EMBED_LINKS)
    .union(Permissions::USE_EXTERNAL_EMOJIS)
    .union(Permissions::USE_EXTERNAL_STICKERS)
    .union(Permissions::MENTION_EVERYONE)
    .union(Permissions::SEND_TTS_MESSAGES)
    .union(Permissions::SEND_VOICE_MESSAGES)
    .union(Permissions::SEND_POLLS)
    .union(Permissions::USE_SLASH_COMMANDS)
    .union(Permissions::USE_EXTERNAL_APPS)
    .union(Permissions::USE_EMBEDDED_ACTIVITIES)
    .union(Permissions::CREATE_INVITE);
const LOOK: Permissions = Permissions::VIEW_CHANNEL.union(Permissions::READ_MESSAGE_HISTORY);
const BOT: Permissions = LOOK
    .union(Permissions::SEND_MESSAGES)
    .union(Permissions::EMBED_LINKS);

/// Who sees the channel: the verified roles, or everyone only when verification is off and the
/// server has no verified role (owner decision 11-15). Members can never write, react or post anything.
pub(crate) fn overwrites(
    gid: Id<GuildMarker>,
    bot: u64,
    verified: &[Id<RoleMarker>],
    verification_on: bool,
    staff: &[u64],
) -> Vec<PermissionOverwrite> {
    let everyone_sees = verified.is_empty() && !verification_on;
    let role = |id: u64, allow| PermissionOverwrite {
        allow,
        deny: Permissions::empty(),
        id: Id::new(id),
        kind: PermissionOverwriteType::Role,
    };
    let mut v = vec![
        PermissionOverwrite {
            allow: if everyone_sees {
                LOOK
            } else {
                Permissions::empty()
            },
            deny: if everyone_sees {
                MEMBER_DENY
            } else {
                MEMBER_DENY | Permissions::VIEW_CHANNEL
            },
            id: gid.cast(),
            kind: PermissionOverwriteType::Role,
        },
        PermissionOverwrite {
            allow: BOT,
            deny: Permissions::empty(),
            id: Id::new(bot),
            kind: PermissionOverwriteType::Member,
        },
    ];
    let everyone = gid.get();
    v.extend(
        verified
            .iter()
            .filter(|r| r.get() != everyone)
            .map(|r| role(r.get(), LOOK)),
    );
    v.extend(
        staff
            .iter()
            .filter(|s| **s != everyone && !verified.iter().any(|r| r.get() == **s))
            .map(|s| role(*s, LOOK)),
    );
    v
}

/// The configured verification roles, else the server's roles named "Member".
async fn verified_roles(
    app: &App,
    gid: Id<GuildMarker>,
    v: &VerificationCfg,
) -> Result<Vec<Id<RoleMarker>>> {
    if !v.roles.is_empty() {
        return Ok(v.roles.clone());
    }
    let roles = app.http.roles(gid).await?.models().await?;
    Ok(roles
        .into_iter()
        .filter(|r| r.name.eq_ignore_ascii_case("member"))
        .map(|r| r.id)
        .collect())
}

/// The newest saved config, not the cache: the cache can still miss the id this module just saved.
async fn latest(app: &App, gid: Id<GuildMarker>) -> Result<Value> {
    let doc: Option<Value> = sqlx::query_scalar(
        "select config from guild_config where guild_id = $1 order by version desc limit 1",
    )
    .bind(gid.get() as i64)
    .fetch_optional(&app.pool)
    .await?;
    Ok(doc.unwrap_or_else(|| json!({})))
}

/// The channel, or `None` when Discord says it is gone.
async fn fetch(app: &App, ch: Id<ChannelMarker>) -> Result<Option<Channel>> {
    match app.http.channel(ch).await.map_err(anyhow::Error::from) {
        Ok(r) => Ok(Some(r.model().await?)),
        Err(e) if http_err::code(&e) == Some(10003) => Ok(None),
        Err(e) => Err(e),
    }
}

async fn save_id(
    app: &App,
    gid: Id<GuildMarker>,
    id: Option<Id<ChannelMarker>>,
    default: bool,
) -> Result<()> {
    settings::save(app, gid, app.me.get(), &["tickets"], |doc| {
        if !doc["tickets"].is_object() {
            doc["tickets"] = json!({});
        }
        doc["tickets"]["public_channel_id"] = json!(id.map(|i| i.to_string()));
        if default {
            let panels = &mut doc["tickets"]["panels"];
            if !panels.is_array() {
                *panels = json!([]);
            }
            if let Some(p) = panels.as_array_mut().filter(|p| p.is_empty()) {
                p.extend(default_panels().as_array().cloned().unwrap_or_default());
            }
        }
        Ok(())
    })
    .await?
    .map_err(anyhow::Error::msg)?;
    Ok(())
}

/// Keeps the channel when it is on: made when missing, its overwrites and category put back
/// when they drifted, and its panel message posted again when it has none. Off deletes it.
/// Returns the channel it made, if any.
pub async fn ensure(app: &App, gid: Id<GuildMarker>) -> Result<Option<Id<ChannelMarker>>> {
    let lock = LOCKS.of(gid.get());
    let _one_at_a_time = lock.lock().await;
    let doc = latest(app, gid).await?;
    let t: TicketsCfg = serde_json::from_value(doc["tickets"].clone()).unwrap_or_default();
    let live = match t.public_channel_id {
        Some(c) => fetch(app, c).await?.filter(|ch| ch.guild_id == Some(gid)),
        None => None,
    };
    if !(t.enabled && t.public_channel) {
        if let Some(c) = t.public_channel_id {
            // Only the channel this module made: a config from elsewhere must never get another deleted.
            if live
                .as_ref()
                .is_some_and(|ch| ch.name.as_deref() == Some(NAME))
            {
                match app
                    .http
                    .delete_channel(c)
                    .await
                    .map_err(anyhow::Error::from)
                {
                    Ok(_) => {}
                    Err(e) if http_err::code(&e) == Some(10003) => {}
                    Err(e) => return Err(e),
                }
            }
            forget_posts(app, gid, c).await?;
            save_id(app, gid, None, false).await?;
            if let Some(cat) = t.category {
                drop_empty_category(app, gid, cat).await?;
            }
        }
        return Ok(None);
    }
    // A deleted or unset category is made again, or the channel could never be made.
    let Some(category) = super::ensure_category(app, gid).await? else {
        return Ok(None);
    };
    let v: VerificationCfg =
        serde_json::from_value(doc["verification"].clone()).unwrap_or_default();
    let verified = verified_roles(app, gid, &v).await?;
    let staff = staff_roles(app, gid).await?;
    let mut ows = overwrites(gid, app.me.get(), &verified, v.enabled, &staff);
    // No panel yet: the default one, which staff edit on the Tickets tab.
    let default = t.panels.is_empty();
    let fallback: Vec<TicketPanel> = serde_json::from_value(default_panels())?;
    let mut panels: Vec<&TicketPanel> = t.panels.iter().filter(|p| p.enabled).collect();
    if default {
        panels.extend(&fallback);
    }
    let look = crate::reply::stored_msg(app, gid, "ticket.panel").await;
    if let Some(ch) = live {
        // The quarantine role's deny is added by the channel create handler: keep it.
        let q = app.cfg(gid.get()).await?.antinuke.quarantine_role;
        ows.extend(
            ch.permission_overwrites
                .iter()
                .flatten()
                .filter(|o| Some(o.id.cast()) == q)
                .cloned(),
        );
        let key = |v: &[PermissionOverwrite]| {
            let mut k: Vec<_> = v
                .iter()
                .map(|o| (o.id.get(), o.allow.bits(), o.deny.bits()))
                .collect();
            k.sort_unstable();
            k
        };
        if key(&ows) != key(ch.permission_overwrites.as_deref().unwrap_or_default())
            || ch.parent_id != Some(category)
        {
            if crate::protecting::now(app, gid).await?.is_some() {
                // A lock holds denies of its own here: looked at again until it is over.
                let at = crate::app::now_secs() + AFTER_PROTECTION;
                let g = gid.get() as i64;
                brim_core::jobs::enqueue_once(&app.pool, g, crate::app::FOLLOW_JOB, at).await?;
            } else {
                app.http
                    .update_channel(ch.id)
                    .parent_id(Some(category))
                    .permission_overwrites(&ows)
                    .await?;
            }
        }
        sync_post(
            app,
            gid,
            ch.id,
            &panels,
            look.as_ref(),
            (&t.types, t.button_per_type),
        )
        .await?;
        return Ok(None);
    }
    // Protection first: a nuke revert may bring the deleted channel back, and a new one now would
    // make two. The next config save or start makes it when Brim no longer protects the server.
    if crate::protecting::now(app, gid).await?.is_some() {
        return Ok(None);
    }
    if let Some(old) = t.public_channel_id {
        forget_posts(app, gid, old).await?;
    }
    let ch = crate::make::channel(
        app,
        gid,
        NAME,
        ChannelType::GuildText,
        crate::make::own(&ows),
        json!({"parent_id": category}),
    )
    .await?;
    if let Err(e) = save_id(app, gid, Some(ch), default).await {
        // Unrecorded, it would be made again on every save: take it down.
        let _ = app.http.delete_channel(ch).await;
        return Err(e);
    }
    if !panels.is_empty() {
        // A failed post is tried again on the next save (`sync_post`).
        post(
            app,
            gid,
            ch,
            &panels,
            look.as_ref(),
            (&t.types, t.button_per_type),
        )
        .await?;
    }
    Ok(Some(ch))
}

/// Off also removes the ticket category, but only while it holds no channel and no ticket is
/// open (owner decision 11-15). The next ticket makes it again (`ensure_category`).
async fn drop_empty_category(
    app: &App,
    gid: Id<GuildMarker>,
    cat: Id<ChannelMarker>,
) -> Result<()> {
    let open: bool = sqlx::query_scalar(
        "select exists (select 1 from tickets where guild_id = $1 and status <> 'closed')",
    )
    .bind(gid.get() as i64)
    .fetch_one(&app.pool)
    .await?;
    let channels = app.http.guild_channels(gid).await?.models().await?;
    if open
        || channels.iter().any(|c| c.parent_id == Some(cat))
        || !channels.iter().any(|c| c.id == cat)
    {
        return Ok(());
    }
    match app
        .http
        .delete_channel(cat)
        .await
        .map_err(anyhow::Error::from)
    {
        Ok(_) => {}
        Err(e) if http_err::code(&e) == Some(10003) => {}
        Err(e) => return Err(e),
    }
    settings::save(app, gid, app.me.get(), &["tickets"], |doc| {
        if doc["tickets"]["category"] == json!(cat.to_string()) {
            doc["tickets"]["category"] = Value::Null;
        }
        Ok(())
    })
    .await?
    .map_err(anyhow::Error::msg)?;
    Ok(())
}

async fn forget_posts(app: &App, gid: Id<GuildMarker>, ch: Id<ChannelMarker>) -> Result<()> {
    sqlx::query("delete from ticket_panel_posts where guild_id = $1 and channel_id = $2")
        .bind(gid.get() as i64)
        .bind(ch.get() as i64)
        .execute(&app.pool)
        .await?;
    Ok(())
}

/// Whether `ch` is the public ticket channel while the setting is on.
pub async fn is_public(app: &App, gid: Id<GuildMarker>, ch: Id<ChannelMarker>) -> bool {
    app.cfg(gid.get()).await.is_ok_and(|c| {
        c.tickets.enabled && c.tickets.public_channel && c.tickets.public_channel_id == Some(ch)
    })
}

/// The body last put in each posted message, so a save that changed nothing edits nothing.
// shortcut: kept in memory, so the first save after a restart edits the post once; a column if that matters.
static SENT: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<u64, String>>> =
    std::sync::LazyLock::new(Default::default);

/// Panel posts of Brim were deleted: posted again at once. Once a minute per server at most, so
/// another bot that deletes each one gets no loop; a delete within that minute waits for its end.
pub(crate) async fn on_delete(app: &App, gid: Id<GuildMarker>, ids: &[i64]) -> Result<()> {
    {
        let mut sent = SENT.lock().unwrap_or_else(|e| e.into_inner());
        for id in ids {
            sent.remove(&(*id as u64));
        }
    }
    let now = crate::app::now_secs();
    let wait = {
        static LAST: LazyLock<std::sync::Mutex<std::collections::HashMap<u64, i64>>> =
            LazyLock::new(Default::default);
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        match last.get(&gid.get()) {
            Some(at) if now - at < 60 => Some(at + 60),
            _ => {
                last.insert(gid.get(), now);
                None
            }
        }
    };
    if let Some(at) = wait {
        let g = gid.get() as i64;
        brim_core::jobs::enqueue_once(&app.pool, g, crate::app::FOLLOW_JOB, at).await?;
        return Ok(());
    }
    ensure(app, gid).await?;
    Ok(())
}

/// The embed and buttons of the panel message, and the JSON they come from. `look`: the
/// server's edited `ticket.panel` entry.
fn body(
    panels: &[&TicketPanel],
    look: Option<&Value>,
    (types, per_type): (&[String], bool),
) -> Result<(Embed, Vec<Component>, String)> {
    let m = panel_message(panels, false, look, types, per_type);
    let components: Vec<Component> = serde_json::from_value(m["components"].clone())?;
    let mut e = m["embeds"][0].clone();
    e["type"] = json!("rich");
    let embed: Embed = serde_json::from_value(e)?;
    Ok((embed, components, m.to_string()))
}

/// Posts the panel message, or edits the posted one when the panels changed (the Tickets tab
/// edits the button and text there). A post someone deleted is posted again; posts staff
/// made with Publish are left as they are.
async fn sync_post(
    app: &App,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    panels: &[&TicketPanel],
    look: Option<&Value>,
    kinds: (&[String], bool),
) -> Result<()> {
    let posted: Vec<i64> = sqlx::query_scalar(
        "select message_id from ticket_panel_posts
         where guild_id = $1 and channel_id = $2 and posted_by = $3",
    )
    .bind(gid.get() as i64)
    .bind(ch.get() as i64)
    .bind(app.me.get() as i64)
    .fetch_all(&app.pool)
    .await?;
    // Every panel turned off: no button may stay that opens one.
    if panels.is_empty() {
        for m in posted {
            match app
                .http
                .delete_message(ch, Id::new(m as u64))
                .await
                .map_err(anyhow::Error::from)
            {
                Ok(_) => {}
                Err(e) if http_err::code(&e) == Some(10008) => {}
                Err(e) => return Err(e),
            }
            sqlx::query("delete from ticket_panel_posts where message_id = $1")
                .bind(m)
                .execute(&app.pool)
                .await?;
        }
        return Ok(());
    }
    let (embed, components, sent) = body(panels, look, kinds)?;
    let ids: Vec<String> = panels.iter().map(|p| p.id.clone()).collect();
    let mut live = false;
    for m in posted {
        let id = m as u64;
        if SENT.lock().unwrap_or_else(|e| e.into_inner()).get(&id) == Some(&sent) {
            live = true;
            continue;
        }
        let edit = app
            .http
            .update_message(ch, Id::new(id))
            .embeds(Some(std::slice::from_ref(&embed)))
            .components(Some(&components))
            .await
            .map_err(anyhow::Error::from);
        match edit {
            Ok(_) => {
                sqlx::query("update ticket_panel_posts set panels = $2 where message_id = $1")
                    .bind(m)
                    .bind(&ids)
                    .execute(&app.pool)
                    .await?;
                SENT.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(id, sent.clone());
                live = true;
            }
            Err(e) if http_err::code(&e) == Some(10008) => {
                sqlx::query("delete from ticket_panel_posts where message_id = $1")
                    .bind(m)
                    .execute(&app.pool)
                    .await?;
            }
            Err(e) => return Err(e),
        }
    }
    if live {
        return Ok(());
    }
    post(app, gid, ch, panels, look, kinds).await
}

async fn post(
    app: &App,
    gid: Id<GuildMarker>,
    ch: Id<ChannelMarker>,
    panels: &[&TicketPanel],
    look: Option<&Value>,
    kinds: (&[String], bool),
) -> Result<()> {
    let (embed, components, sent) = body(panels, look, kinds)?;
    let msg = app
        .http
        .create_message(ch)
        .embeds(&[embed])
        .components(&components)
        .allowed_mentions(Some(&AllowedMentions::default()))
        .await?
        .model()
        .await?;
    let ids: Vec<String> = panels.iter().map(|p| p.id.clone()).collect();
    sqlx::query(
        "insert into ticket_panel_posts (message_id, guild_id, channel_id, panels, posted_by)
         values ($1, $2, $3, $4, $5)",
    )
    .bind(msg.id.get() as i64)
    .bind(gid.get() as i64)
    .bind(ch.get() as i64)
    .bind(&ids)
    .bind(app.me.get() as i64)
    .execute(&app.pool)
    .await?;
    SENT.lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(msg.id.get(), sent);
    Ok(())
}

/// The one-time job of migration `4306_ticket_type_names.sql`: every panel message Brim posted on
/// this server shows and sends the new names of renamed ticket types (payload `names`: old to new).
pub(crate) const RENAME_JOB: &str = "ticket_type_rename";

/// Runs [`RENAME_JOB`]: edits each posted panel message, then keeps the public channel's post.
pub(crate) async fn rename_job(app: &App, gid: Id<GuildMarker>, payload: &Value) -> Result<()> {
    let names: Vec<(String, String)> = payload["names"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(old, new)| Some((old.clone(), new.as_str()?.to_string())))
        .collect();
    let posts: Vec<(i64, i64)> =
        sqlx::query_as("select message_id, channel_id from ticket_panel_posts where guild_id = $1")
            .bind(gid.get() as i64)
            .fetch_all(&app.pool)
            .await?;
    for (m, c) in posts {
        let (ch, msg) = (Id::<ChannelMarker>::new(c as u64), Id::new(m as u64));
        // Read as JSON: only the components change, and they go back as they came.
        let fetched = async { anyhow::Ok(app.http.message(ch, msg).await?.bytes().await?) };
        let message: Value = match fetched.await {
            Ok(b) => serde_json::from_slice(&b)?,
            // Deleted message or channel: the panel code drops such a post itself.
            Err(e) if matches!(http_err::code(&e), Some(10003 | 10008)) => continue,
            Err(e) => return Err(e),
        };
        let mut rows = message["components"].clone();
        if !rows.is_array() || !renamed(&mut rows, &names) {
            continue;
        }
        let rows: Vec<Component> = serde_json::from_value(rows)?;
        let edit = app
            .http
            .update_message(ch, msg)
            .components(Some(&rows))
            .await;
        match edit.map_err(anyhow::Error::from) {
            Ok(_) => {}
            Err(e) if matches!(http_err::code(&e), Some(10003 | 10008)) => {}
            Err(e) => return Err(e),
        }
    }
    ensure(app, gid).await?;
    Ok(())
}

/// Puts the new type names in a panel message's components: a button or menu label that is an old
/// name, and the type hash at the end of a button id or menu value. Returns whether it changed.
fn renamed(v: &mut Value, names: &[(String, String)]) -> bool {
    let mut changed = false;
    match v {
        Value::Array(a) => {
            for x in a {
                changed |= renamed(x, names);
            }
        }
        Value::Object(o) => {
            for (old, new) in names {
                if o.get("label").and_then(Value::as_str) == Some(old.as_str()) {
                    o.insert("label".into(), json!(new));
                    changed = true;
                }
                let (from, to) = (
                    format!(":{}", type_hash(old)),
                    format!(":{}", type_hash(new)),
                );
                for key in ["custom_id", "value"] {
                    if let Some(id) = o.get(key).and_then(Value::as_str) {
                        if let Some(head) = id.strip_suffix(from.as_str()) {
                            o.insert(key.into(), json!(format!("{head}{to}")));
                            changed = true;
                        }
                    }
                }
            }
            for x in o.values_mut() {
                changed |= renamed(x, names);
            }
        }
        _ => {}
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    fn per_type_buttons(names: &[&str]) -> Value {
        let b: Vec<Value> = names
            .iter()
            .map(|n| json!({"type": 2, "style": 1, "label": n, "custom_id": format!("tk2:open:help:{}", type_hash(n))}))
            .collect();
        json!([{"type": 1, "components": b}])
    }

    #[test]
    fn renamed_types_change_labels_and_ids_and_nothing_else() {
        let names = [("Report".to_string(), "Report a member".to_string())];
        let mut rows = per_type_buttons(&["Report", "Question"]);
        assert!(renamed(&mut rows, &names));
        assert_eq!(rows, per_type_buttons(&["Report a member", "Question"]));
        assert!(!renamed(&mut rows, &names));
        // A menu: the option label and its value.
        let mut menu = json!([{"type": 1, "components": [{"type": 3, "custom_id": "tk2:menu", "options": [
            {"label": "Report", "value": format!("help:{}", type_hash("Report"))},
            {"label": "Help", "value": "other"}]}]}]);
        assert!(renamed(&mut menu, &names));
        let o = &menu[0]["components"][0]["options"];
        assert_eq!(
            o[0],
            json!({"label": "Report a member", "value": format!("help:{}", type_hash("Report a member"))})
        );
        assert_eq!(o[1], json!({"label": "Help", "value": "other"}));
    }

    /// A server with both old default types, a panel that presets one, an open ticket, a form and a
    /// posted panel: the migration renames them all, and the job edits the posted buttons.
    #[tokio::test]
    async fn old_default_ticket_types_get_their_new_names() {
        let Some(t) = crate::test_support::T::new(625).await else {
            return;
        };
        let g = t.g(0).get() as i64;
        let cfg = json!({"tickets": {"enabled": false, "types": ["Report", "Appeal", "Question", "Other"],
            "panels": [{"id": "help", "name": "Help", "kind": "Report"}]}});
        t.server_config(0, t.owner(), cfg).await;
        // A type the owner named himself stays.
        let own = json!({"tickets": {"types": ["Report", "Report a member"]}});
        t.server_config(1, t.owner(), own).await;
        let mut tx = t.app.pool.begin().await.unwrap();
        for q in [
            "INSERT INTO tickets (guild_id, number, user_id, kind) VALUES ($1, 1, 5, 'Report')",
            "INSERT INTO tickets (guild_id, number, user_id, kind) VALUES ($1, 2, 6, 'Question')",
            "INSERT INTO forms (guild_id, kind, name, body, created_by) VALUES ($1, 'form', 'F', '{\"ticket_type\": \"Appeal\"}', 1)",
        ] {
            sqlx::query(q).bind(g).execute(&mut *tx).await.unwrap();
        }
        sqlx::raw_sql(include_str!(
            "../../../core/migrations/4306_ticket_type_names.sql"
        ))
        .execute(&mut *tx)
        .await
        .unwrap();
        let config = |guild: i64| {
            sqlx::query_scalar::<_, Value>(
                "SELECT config->'tickets' FROM guild_config WHERE guild_id = $1",
            )
            .bind(guild)
        };
        let tk = config(g).fetch_one(&mut *tx).await.unwrap();
        assert_eq!(
            tk["types"],
            json!(["Report a member", "Ban appeal", "Question", "Other"])
        );
        assert_eq!(tk["panels"][0]["kind"], "Report a member");
        let own = config(g + 1).fetch_one(&mut *tx).await.unwrap();
        assert_eq!(own["types"], json!(["Report", "Report a member"]));
        let kinds: Vec<String> =
            sqlx::query_scalar("SELECT kind FROM tickets WHERE guild_id = $1 ORDER BY number")
                .bind(g)
                .fetch_all(&mut *tx)
                .await
                .unwrap();
        assert_eq!(kinds, ["Report a member", "Question"]);
        let form: String =
            sqlx::query_scalar("SELECT body->>'ticket_type' FROM forms WHERE guild_id = $1")
                .bind(g)
                .fetch_one(&mut *tx)
                .await
                .unwrap();
        assert_eq!(form, "Ban appeal");
        let jobs: Vec<(i64, Value)> = sqlx::query_as(
            "SELECT guild_id, payload FROM scheduled_jobs WHERE kind = $1 AND guild_id BETWEEN $2 AND $2 + 9",
        )
        .bind(RENAME_JOB)
        .bind(g)
        .fetch_all(&mut *tx)
        .await
        .unwrap();
        assert_eq!(jobs.len(), 1, "{jobs:?}");
        assert_eq!(jobs[0].0, g);
        let payload = jobs[0].1.clone();
        assert_eq!(
            payload,
            json!({"names": {"Report": "Report a member", "Appeal": "Ban appeal"}})
        );
        // Undo it all: the test database is shared.
        tx.rollback().await.unwrap();
        // The job: the posted panel's buttons show and send the new names.
        let post = t.base + 70;
        sqlx::query("INSERT INTO ticket_panel_posts (message_id, guild_id, channel_id, panels, posted_by) VALUES ($1, $2, 1, '{help}', 1)")
            .bind(post as i64)
            .bind(g)
            .execute(&t.app.pool)
            .await
            .unwrap();
        let body = json!({"id": post.to_string(), "channel_id": "1",
            "components": per_type_buttons(&["Report", "Appeal", "Question"])});
        t.set(|m| {
            m.messages.insert(post.to_string(), body);
        });
        rename_job(&t.app, t.g(0), &payload).await.unwrap();
        let patch = format!("PATCH /channels/1/messages/{post}");
        assert_eq!(t.calls(&patch), 1);
        let sent = t
            .mock
            .lock()
            .unwrap()
            .log
            .iter()
            .find(|l| l.starts_with(&patch))
            .cloned()
            .unwrap();
        for n in ["Report a member", "Ban appeal", "Question"] {
            assert!(
                sent.contains(&format!("\"{n}\"")) && sent.contains(&type_hash(n)),
                "{n}: {sent}"
            );
        }
        assert!(
            !sent.contains("\"Report\"") && !sent.contains(&type_hash("Appeal")),
            "{sent}"
        );
        sqlx::query("DELETE FROM ticket_panel_posts WHERE guild_id = $1")
            .bind(g)
            .execute(&t.app.pool)
            .await
            .unwrap();
        t.cleanup().await;
    }

    /// A deleted panel post comes back at once, and a lock's denies on the channel stay until
    /// the lock is over.
    #[tokio::test]
    async fn the_public_channel_gets_its_button_back_and_keeps_a_locks_denies() {
        use crate::test_support::{Live, T};
        let Some(t) = T::new(754).await else {
            return;
        };
        let gid = t.g(0);
        let g = gid.get();
        t.server_config(
            0,
            t.owner(),
            json!({"tickets": {"enabled": true, "public_channel": true}}),
        )
        .await;
        t.exec("DELETE FROM ticket_panel_posts WHERE guild_id = $1")
            .await;
        t.exec("DELETE FROM lock_snapshots WHERE guild_id = $1")
            .await;
        t.set(|m| {
            m.live.insert(g, Live::new(g, t.owner(), 0));
        });
        // The mock gives every message the id 1.
        sqlx::query("DELETE FROM ticket_panel_posts WHERE message_id = 1")
            .execute(&t.app.pool)
            .await
            .unwrap();
        let ch = ensure(&t.app, gid).await.unwrap().unwrap();
        t.exec("UPDATE ticket_panel_posts SET message_id = $1 + 1 WHERE guild_id = $1")
            .await;
        let posted = || async {
            sqlx::query_scalar::<_, i64>(
                "SELECT message_id FROM ticket_panel_posts WHERE guild_id = $1",
            )
            .bind(g as i64)
            .fetch_all(&t.app.pool)
            .await
            .unwrap()
        };
        let first = posted().await;
        assert_eq!(first, [g as i64 + 1]);
        let sends = format!("POST /channels/{ch}/messages");
        let sent = t.calls(&sends);
        t.set(|m| {
            m.gone_messages.push(first[0] as u64);
        });
        let deleted = serde_json::from_value(json!({"guild_id": gid.to_string(),
            "channel_id": ch.to_string(), "id": first[0].to_string()}))
        .unwrap();
        let ev = twilight_gateway::Event::MessageDelete(deleted);
        crate::events::handle(t.app.clone(), ev, Default::default()).await;
        assert_eq!(t.calls(&sends), sent + 1);

        let lock = brim_automod::lockdown::Snapshot {
            kind: Some(brim_automod::lockdown::LockKind::Blind),
            ..Default::default()
        };
        brim_automod::store::save_lock(&t.app.pool, g, &lock)
            .await
            .unwrap();
        crate::lockdown::forget_locks(g);
        // As the lock does: the channel is hidden by a deny of its own.
        t.set(|m| {
            let channels = &mut m.live.get_mut(&g).unwrap().channels;
            let c = channels.iter_mut().find(|c| c["name"] == NAME).unwrap();
            c["permission_overwrites"] =
                json!([{"id": g.to_string(), "type": 0, "allow": "0", "deny": "1024"}]);
        });
        let edits = format!("PATCH /channels/{ch}");
        let before = t.calls(&edits);
        ensure(&t.app, gid).await.unwrap();
        assert_eq!(t.calls(&edits), before);
        assert_eq!(t.take(crate::app::FOLLOW_JOB).await.len(), 1);
        t.exec("DELETE FROM lock_snapshots WHERE guild_id = $1")
            .await;
        crate::lockdown::forget_locks(g);
        ensure(&t.app, gid).await.unwrap();
        assert_eq!(t.calls(&edits), before + 1);
        t.cleanup().await;
    }

    #[test]
    fn members_only_look_and_everyone_sees_it_only_without_verification() {
        let g = Id::new(1);
        let verified = [Id::new(5)];
        let o = overwrites(g, 2, &verified, true, &[7, 5]);
        let everyone = o.iter().find(|o| o.id == g.cast()).unwrap();
        assert!(everyone
            .deny
            .contains(Permissions::VIEW_CHANNEL | MEMBER_DENY));
        let v = o.iter().find(|o| o.id.get() == 5).unwrap();
        assert_eq!(v.allow, LOOK);
        assert!(
            o.iter().filter(|o| o.id.get() == 5).count() == 1,
            "a staff role that is also verified is listed once"
        );
        assert!(
            o.iter()
                .all(|o| o.id.get() == 2 || !o.allow.intersects(MEMBER_DENY)),
            "only the bot may write"
        );
        // Verification off and no verified role: everyone sees it, still read only.
        let o = overwrites(g, 2, &[], false, &[]);
        assert_eq!(o[0].allow, LOOK);
        assert!(o[0].deny.contains(MEMBER_DENY) && !o[0].deny.contains(Permissions::VIEW_CHANNEL));
        // Verification on with no role: hidden.
        assert!(overwrites(g, 2, &[], true, &[])[0]
            .deny
            .contains(Permissions::VIEW_CHANNEL));
    }

    #[test]
    fn the_panel_message_buttons_parse() {
        let ps: Vec<TicketPanel> = serde_json::from_value(default_panels()).unwrap();
        let refs: Vec<&TicketPanel> = ps.iter().collect();
        let m = panel_message(&refs, false, None, &[], false);
        let c: Vec<Component> = serde_json::from_value(m["components"].clone()).unwrap();
        assert_eq!(c.len(), 1);
        // The default look and an edited one both become a Discord embed.
        let (e, _, _) = body(&refs, None, (&[], false)).unwrap();
        assert!(e.footer.is_some() && e.description.is_some());
        let own = json!({"content": "", "embeds": [{"title": "Help desk", "description": "{tk_panels}", "color": 1}]});
        let (e, _, _) = body(&refs, Some(&own), (&[], false)).unwrap();
        assert_eq!(e.title.as_deref(), Some("Help desk"));
    }
}
