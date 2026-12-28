//! The channel of a form that opens later (see `brim_core::forms::channel`): Brim makes it when
//! staff ask, posts the form's button there when the form opens, and takes both away when the form
//! closes. A picked channel is never changed; only Brim's own post goes. One job brings the channel
//! and the post in line with the form's state, so it is the same after any change or retry.
use anyhow::Result;
use brim_core::{
    forms::{self as store, Mode, Phase},
    permits,
};
use serde_json::{json, Value};
use twilight_model::{
    channel::{
        message::{AllowedMentions, Component, Embed},
        permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
        ChannelType,
    },
    guild::Permissions,
    id::{
        marker::{ChannelMarker, GuildMarker, MessageMarker},
        Id,
    },
};

use crate::{app::App, http_err};

/// A non-refusal failure (Discord down) is tried this often before the issue line says so.
const TRIES: i32 = 3;

const READ: Permissions = Permissions::VIEW_CHANNEL.union(Permissions::READ_MESSAGE_HISTORY);
const WRITE: Permissions = READ
    .union(Permissions::SEND_MESSAGES)
    .union(Permissions::EMBED_LINKS)
    .union(Permissions::ATTACH_FILES)
    .union(Permissions::ADD_REACTIONS);
const NO_WRITE: Permissions = Permissions::SEND_MESSAGES
    .union(Permissions::SEND_MESSAGES_IN_THREADS)
    .union(Permissions::CREATE_PUBLIC_THREADS)
    .union(Permissions::CREATE_PRIVATE_THREADS);

fn grant(
    id: u64,
    kind: PermissionOverwriteType,
    allow: Permissions,
    deny: Permissions,
) -> PermissionOverwrite {
    PermissionOverwrite {
        allow,
        deny,
        id: Id::new(id),
        kind,
    }
}

/// Members read, only staff (the Manage Forms permit) and Brim write. When the form names roles
/// that may answer, only those roles and staff see the channel. `members` are the roles the
/// standard set lets in (main and bot roles) while verification gives a main role: with them
/// @everyone cannot see the channel, as in every channel of the server.
fn overwrites(
    gid: Id<GuildMarker>,
    bot: u64,
    staff: &[u64],
    only: &[u64],
    restricted: bool,
    members: &[u64],
) -> Vec<PermissionOverwrite> {
    use PermissionOverwriteType::{Member, Role};
    let shut = restricted || !members.is_empty();
    let everyone = if !shut {
        grant(gid.get(), Role, READ, NO_WRITE)
    } else {
        grant(
            gid.get(),
            Role,
            Permissions::empty(),
            Permissions::VIEW_CHANNEL | NO_WRITE,
        )
    };
    let mut v = vec![grant(bot, Member, WRITE, Permissions::empty())];
    // One overwrite for each id (staff win), and none for @everyone again.
    let mut seen = std::collections::HashSet::from([gid.get(), bot]);
    v.extend(
        staff
            .iter()
            .filter(|r| seen.insert(**r))
            .map(|r| grant(*r, Role, WRITE, Permissions::empty())),
    );
    v.extend(
        only.iter()
            .chain(members)
            .filter(|r| seen.insert(**r))
            .map(|r| grant(*r, Role, READ, NO_WRITE)),
    );
    // @everyone goes last: a refused role write must not leave the channel hidden from all.
    v.push(everyone);
    v
}

/// The roles the standard set lets into a channel open to members: the main roles and the bot
/// roles, or none while the standard set may not run (`brim_core::shapes::gate`).
async fn open_set(app: &App, gid: Id<GuildMarker>) -> Vec<u64> {
    let Ok(cfg) = app.cfg(gid.get()).await else {
        return vec![];
    };
    let Ok(info) = app.guild_info(gid).await else {
        return vec![];
    };
    // A deleted main role lets nobody in: only live ones count.
    let main: Vec<u64> = (cfg.lockdown.main_roles.iter())
        .filter(|r| info.roles.contains_key(*r))
        .map(|r| r.get())
        .collect();
    let given: Vec<u64> = cfg.verification.roles.iter().map(|r| r.get()).collect();
    if brim_core::shapes::gate(cfg.verification.enabled, &main, &given).is_some() {
        return vec![];
    }
    let bots: Vec<u64> = info.bots.iter().map(|r| r.get()).collect();
    brim_core::shapes::open(gid.get(), &main, &bots)
        .iter()
        .filter(|o| o.target != gid.get())
        .map(|o| o.target)
        .collect()
}

