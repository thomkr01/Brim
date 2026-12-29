//! Edit in Discord on the dashboard (`brim_core::discord_edit`): start, end, Save and Discard, and
//! the Overview rows. Who: Trusted Admin and above, or the permit perm "Edit Channels in Discord";
//! a start, Save and Discard need a fresh 2FA code. Save is the one place below the Owner that sets
//! channel access: only the channels of the mode, only with Brim's own shapes, never an existing
//! channel opened wider, and the Owner is told after it. The Channel Setup page itself stays Owner
//! and Extra Owner. Discord work goes through the Channel Setup push, inside Discord's limits.
use crate::{
    access::Level,
    api::{log_by, staff, Res},
    auth::Sess,
    channels, layout, push_queue, store, ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    routing::{get, post},
    Json, Router,
};
use brim_antinuke::{ChannelImg, Image, CATEGORY};
use brim_core::discord_edit::{self as mode, Mode, Pick};
use brim_core::push::{
    channels::{normalized, World},
    layout as pl,
};
use reqwest::Method;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// Overview Fix: end the mode now.
pub(crate) const END_FIX: &str = "discord_edit_end";
/// Overview Fix: save the changes with the default answers.
pub(crate) const SAVE_FIX: &str = "discord_edit_save";

pub fn routes() -> Router<AppState> {
    let r = "/api/guilds/{guild}/discord-edit";
    Router::new()
        .route(r, get(state).post(start))
        .route(&format!("{r}/end"), post(end))
        .route(&format!("{r}/save"), post(save))
        .route(&format!("{r}/discard"), post(discard))
}

/// Trusted Admin and above, or the permit perm; `write` also needs a fresh 2FA code.
async fn who(st: &AppState, s: &Sess, guild: i64, write: bool) -> Result<Level, ApiError> {
    let l = staff(st, s, guild, &[mode::PERM]).await?;
    if write && !s.stepped_up_for(guild) {
        return Err(ApiError::StepUp);
    }
    Ok(l)
}

/// Channel Setup edits and pushes, and Auto Setup, wait while the mode is on: the work in Discord
/// and a draft would cross.
pub(crate) async fn not_on(st: &AppState, guild: i64) -> Result<(), ApiError> {
    match mode::get(&st.db, guild).await? {
        Some(m) if m.on() => Err(ApiError::Busy(
            "Edit in Discord is on. Save or discard its work first.",
        )),
        _ => Ok(()),
    }
}

/// The saved layout: its version and image with index positions, as the live channels have.
async fn saved(st: &AppState, guild: i64) -> Result<Option<(i32, Image)>, ApiError> {
    Ok(pl::newest(&st.db, guild).await?.map(|(v, img, ..)| {
        let mut img = img.0;
        img.channels = normalized(img.channels);
        (v, img)
    }))
}

/// The channels Save and Discard work on, and the saved layout with today's ids. A channel that
/// Brim made again (an anti-nuke revert, the Revert Center, a backup load) is no deletion: its new
/// id stands in the layout.
fn scope(m: &Mode, w: &World, saved: Option<(i32, Image)>) -> (Vec<u64>, Option<(i32, Image)>) {
    let old = saved.as_ref().map_or(&[][..], |s| &s.1.channels[..]);
    let ids = mode::ids(&m.touched, &w.channels, old, &w.temp.open);
    let saved = saved.map(|(version, image)| {
        let live = Image {
            guild: w.ctx.guild,
            roles: w.ctx.roles.clone(),
            channels: w.channels.clone(),
            ..Default::default()
        };
        (version, mode::as_now(&image, &live, &m.made))
    });
    (ids, saved)
}

/// A display name of a member, or their id.
async fn name_of(st: &AppState, user: i64) -> String {
    match st.discord.user(user).await {
        Ok(Some(u)) => u["global_name"]
            .as_str()
            .or(u["username"].as_str())
            .unwrap_or_default()
            .to_string(),
        _ => user.to_string(),
    }
}

