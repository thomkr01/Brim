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
use brim_core::push::{channels::normalized, layout as pl};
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
        let saved = saved(&st, guild)
            .await?
            .map(|s| s.1.channels)
            .unwrap_or_default();
        let ids = mode::ids(&m.touched, &w.channels, &saved, &w.temp.open);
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
    if let Err(e) = given {
        // The end takes off a role that was given before the error.
        mode::end(&st.db, guild, "Brim could not give the role", false).await?;
        return Err(e);
    }
    layout::record_own(&st, guild, s.user_id, "Edit in Discord role", &touched).await;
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
    let saved = saved(st, guild).await?;
    let saved_ch = saved
        .as_ref()
        .map(|s| s.1.channels.clone())
        .unwrap_or_default();
    let ids = mode::ids(&m.touched, &w.channels, &saved_ch, &w.temp.open);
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
    w: &brim_core::push::channels::World,
    before: &Image,
    ids: &[u64],
    tree: &[brim_core::push::channels::Node],
) -> Result<Option<Image>, ApiError> {
    let after = Image {
        channels: tree
            .iter()
            .filter(|n| !n.deleted)
            .map(|n| n.img.clone())
            .collect(),
        ..Default::default()
    };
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
    let worse: Vec<&str> = new
        .iter()
        .filter(|n| !old.iter().any(|o| o.id == n.id && o.detail == n.detail))
        .map(|n| n.title)
        .collect();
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