fn id_of(v: &Value, key: &str) -> Option<Id<ChannelMarker>> {
    v[key].as_u64().and_then(Id::new_checked)
}

/// Removes a post or a channel. A thing that is gone already is fine.
async fn remove(
    app: &App,
    gid: Id<GuildMarker>,
    channel: Id<ChannelMarker>,
    message: Option<i64>,
    channel_too: bool,
) -> Result<()> {
    if let Some(m) = message.and_then(|m| Id::<MessageMarker>::new_checked(m as u64)) {
        match app.http.delete_message(channel, m).await {
            Err(e) if !http_err::gone(&e) => return Err(e.into()),
            _ => {}
        }
    }
    if channel_too {
        // Brim's own removal: the gateway event it causes is not a nuke.
        crate::verify::given::mark_own(gid, channel.get());
        match app.http.delete_channel(channel).await {
            Err(e) if !http_err::gone(&e) => return Err(e.into()),
            _ => {}
        }
    }
    Ok(())
}

async fn make(app: &App, gid: Id<GuildMarker>, f: &store::Form) -> Result<Id<ChannelMarker>> {
    let g = gid.get() as i64;
    let roles = |v: Vec<i64>| v.into_iter().map(|r| r as u64).collect::<Vec<_>>();
    let staff = crate::tickets::live_roles(
        app,
        gid,
        roles(permits::roles_with(&app.pool, g, "forms").await?),
    )
    .await;
    let who = &f.body.who;
    let only: Vec<u64> = if who.required.is_empty() {
        vec![]
    } else {
        who.required
            .iter()
            .chain(&who.bypass)
            .map(|r| r.get())
            .collect()
    };
    let only = crate::tickets::live_roles(app, gid, only).await;
    // A form that names roles stays closed to everyone else, also when those roles are gone.
    let restricted = !who.required.is_empty();
    // A form open to all follows the standard set, so members who have not verified see no
    // channel (the Overview check leaves a form channel out, so nothing else would catch it).
    let open = if restricted {
        vec![]
    } else {
        open_set(app, gid).await
    };
    let ows = overwrites(gid, app.me.get(), &staff, &only, restricted, &open);
    let name = store::channel_name(&f.name);
    // Brim adopts only the channel id it stored, never a channel found by its topic: anyone with
    // Manage Channels can write a topic, and Brim later deletes a made channel as its own.
    let marker = format!("Brim form #{}", f.id);
    let made = crate::make::channel(
        app,
        gid,
        &name,
        ChannelType::GuildText,
        crate::make::own(&ows),
        json!({"topic": marker, "position": 0}),
    )
    .await?;
    Ok(made)
}

/// The panel post: the form's one button, as every panel of the Forms page.
async fn panel_body(
    app: &App,
    gid: Id<GuildMarker>,
    f: &store::Form,
) -> Result<(String, Vec<Embed>, Vec<Component>)> {
    let btn = store::Btn {
        form: f.id,
        ..Default::default()
    };
    let look = crate::reply::stored_msg(app, gid, "form.panel").await;
    let m = store::panel_message(
        &[btn],
        &[(f.name.clone(), f.description.clone())],
        &[f.body
            .ways
            .web
            .then(|| store::web_link(gid.get() as i64, f.id))
            .flatten()],
        look.as_ref(),
    );
    let (content, embeds) = brim_logging::overlay::parts(&m);
    let rows = serde_json::from_value(m["components"].clone())
        .map_err(|e| anyhow::anyhow!("panel buttons: {e}"))?;
    Ok((content, embeds, rows))
}

async fn post(
    app: &App,
    gid: Id<GuildMarker>,
    f: &store::Form,
    channel: Id<ChannelMarker>,
) -> Result<i64> {
    let (content, embeds, rows) = panel_body(app, gid, f).await?;
    let sent = app
        .http
        .create_message(channel)
        .content(&content)
        .embeds(&embeds)
        .components(&rows)
        .allowed_mentions(Some(&AllowedMentions::default()))
        .await?
        .model()
        .await?;
    Ok(sent.id.get() as i64)
}

/// Writes the form as it is now into its post. A post that was deleted stays deleted.
async fn redraw(
    app: &App,
    gid: Id<GuildMarker>,
    f: &store::Form,
    channel: Id<ChannelMarker>,
    message: i64,
) -> Result<()> {
    let Some(message) = Id::new_checked(message as u64) else {
        return Ok(());
    };
    let (content, embeds, rows) = panel_body(app, gid, f).await?;
    let r = app
        .http
        .update_message(channel, message)
        .content(Some(&content))
        .embeds(Some(&embeds))
        .components(Some(&rows))
        .allowed_mentions(Some(&AllowedMentions::default()))
        .await;
    match r.map(drop).map_err(anyhow::Error::from) {
        Err(e) if http_err::code(&e) != Some(10008) => Err(e),
        _ => Ok(()),
    }
}