/// The card's state: the mode, who started it, and while it has changes the Save list with the
/// roles a channel may be limited to.
async fn state(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    who(&st, &s, guild, false).await?;
    let m = mode::get(&st.db, guild).await?;
    let mut out = json!({
        "mode": m,
        "minutes": {"min": mode::MINUTES.0, "max": mode::MINUTES.1, "default": mode::DEFAULT_MINUTES},
        "you": s.user_id.to_string(),
    });
    if let Some(m) = &m {
        out["by_name"] = json!(name_of(&st, m.started_by).await);
    }
    if let Some(m) = m.filter(|m| m.unsaved()) {
        let (w, _) = channels::world_live(&st, guild).await?;
        let (ids, saved) = scope(&m, &w, saved(&st, guild).await?);
        let saved = saved.map(|s| s.1.channels).unwrap_or_default();
        let verified = !w.ctx.setup.main_roles.is_empty();
        out["changes"] = json!(mode::changes(&ids, &w.channels, &saved, &m.made, &w.ctx));
        out["verified"] = json!(verified);
        let roles: Vec<Value> = w
            .ctx
            .roles
            .iter()
            .filter(|r| w.ctx.pickable(r.id) && !r.managed)
            .map(|r| json!([r.id.to_string(), r.name]))
            .collect();
        out["roles"] = json!(roles);
    }
    Ok(Json(out))
}