/// Why Brim cannot, in words for the Forms list.
fn issue(e: &anyhow::Error, made: bool) -> String {
    match http_err::code(e) {
        Some(30013) => {
            "Brim could not make the channel: the server has the most channels Discord allows."
                .into()
        }
        Some(10003) => "The channel does not exist anymore.".into(),
        _ if made => "Brim could not make the channel: it needs Manage Channels.".into(),
        _ => {
            "Brim cannot post in the channel: it needs View Channel and Send Messages there.".into()
        }
    }
}

pub(crate) async fn job(app: &App, gid: Id<GuildMarker>, attempts: i32, p: &Value) -> Result<()> {
    if let Some(gone) = p.get("gone") {
        // A deleted form: Brim's post goes, and so does a channel Brim made.
        if let Some(c) = id_of(gone, "channel") {
            remove(app, gid, c, gone["message"].as_i64(), gone["made"] == true).await?;
        }
        return Ok(());
    }
    let Some(id) = p["id"].as_i64() else {
        return Ok(());
    };
    let Some(f) = store::get(&app.pool, gid.get() as i64, id).await? else {
        return Ok(());
    };
    match run(app, gid, f.clone()).await {
        Ok(()) => store::set_issue(&app.pool, id, None).await,
        Err(e) if http_err::refused(&e) || attempts >= TRIES => {
            tracing::warn!(?e, %gid, form = id, "the form's channel failed");
            let making = f.body.channel.mode == Mode::Made && f.channel_id.is_none();
            store::set_issue(&app.pool, id, Some(&issue(&e, making))).await?;
            // A channel Brim made must go when its form closes: keep trying (the scheduler's limit
            // applies) instead of leaving it behind.
            if f.channel_made && f.phase(sqlx::types::chrono::Utc::now()) == Phase::Closed {
                return Err(e);
            }
            Ok(())
        }
        Err(e) => Err(e),
    }
}

async fn run(app: &App, gid: Id<GuildMarker>, f: store::Form) -> Result<()> {
    let choice = &f.body.channel;
    let phase = f.phase(sqlx::types::chrono::Utc::now());
    let picked = choice
        .id
        .filter(|_| choice.mode == Mode::Pick)
        .map(|c| c.get() as i64);
    let (mut channel, mut made, mut panel) = (f.channel_id, f.channel_made, f.channel_panel);
    // What Brim holds that the form no longer asks for: a post in another channel, a made channel
    // of a closed form or of another choice. A picked channel itself stays.
    let keep_made = choice.mode == Mode::Made && phase != Phase::Closed && made;
    let keep_pick = picked.is_some() && channel == picked;
    if keep_pick && made {
        // Staff picked the channel Brim made: it is theirs now and is never removed.
        made = false;
        store::record(&app.pool, f.id, channel, false, panel).await?;
    }
    if let Some(c) = channel
        .filter(|_| !(keep_made || keep_pick))
        .and_then(|c| Id::new_checked(c as u64))
    {
        remove(app, gid, c, panel, made).await?;
        (channel, made, panel) = (None, false, None);
        store::record(&app.pool, f.id, None, false, None).await?;
    }
    // A post that is not due: the form is not open.
    if let (Some(c), Some(m)) = (channel.and_then(|c| Id::new_checked(c as u64)), panel) {
        if phase != Phase::Open {
            remove(app, gid, c, Some(m), false).await?;
            panel = None;
            store::record(&app.pool, f.id, channel, made, None).await?;
        }
    }
    if channel.is_none() {
        let new = match choice.mode {
            Mode::Made if phase != Phase::Closed => {
                made = true;
                Some(make(app, gid, &f).await?.get() as i64)
            }
            Mode::Pick => picked,
            _ => None,
        };
        if new.is_some() {
            channel = new;
            if !store::record(&app.pool, f.id, channel, made, None).await? {
                // The form was deleted while the channel was made: nobody else knows it.
                if let (true, Some(c)) = (made, channel.and_then(|c| Id::new_checked(c as u64))) {
                    remove(app, gid, c, None, true).await?;
                }
                return Ok(());
            }
        }
    }
    if let (Some(c), Phase::Open) = (channel.and_then(|c| Id::new_checked(c as u64)), phase) {
        match panel {
            // The name, the description or the website way may have changed.
            Some(m) => redraw(app, gid, &f, c, m).await?,
            None => {
                let m = post(app, gid, &f, c).await?;
                store::record(&app.pool, f.id, channel, made, Some(m)).await?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::T;
    use brim_core::forms::Choice;
    use serde_json::json;
    use sqlx::types::chrono::Utc;

    async fn make_form(t: &T, mode: Mode, pick: Option<u64>, opens_in: Option<i64>) -> i64 {
        let mut s = store::Starter::StaffApplication.setup();
        s.body.channel = Choice {
            mode,
            id: pick.and_then(Id::new_checked),
        };
        s.opens_at = opens_in.map(|m| Utc::now() + std::time::Duration::from_secs(m as u64 * 60));
        store::create(&t.app.pool, t.g(0).get() as i64, 9, &s)
            .await
            .unwrap()
            .unwrap()
    }

    async fn run_job(t: &T, form: i64) {
        job(&t.app, t.g(0), 1, &json!({"id": form})).await.unwrap();
    }

    async fn row(t: &T, form: i64) -> store::Form {
        store::get(&t.app.pool, t.g(0).get() as i64, form)
            .await
            .unwrap()
            .unwrap()
    }

    #[tokio::test]
    async fn a_saved_change_is_written_into_the_posted_button() {
        let Some(t) = T::new(794).await else { return };
        let g = t.g(0).get() as i64;
        let form = make_form(&t, Mode::Pick, Some(t.base + 9), None).await;
        run_job(&t, form).await;
        let edit = format!("PATCH /channels/{}/messages/1", t.base + 9);
        assert_eq!(t.calls(&edit), 0);
        let mut s = row(&t, form).await.setup();
        s.name = "Renamed form".into();
        store::update(&t.app.pool, g, form, &s)
            .await
            .unwrap()
            .unwrap();
        run_job(&t, form).await;
        assert_eq!(t.calls(&edit), 1);
        assert_eq!(t.calls("Renamed form"), 1);
        // A deleted post is no failed job and is not posted again.
        t.set(|m| m.gone_messages.push(1));
        run_job(&t, form).await;
        assert_eq!(
            t.calls(&format!("POST /channels/{}/messages", t.base + 9)),
            1
        );
        t.cleanup().await;
    }

    #[tokio::test]
    async fn a_made_channel_exists_while_planned_gets_the_button_at_open_and_goes_at_close() {
        let Some(t) = T::new(825).await else { return };
        let g = t.g(0).get() as i64;
        let form = make_form(&t, Mode::Made, None, Some(60)).await;
        // Saved with an open time ahead: the channel is made at once, no button yet.
        assert_eq!(
            t.take(store::CHANNEL_JOB).await.len(),
            1,
            "saving queued one job"
        );
        run_job(&t, form).await;
        let f = row(&t, form).await;
        assert_eq!(
            (f.channel_id, f.channel_made, f.channel_panel),
            (Some(t.base as i64 + 610), true, None)
        );
        assert_eq!(
            t.calls(&format!("POST /channels/{}/messages", t.base + 610)),
            0
        );
        // Running it again changes nothing: no second channel.
        run_job(&t, form).await;
        assert_eq!(t.calls(&format!("POST /guilds/{g}/channels")), 1);
        // The open time passes: the open job sets it, the button is posted in the channel.
        sqlx::query("UPDATE forms SET open = true WHERE id = $1")
            .bind(form)
            .execute(&t.app.pool)
            .await
            .unwrap();
        run_job(&t, form).await;
        let f = row(&t, form).await;
        assert_eq!(f.channel_panel, Some(1));
        assert!(
            store::on_panel(&t.app.pool, g, 1, form).await.unwrap(),
            "its button works"
        );
        assert!(!store::on_panel(&t.app.pool, g, 2, form).await.unwrap());
        // Accepting switched off by hand: the channel goes.
        let mut s = f.setup();
        s.open = false;
        store::update(&t.app.pool, g, form, &s)
            .await
            .unwrap()
            .unwrap();
        run_job(&t, form).await;
        let f = row(&t, form).await;
        assert_eq!(
            (f.channel_id, f.channel_made, f.channel_panel),
            (None, false, None)
        );
        assert_eq!(t.calls(&format!("DELETE /channels/{} ", t.base + 610)), 1);
        // Switched on again: a new channel and the button.
        s.open = true;
        s.opens_at = None;
        store::update(&t.app.pool, g, form, &s)
            .await
            .unwrap()
            .unwrap();
        run_job(&t, form).await;
        let f = row(&t, form).await;
        assert_eq!(
            (f.channel_id, f.channel_made, f.channel_panel),
            (Some(t.base as i64 + 611), true, Some(1))
        );
        // Deleting the form removes the channel too.
        assert!(store::delete(&t.app.pool, g, form).await.unwrap().is_some());
        for (_, p, _) in t.take(store::CHANNEL_JOB).await {
            if p.get("gone").is_some() {
                job(&t.app, t.g(0), 1, &p).await.unwrap();
            }
        }
        assert_eq!(t.calls(&format!("DELETE /channels/{} ", t.base + 611)), 1);
        t.cleanup().await;
    }

    #[tokio::test]
    async fn a_picked_channel_is_never_removed_and_only_the_button_goes() {
        let Some(t) = T::new(826).await else { return };
        let g = t.g(0).get() as i64;
        let form = make_form(&t, Mode::Pick, Some(700), None).await;
        // Open now: the button is posted in the picked channel, nothing is made.
        run_job(&t, form).await;
        let f = row(&t, form).await;
        assert_eq!(
            (f.channel_id, f.channel_made, f.channel_panel),
            (Some(700), false, Some(1))
        );
        assert_eq!(t.calls(&format!("POST /guilds/{g}/channels")), 0);
        // Another picked channel: the button moves.
        let mut s = f.setup();
        s.body.channel.id = Id::new_checked(701);
        store::update(&t.app.pool, g, form, &s)
            .await
            .unwrap()
            .unwrap();
        run_job(&t, form).await;
        let f = row(&t, form).await;
        assert_eq!((f.channel_id, f.channel_panel), (Some(701), Some(1)));
        assert_eq!(
            t.calls("DELETE /channels/700 "),
            0,
            "a picked channel stays"
        );
        // Closed: the button goes, the channel stays and is still remembered.
        s.open = false;
        store::update(&t.app.pool, g, form, &s)
            .await
            .unwrap()
            .unwrap();
        run_job(&t, form).await;
        let f = row(&t, form).await;
        assert_eq!((f.channel_id, f.channel_panel), (Some(701), None));
        assert_eq!(t.calls("DELETE /channels/701 "), 0);
        // Choosing None forgets it.
        s.body.channel = Choice::default();
        store::update(&t.app.pool, g, form, &s)
            .await
            .unwrap()
            .unwrap();
        run_job(&t, form).await;
        assert_eq!(row(&t, form).await.channel_id, None);
        t.cleanup().await;
    }

    #[tokio::test]
    async fn a_refused_channel_shows_an_issue_line_and_the_form_keeps_working() {
        let Some(t) = T::new(827).await else { return };
        let form = make_form(&t, Mode::Pick, Some(700), None).await;
        t.set(|m| m.fail_channels.push(700));
        run_job(&t, form).await;
        let f = row(&t, form).await;
        assert!(f.open, "the form is open");
        assert!(
            f.channel_issue
                .as_deref()
                .is_some_and(|i| i.contains("Send Messages")),
            "{:?}",
            f.channel_issue
        );
        t.set(|m| m.fail_channels.clear());
        run_job(&t, form).await;
        let f = row(&t, form).await;
        assert_eq!((f.channel_issue, f.channel_panel), (None, Some(1)));
        t.cleanup().await;
    }

    /// S25: a form open to all follows the standard set while verification gives a main role:
    /// @everyone cannot see it, the main and bot roles read it, and @everyone is written last.
    #[test]
    fn an_open_form_channel_is_hidden_from_everyone_and_everyone_goes_last() {
        let (g, me) = (Id::new(1), 7);
        let ows = overwrites(g, me, &[30], &[], false, &[40, 41]);
        let ids: Vec<u64> = ows.iter().map(|o| o.id.get()).collect();
        assert_eq!(ids, [7, 30, 40, 41, 1]);
        let everyone = ows.last().unwrap();
        assert!(everyone.deny.contains(Permissions::VIEW_CHANNEL));
        assert!(ows[2].allow.contains(READ) && ows[3].allow.contains(READ));
        // Without the standard set (verification off) the form stays readable by everyone.
        let open = overwrites(g, me, &[30], &[], false, &[]);
        assert!(open.last().unwrap().allow.contains(READ));
    }
}