/// Channel Setup and Auto Setup are idle: no draft, no push, no Auto Setup run.
async fn setup_idle(st: &AppState, guild: i64) -> Result<(), ApiError> {
    let (draft, _) = channels::load(st, guild).await?;
    let busy: (bool, bool) = sqlx::query_as(
        "SELECT EXISTS(SELECT 1 FROM scheduled_jobs WHERE guild_id = $1 AND kind = $2),
                EXISTS(SELECT 1 FROM auto_setup_runs WHERE guild_id = $1
                       AND state IN ('running', 'waiting') AND updated_at > now() - interval '15 minutes')",
    )
    .bind(guild)
    .bind(brim_core::push::run::KIND)
    .fetch_one(&st.db)
    .await?;
    if !draft.is_empty() || busy.0 {
        return Err(ApiError::Busy(
            "Channel Setup has changes or a push. Push or clear them first.",
        ));
    }
    if busy.1 {
        return Err(ApiError::Busy(
            "Auto Setup is running. Wait until it is done.",
        ));
    }
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartBody {
    minutes: i64,
}

/// Start: one mode per server. Brim backs up the server, then gives the person (and only them)
/// the role with only Manage Channels. The Owner is told when someone else starts it.
async fn start(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<StartBody>,
) -> Res {
    let level = who(&st, &s, guild, true).await?;
    if !(mode::MINUTES.0..=mode::MINUTES.1).contains(&b.minutes) {
        return Err(ApiError::BadRequest(format!(
            "pick {} to {} minutes",
            mode::MINUTES.0,
            mode::MINUTES.1
        )));
    }
    crate::sections::not_protecting(&st, guild).await?;
    setup_idle(&st, guild).await?;
    let version = pl::newest(&st.db, guild).await?.map(|r| r.0);
    let mut tx = st.db.begin().await?;
    let Some(m) = mode::start(&mut tx, guild, s.user_id, b.minutes, version).await? else {
        return Err(ApiError::Busy(
            "Edit in Discord is on already, or its changes wait for Save or Discard.",
        ));
    };
    // The backup first, as "Take one" on Overview does: queued before the role is given.
    let (_, config) = store::current(&st.db, guild).await?;
    let backups = config["backups"]["enabled"] == true;
    if backups {
        let now = chrono::Utc::now().timestamp();
        let p = json!({"by": s.user_id});
        brim_core::jobs::enqueue(&mut *tx, guild, "backup_create", p, now).await?;
    }
    if level < Level::Owner {
        let alert = format!("**Edit in Discord started** by {}", crate::api::who(&s));
        let action = format!(
            "They can make, rename and move channels in Discord for {} minutes.{}",
            b.minutes,
            if backups {
                " Brim takes a backup first."
            } else {
                ""
            }
        );
        brim_core::protect::queue_owner_notice(&mut *tx, guild, s.user_id, &alert, &action).await?;
    }
    tx.commit().await?;
    let (given, touched) = crate::discord::recording(give_role(&st, guild, s.user_id)).await;
    if given.is_err() {
        // The end takes off a role that was given before the error.
        mode::end(&st.db, guild, "Brim could not give the role", false).await?;
    }
    // Also after a refusal: the role stays.
    layout::record_own(&st, guild, s.user_id, "Edit in Discord role", &touched).await;
    given?;
    let what = format!("turned on Edit in Discord for {} minutes", b.minutes);
    log_by(&st, &s, guild, &config, None, &what).await;
    Ok(Json(json!({"mode": m})))
}

/// Makes the mode's role once (only Manage Channels) or takes the one made before, sets its
/// permissions to only Manage Channels again (someone may have changed them), notes it as held,
/// and gives it to `user`. Noted first: a failure after the note still takes it off.
async fn give_role(st: &AppState, guild: i64, user: i64) -> Result<(), ApiError> {
    let old = mode::get(&st.db, guild)
        .await?
        .and_then(|m| m.role_id)
        .map(|r| r.to_string());
    let perms = mode::MANAGE_CHANNELS.to_string();
    let look = json!({"color": 0, "hoist": false, "mentionable": false});
    let body = brim_core::make::role(mode::ROLE_NAME, mode::MANAGE_CHANNELS, look);
    let role = crate::sections::create(st, guild, old.clone(), "roles", body).await?;
    if old.as_deref() == Some(role.as_str()) {
        let at = format!("/guilds/{guild}/roles/{role}");
        st.discord
            .call(Method::PATCH, &at, Some(json!({"permissions": perms})))
            .await?;
    }
    mode::role_given(&st.db, guild, role.parse()?).await?;
    let at = format!("/guilds/{guild}/members/{user}/roles/{role}");
    st.discord.call(Method::PUT, &at, None).await?;
    Ok(())
}

/// End now: the person loses the role; changes stay for Save or Discard. No 2FA: it only takes
/// power away, and must be quick.
async fn end(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    who(&st, &s, guild, false).await?;
    if mode::end(&st.db, guild, "ended on the dashboard", false).await? {
        let (_, config) = store::current(&st.db, guild).await?;
        log_by(&st, &s, guild, &config, None, "ended Edit in Discord").await;
    }
    Ok(Json(json!({"mode": mode::get(&st.db, guild).await?})))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SaveBody {
    /// Channel id -> who can see it, for the new channels and categories.
    #[serde(default)]
    picks: HashMap<String, Pick>,
}

async fn save(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<SaveBody>,
) -> Res {
    let level = who(&st, &s, guild, true).await?;
    Ok(Json(run(&st, &s, guild, level, Some(&b.picks)).await?))
}

async fn discard(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    let level = who(&st, &s, guild, true).await?;
    Ok(Json(run(&st, &s, guild, level, None).await?))
}

/// Save (`picks`) or Discard (None). Save: Brim's permissions on the new channels, the saved
/// access back on changed ones that differ, and the result taken into the saved layout. Discard:
/// the saved layout back. The Discord steps go out as one Channel Setup push of this person.
pub(crate) async fn run(
    st: &AppState,
    s: &Sess,
    guild: i64,
    level: Level,
    picks: Option<&HashMap<String, Pick>>,
) -> Result<Value, ApiError> {
    crate::sections::not_protecting(st, guild).await?;
    let Some(m) = mode::get(&st.db, guild).await?.filter(Mode::unsaved) else {
        return Err(ApiError::BadRequest(
            "there is nothing to save or discard".into(),
        ));
    };
    let (current, _) = channels::load(st, guild).await?;
    if !current.is_empty() {
        return Err(ApiError::Busy(
            "Channel Setup has changes. Push or clear them first.",
        ));
    }
    let (w, l) = channels::world_live(st, guild).await?;
    let (ids, saved) = scope(&m, &w, saved(st, guild).await?);
    let saved_ch = saved
        .as_ref()
        .map(|s| s.1.channels.clone())
        .unwrap_or_default();
    let mut draft = match picks {
        Some(p) => {
            mode::save_draft(&ids, &w.channels, &m.made, &w.ctx, p).map_err(ApiError::BadRequest)?
        }
        None => mode::discard_draft(&ids, &w.channels, &saved_ch, &m.made, &w.ctx, current.next),
    };
    draft.next = draft.next.max(current.next);
    use brim_core::push::run::{check, Ready};
    let Ready { tree, steps, .. } = check(&st.db, &w, &l, draft.clone(), channels::section_title)
        .await?
        .map_err(|r| ApiError::BadRequest(format!("Brim cannot do this: {}", r.text())))?;
    let by = name_of(st, s.user_id).await;
    let layout = match (&saved, picks.is_some()) {
        (Some((version, before)), true) => take_in(st, guild, &l, &w, before, &ids, &tree)
            .await?
            .map(|i| (*version, i)),
        _ => None,
    };
    // The queue first, under its lock: nothing is written while a push runs or waits.
    let mut tx = st.db.begin().await?;
    let q = push_queue::locked(&mut tx, guild).await?;
    if q.sending.is_some() || q.waiting.is_some() {
        return Err(ApiError::Busy(
            "a Channel Setup push runs. Try again when it is done.",
        ));
    }
    if let Some((version, image)) = layout {
        let note = format!("Edit in Discord by {by}");
        let rec = pl::record(
            &mut tx,
            guild,
            &image,
            "discord_edit",
            s.user_id,
            &note,
            version,
        );
        if rec.await?.is_none() {
            return Err(ApiError::Busy(
                "the saved layout changed meanwhile; try again",
            ));
        }
    }
    if !steps.is_empty() {
        channels::save(&mut tx, guild, &draft, s.user_id).await?;
        let floor = chrono::Utc::now().timestamp() - crate::auth::STEP_UP_MINUTES * 60;
        let twofa = push_queue::twofa_at(&mut tx, guild, &[s.user_id])
            .await?
            .max(floor);
        push_queue::press(&mut tx, guild, s.user_id, twofa, &draft).await?;
        // The push of this one person: the bot checks their level or permit again
        // (`channel_push::allowed`), not Owner. A later press of an Owner keeps the mark.
        sqlx::query(
            "UPDATE scheduled_jobs SET payload = jsonb_build_object('by', $3::text, 'also',
               '[]'::jsonb, 'twofa_at', $4::bigint, 'discord_edit', $3::text)
             WHERE guild_id = $1 AND kind = $2 AND locked_until IS NULL",
        )
        .bind(guild)
        .bind(brim_core::push::run::KIND)
        .bind(s.user_id.to_string())
        .bind(twofa)
        .execute(&mut *tx)
        .await?;
    }
    let did = if picks.is_some() {
        "saved"
    } else {
        "discarded"
    };
    let done: Vec<i64> = m.touched.clone();
    mode::finish(&mut tx, guild, did, &done).await?;
    if level < Level::Owner {
        let alert = format!("**Edit in Discord {did}** by {}", crate::api::who(s));
        let action = match picks {
            Some(_) => "Brim set its own permissions on the new channels and saved them in the server layout.",
            None => "Brim puts the saved server layout back on the changed channels.",
        };
        brim_core::protect::queue_owner_notice(&mut *tx, guild, s.user_id, &alert, action).await?;
    }
    tx.commit().await?;
    let what = format!("{did} Edit in Discord ({} channels)", ids.len());
    log_by(st, s, guild, &w.config, None, &what).await;
    Ok(
        json!({"ok": true, "did": did, "steps": steps.len(), "mode": mode::get(&st.db, guild).await?}),
    )
}

/// Save's part of Layout Guard: the saved layout that takes in exactly the mode's channels as Save
/// makes them, and the order of the places they are in; None when nothing changes. Refused when it
/// brings a serious problem the saved layout did not have. The caller records it.
async fn take_in(
    st: &AppState,
    guild: i64,
    l: &crate::ops::Live,
    w: &World,
    before: &Image,
    ids: &[u64],
    tree: &[brim_core::push::channels::Node],
) -> Result<Option<Image>, ApiError> {
    let mut after = Image {
        channels: tree
            .iter()
            .filter(|n| !n.deleted)
            .map(|n| n.img.clone())
            .collect(),
        ..Default::default()
    };
    // A channel locked alone keeps its access from before the lock in the saved layout.
    if !brim_core::push::live::backup_image(&st.db, guild, &mut after).await? {
        return Err(ApiError::Busy(
            "Brim is protecting the server now. Nothing was saved. Try again when it ends.",
        ));
    }
    let mut t = crate::discord::Touched {
        channels: ids.iter().copied().collect(),
        ..Default::default()
    };
    let places: HashSet<(Option<u64>, bool)> = w
        .channels
        .iter()
        .filter(|c| t.channels.contains(&c.id))
        .map(|c| (c.parent, c.kind == CATEGORY))
        .collect();
    for c in w.channels.iter().filter(|c: &&ChannelImg| {
        places.contains(&(c.parent, c.kind == CATEGORY)) && !t.channels.contains(&c.id)
    }) {
        t.moved_channels.insert(c.id, false);
    }
    let image = layout::take_in(before, &after, &t, l.bot_pos);
    if image == *before {
        return Ok(None);
    }
    let safety = pl::safety_with(l, before.settings.as_ref());
    let c = &w.config;
    let new = pl::blocking(
        &st.db,
        guild,
        c,
        l,
        &safety,
        l.bot_pos,
        &image.roles,
        &image.channels,
    )
    .await?;
    let old = pl::blocking(
        &st.db,
        guild,
        c,
        l,
        &safety,
        l.bot_pos,
        &before.roles,
        &before.channels,
    )
    .await?;
    let worse = new.new_since(&old);
    if !worse.is_empty() {
        return Err(ApiError::BadRequest(format!(
            "Brim cannot save this: {}",
            worse.join("; ")
        )));
    }
    Ok(Some(image))
}

/// The Overview rows: the mode is on (Fix: End now), or it ended with changes not saved (Fix:
/// Save with the default answers).
pub(crate) async fn rows(st: &AppState, guild: i64) -> Result<Vec<Value>, ApiError> {
    use brim_antinuke::security::{Check, Fix, Severity};
    let Some(m) = mode::get(&st.db, guild).await? else {
        return Ok(vec![]);
    };
    let row = |id: &str, title: &'static str, detail: String, label: &'static str, setting| {
        let mut v = json!(Check {
            id: id.into(),
            severity: Severity::Warn,
            title,
            detail,
            fix: Some(Fix {
                label,
                role_id: None,
                channel_id: None,
                setting: Some(setting),
                move_under_bot: false,
            }),
            steps: vec![],
        });
        v["page"] = json!("channel_setup");
        v["page_label"] = json!("Open Channel Setup");
        v
    };
    let left = (m.ends_at - chrono::Utc::now().timestamp()).max(0) / 60 + 1;
    let n = m.touched.len();
    // The role is still on the last starter and no job takes it off any more (it gave up).
    let waiting: bool = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM scheduled_jobs WHERE guild_id = $1 AND kind = $2)",
    )
    .bind(guild)
    .bind(mode::END_JOB)
    .fetch_one(&st.db)
    .await?;
    let mut out = vec![];
    if !m.on() && m.role_held && !waiting {
        out.push(row(
            "discord_edit_role",
            "The Edit in Discord role is still given",
            format!(
                "<@{}> still has Brim's role that can make, rename and move channels.",
                m.started_by
            ),
            "Take it off",
            END_FIX,
        ));
    }
    out.extend(if m.on() {
        vec![row(
            "discord_edit_on",
            "Edit in Discord is on",
            format!(
                "<@{}> can make, rename and move channels in Discord for about {left} more minutes.",
                m.started_by
            ),
            "End now",
            END_FIX,
        )]
    } else if m.unsaved() {
        vec![row(
            "discord_edit_unsaved",
            "Edit in Discord ended with changes not saved",
            format!(
                "{n} channel{} changed in Discord. Save gives new channels Brim's permissions and keeps them in the saved layout.",
                if n == 1 { "" } else { "s" }
            ),
            "Save",
            SAVE_FIX,
        )]
    } else {
        vec![]
    });
    Ok(out)
}

/// The Overview Fixes of the rows above. Save needs a fresh 2FA code.
pub(crate) async fn fix(
    st: &AppState,
    s: &Sess,
    guild: i64,
    setting: &str,
) -> Result<Value, ApiError> {
    let level = who(st, s, guild, setting == SAVE_FIX).await?;
    if setting == END_FIX {
        if !mode::end(&st.db, guild, "ended from Overview", false).await? {
            // Ended before: the role comes off again.
            let mut tx = st.db.begin().await?;
            mode::queue_role_off(&mut tx, guild).await?;
            tx.commit().await?;
        } else {
            let (_, config) = store::current(&st.db, guild).await?;
            log_by(
                st,
                s,
                guild,
                &config,
                None,
                "ended Edit in Discord from Overview",
            )
            .await;
        }
        return Ok(json!({"ok": true}));
    }
    run(st, s, guild, level, Some(&HashMap::new())).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Save and Discard while one channel is locked, after Brim made a deleted channel again:
    /// no second copy, and the lock's deny stays out of the saved layout and out of the push.
    #[tokio::test]
    async fn save_and_discard_know_a_remade_channel_and_a_locked_one() {
        let Some((mut st, s, g)) = crate::api::g3_handler_tests::setup(9_704_000_000).await else {
            return;
        };
        // `talk` was renamed by the starter and then locked; `log` was deleted and made again.
        let (talk, was, now) = (g + 1, g + 2, g + 3);
        let app = Router::new().fallback(move |uri: axum::http::Uri| async move {
            let body = match uri.path().rsplit('/').next() {
                Some("roles") => json!([{"id": g.to_string(), "name": "@everyone",
                    "permissions": "0", "position": 0}]),
                Some("channels") => json!([
                    {"id": talk.to_string(), "type": 0, "name": "chat", "position": 0,
                     "permission_overwrites": [
                        {"id": g.to_string(), "type": 0, "allow": "0", "deny": "2048"}]},
                    {"id": now.to_string(), "type": 0, "name": "log", "position": 1}]),
                Some("@me") => json!({"id": "1"}),
                Some("1") => json!({"roles": []}),
                _ => json!({"id": g.to_string(), "owner_id": "7", "name": "T"}),
            };
            body.to_string()
        });
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        st.discord.api = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(l, app).await });
        let clean = || async {
            for t in [
                "discord_edit",
                "server_layouts",
                "lock_snapshots",
                "channel_drafts",
                "scheduled_jobs",
            ] {
                let sql = format!("DELETE FROM {t} WHERE guild_id = $1");
                sqlx::query(sqlx::AssertSqlSafe(sql))
                    .bind(g)
                    .execute(&st.db)
                    .await
                    .unwrap();
            }
        };
        clean().await;
        let ch = |id: i64, name: &str, position: i64| ChannelImg {
            more: Default::default(),
            id: id as u64,
            name: name.into(),
            kind: 0,
            parent: None,
            position,
            topic: None,
            nsfw: false,
            overwrites: vec![],
        };
        let layout = Image {
            guild: g as u64,
            channels: vec![ch(talk, "talk", 0), ch(was, "log", 1)],
            ..Default::default()
        };
        sqlx::query(
            "INSERT INTO server_layouts (guild_id, version, image, source, created_by)
             VALUES ($1, 1, $2, 'import', 7)",
        )
        .bind(g)
        .bind(sqlx::types::Json(&layout))
        .execute(&st.db)
        .await
        .unwrap();
        let lock = json!({"kind": {"Channel": talk}, "role_perms": [],
            "channel_denies": [[talk, g]], "join_lock": false, "invites_paused": false});
        sqlx::query(
            "INSERT INTO lock_snapshots (guild_id, kind, snapshot, state)
             VALUES ($1, 'channel', $2::jsonb, 'locked')",
        )
        .bind(g)
        .bind(lock.to_string())
        .execute(&st.db)
        .await
        .unwrap();
        let mode_again = || async {
            sqlx::query(
                "INSERT INTO discord_edit (guild_id, started_by, ends_at, state, touched)
                 VALUES ($1, 7, now(), 'ended', $2)
                 ON CONFLICT (guild_id) DO UPDATE SET state = 'ended', touched = $2",
            )
            .bind(g)
            .bind(vec![talk, was])
            .execute(&st.db)
            .await
            .unwrap();
        };

        mode_again().await;
        let done = run(&st, &s, g, Level::Owner, None).await.unwrap();
        // One step: the old name back. No second `log`, and nothing on the lock.
        assert_eq!(done["steps"], 1, "{done}");
        let (draft, _) = channels::load(&st, g).await.unwrap();
        assert_eq!(draft.items.len(), 1, "{:?}", draft.items);
        assert!(draft.items[&talk.to_string()].access.is_none());

        for t in ["channel_drafts", "scheduled_jobs"] {
            let sql = format!("DELETE FROM {t} WHERE guild_id = $1");
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(g)
                .execute(&st.db)
                .await
                .unwrap();
        }
        mode_again().await;
        run(&st, &s, g, Level::Owner, Some(&HashMap::new()))
            .await
            .unwrap();
        let (_, after) = saved(&st, g).await.unwrap().unwrap();
        let got: Vec<_> = after
            .channels
            .iter()
            .map(|c| (c.id as i64, c.name.as_str(), c.overwrites.len()))
            .collect();
        assert!(got.contains(&(talk, "chat", 0)), "{got:?}");
        assert!(got.contains(&(now, "log", 0)), "{got:?}");
        assert_eq!(got.len(), 2, "{got:?}");
        for t in ["channel_drafts", "scheduled_jobs", "server_layouts"] {
            let sql = format!("DELETE FROM {t} WHERE guild_id = $1");
            sqlx::query(sqlx::AssertSqlSafe(sql))
                .bind(g)
                .execute(&st.db)
                .await
                .unwrap();
        }
        // A deleted channel that stays deleted: Discard makes it again in its place.
        sqlx::query(
            "INSERT INTO server_layouts (guild_id, version, image, source, created_by)
             VALUES ($1, 1, $2, 'import', 7)",
        )
        .bind(g)
        .bind(sqlx::types::Json(&layout))
        .execute(&st.db)
        .await
        .unwrap();
        sqlx::query(
            "UPDATE server_layouts SET image = jsonb_set(image, '{channels,1,name}', '\"old\"')
             WHERE guild_id = $1",
        )
        .bind(g)
        .execute(&st.db)
        .await
        .unwrap();
        mode_again().await;
        run(&st, &s, g, Level::Owner, None).await.unwrap();
        let draft: Value =
            sqlx::query_scalar("SELECT draft FROM channel_drafts WHERE guild_id = $1")
                .bind(g)
                .fetch_one(&st.db)
                .await
                .unwrap();
        assert_eq!(draft["items"]["new-0"]["was"], json!(was), "{draft}");
        clean().await;
    }
}
