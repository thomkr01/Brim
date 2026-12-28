//! Reaction roles page: the posts with their role menus, the editor's preview, posting and editing
//! the post in Discord, "Create role", and the Overview rows with their Fixes. Needs a Trusted
//! Admin or above (no permit of its own). The rules and rows are in `brim_core::reaction_roles`;
//! the bot answers the members. Every change is audited.
use crate::give_role::Know;
use crate::{
    api::{self, Res},
    auth::Sess,
    giveaways::bad,
    lockdown::audit,
    ops::Live,
    ApiError, AppState,
};
use axum::{
    extract::{Path, State},
    http::Method,
    routing::{get, post},
    Json, Router,
};
use brim_antinuke::security::{Check, Fix, Severity};
use brim_core::give_role::For;
use brim_core::reaction_roles::{self as store, Menu, Post, Style};
use serde::Deserialize;
use serde_json::{json, Value};

pub fn routes() -> Router<AppState> {
    let r = "/api/guilds/{guild}/reaction-roles";
    Router::new()
        .route(r, get(list).post(save))
        .route(&format!("{r}/preview"), post(preview))
        .route(&format!("{r}/create-role"), post(create_role))
        .route(&format!("{r}/{{id}}"), post(save))
        .route(&format!("{r}/{{id}}/post"), post(post_it))
        .route(&format!("{r}/{{id}}/delete"), post(delete))
}

/// Trusted Admin and above: no permit of its own.
async fn staff(st: &AppState, s: &Sess, guild: i64) -> Result<(), ApiError> {
    api::staff(st, s, guild, &[]).await.map(drop)
}

/// A change gives roles to members: Trusted Admin with the 2FA step-up, as the section switch
/// (`brim_core::bars`), and not while panic mode locks mod commands.
async fn writer(st: &AppState, s: &Sess, guild: i64) -> Result<(), ApiError> {
    let (min, step_up) = crate::access::write_bar("reaction_roles");
    api::require(st, s, guild, min, step_up).await?;
    crate::appeals::mod_lock_guard(st, s, guild, &mut *st.db.acquire().await?).await
}

fn now() -> i64 {
    sqlx::types::chrono::Utc::now().timestamp()
}

// ---------------------------------------------------------------------------------------------
// The page

async fn look(st: &AppState, guild: i64) -> Result<Option<Value>, ApiError> {
    Ok(sqlx::query_scalar(
        "select message from bot_messages where guild_id = $1 and key = 'rr.post'",
    )
    .bind(guild)
    .fetch_optional(&st.db)
    .await?)
}

/// The post as Discord gets it.
async fn body(
    st: &AppState,
    guild: i64,
    own: Option<&Value>,
    menus: &[Menu],
) -> Result<Value, ApiError> {
    let saved = look(st, guild).await?;
    Ok(store::post_message(own.or(saved.as_ref()), menus))
}

async fn list(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    staff(&st, &s, guild).await?;
    let rows: Vec<Value> = store::posts(&st.db, guild)
        .await?
        .iter()
        .map(|p| {
            json!({
                "id": p.id, "name": p.name, "message": p.message.as_ref().map(|m| &m.0),
                "menus": p.menus.0, "channel": p.channel_id.map(|c| c.to_string()),
                "posted": p.message_id.map(|m| m.to_string()), "gone": p.gone,
            })
        })
        .collect();
    Ok(Json(json!({
        "posts": rows, "limit": store::MAX_POSTS, "menus": store::MAX_MENUS,
        "list": store::MAX_LIST, "reactions": store::MAX_REACTIONS,
        "button": store::MAX_LABEL, "item": store::MAX_ITEM,
    })))
}

#[derive(Deserialize)]
struct In {
    #[serde(default)]
    name: String,
    #[serde(default)]
    message: Option<Value>,
    menus: Vec<Menu>,
}

async fn preview(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<In>,
) -> Res {
    staff(&st, &s, guild).await?;
    let blank = b.message.as_ref().is_some_and(crate::botmsgs::blank);
    if let Some(m) = b.message.as_ref().filter(|_| !blank) {
        if let Some(why) = crate::botmsgs::problem("rr.post", m) {
            return Err(bad(why));
        }
    }
    Ok(Json(
        json!({"message": body(&st, guild, b.message.as_ref().filter(|_| !blank), &b.menus).await?}),
    ))
}

/// Edits the post in Discord. A post that is gone is marked so (the Overview says so).
async fn edit_in_place(st: &AppState, guild: i64, p: &Post) -> Result<(), ApiError> {
    let (Some(c), Some(m)) = (p.channel_id, p.message_id) else {
        return Ok(());
    };
    let b = body(st, guild, p.message.as_ref().map(|m| &m.0), &p.menus.0).await?;
    let r = crate::embeds::discord(
        st,
        Method::PATCH,
        &format!("/channels/{c}/messages/{m}"),
        Some(b),
    )
    .await?;
    if r.is_none() {
        store::mark_gone(&st.db, guild, &[m]).await?;
    }
    Ok(())
}

/// The bot puts the reactions of a posted reaction menu on, after taking `drop` off.
async fn queue_react(
    st: &AppState,
    guild: i64,
    p: &Post,
    drop: Vec<String>,
) -> Result<(), ApiError> {
    let reaction = p
        .menus
        .0
        .first()
        .is_some_and(|m| m.style == Style::Reaction);
    if p.message_id.is_none() || (!reaction && drop.is_empty()) {
        return Ok(());
    }
    brim_core::jobs::enqueue(
        &st.db,
        guild,
        "rr_react",
        json!({"post": p.id, "drop": drop}),
        now(),
    )
    .await?;
    Ok(())
}

/// Brings a posted menu in line with its saved row. The picks and the reactions come first: they
/// need only the row, and a failed edit of the post must not skip them for good.
async fn apply_change(st: &AppState, guild: i64, old: &[Menu], now: &Post) -> Result<(), ApiError> {
    let drop = dropped_emoji(old, &now.menus.0);
    forget_changed(st, now.id, old, &drop).await?;
    queue_react(st, guild, now, drop).await?;
    edit_in_place(st, guild, now).await
}

/// The picks of roles whose reaction emoji changed: the new emoji has no reactors, and the catch-up
/// must not read that as members taking the reaction off.
async fn forget_changed(
    st: &AppState,
    post: i64,
    old: &[Menu],
    drop: &[String],
) -> Result<(), ApiError> {
    for i in old
        .iter()
        .filter(|m| m.style == Style::Reaction)
        .flat_map(|m| &m.items)
    {
        if drop.contains(&i.emoji) {
            store::forget_picks(&st.db, post, Some(i.role.get() as i64)).await?;
        }
    }
    Ok(())
}

/// The emoji of the old reaction menu that the new one does not use.
fn dropped_emoji(old: &[Menu], new: &[Menu]) -> Vec<String> {
    let used: Vec<&str> = new
        .iter()
        .filter(|m| m.style == Style::Reaction)
        .flat_map(|m| m.items.iter().map(|i| i.emoji.as_str()))
        .collect();
    old.iter()
        .filter(|m| m.style == Style::Reaction)
        .flat_map(|m| m.items.iter().map(|i| i.emoji.clone()))
        .filter(|e| !used.contains(&e.as_str()))
        .collect()
}

async fn save(
    State(st): State<AppState>,
    s: Sess,
    path: Path<Vec<i64>>,
    Json(mut b): Json<In>,
) -> Res {
    let guild = path.0[0];
    let id = path.0.get(1).copied();
    writer(&st, &s, guild).await?;
    // Blank means default: an emptied post text is Brim's default text.
    b.message = b.message.filter(|m| !crate::botmsgs::blank(m));
    if let Some(m) = &b.message {
        if let Some(why) = crate::botmsgs::problem("rr.post", m) {
            return Err(bad(why));
        }
    }
    let (_, config) = crate::store::current(&st.db, guild).await?;
    let l = crate::ops::live(&st, guild, &config).await?;
    if l.image.roles.is_empty() {
        return Err(bad("Brim could not read the server's roles. Try again."));
    }
    let know = Know::new(&st, guild, &config, &l).await?;
    for m in &mut b.menus {
        for i in &mut m.items {
            if let Some(why) = know.reason(i.role.get(), For::Menu) {
                return Err(bad(format!("{}: {why}.", know.name(i.role.get()))));
            }
            if i.label.trim().is_empty() {
                i.label = know
                    .name(i.role.get())
                    .chars()
                    .take(store::MAX_ITEM)
                    .collect();
            }
        }
    }
    let old = match id {
        Some(id) => store::post(&st.db, guild, id).await?,
        None => None,
    };
    let id = store::save(&st.db, guild, id, &b.name, b.message.as_ref(), &b.menus)
        .await?
        .map_err(bad)?;
    // The change is saved, so its History line follows also when Discord refuses the edit.
    let mut applied = Ok(());
    if let Some(old) = old {
        if let Some(now) = store::post(&st.db, guild, id).await? {
            applied = apply_change(&st, guild, &old.menus.0, &now).await;
        }
    }
    audit(
        &st,
        &s,
        guild,
        format!("saved the reaction roles post #{id}"),
    )
    .await?;
    applied?;
    Ok(Json(json!({"id": id})))
}

#[derive(Deserialize)]
struct PostIn {
    channel: String,
}

/// False when the message stays in Discord.
async fn take_down(st: &AppState, channel: i64, message: i64) -> bool {
    let path = format!("/channels/{channel}/messages/{message}");
    let done = crate::embeds::discord(st, Method::DELETE, &path, None).await;
    if let Err(e) = &done {
        tracing::warn!(
            ?e,
            channel,
            message,
            "removing an old reaction roles post failed"
        );
    }
    done.is_ok()
}

/// Posts the menu (a new message; the old post is taken down) and records where it is. Also
/// returns false when the old post stays in Discord.
async fn send(st: &AppState, guild: i64, p: &Post, channel: i64) -> Result<(i64, bool), ApiError> {
    let b = body(st, guild, p.message.as_ref().map(|m| &m.0), &p.menus.0).await?;
    let posted = crate::embeds::discord(
        st,
        Method::POST,
        &format!("/channels/{channel}/messages"),
        Some(b),
    )
    .await?
    .ok_or_else(|| bad("that channel no longer exists"))?;
    let message: i64 = posted["id"]
        .as_str()
        .and_then(|m| m.parse().ok())
        .ok_or_else(|| anyhow::anyhow!("no message id"))?;
    store::record_post(&st.db, guild, p.id, channel, message).await?;
    // A new message has no reactions: picks of the old one must not be read as "took the reaction off".
    store::forget_picks(&st.db, p.id, None).await?;
    let mut old_gone = true;
    if let (Some(c), Some(m)) = (p.channel_id, p.message_id) {
        old_gone = take_down(st, c, m).await;
    }
    let now = Post {
        channel_id: Some(channel),
        message_id: Some(message),
        gone: false,
        ..p.clone()
    };
    queue_react(st, guild, &now, vec![]).await?;
    Ok((message, old_gone))
}

async fn post_it(
    State(st): State<AppState>,
    s: Sess,
    Path((guild, id)): Path<(i64, i64)>,
    Json(b): Json<PostIn>,
) -> Res {
    writer(&st, &s, guild).await?;
    let p = store::post(&st.db, guild, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    // Digits only: the id becomes part of the Discord path.
    let channel: i64 = b.channel.parse().map_err(|_| bad("pick a channel"))?;
    crate::feeds::check_channel(&st, guild, channel).await?;
    let (message, old_gone) = send(&st, guild, &p, channel).await?;
    audit(
        &st,
        &s,
        guild,
        format!("posted the reaction roles post #{id} in <#{channel}>"),
    )
    .await?;
    let warning = (!old_gone)
        .then_some("Posted, but Brim could not delete the old post in Discord: delete it by hand.");
    Ok(Json(
        json!({"message": message.to_string(), "warning": warning}),
    ))
}

async fn delete(State(st): State<AppState>, s: Sess, Path((guild, id)): Path<(i64, i64)>) -> Res {
    writer(&st, &s, guild).await?;
    let p = store::post(&st.db, guild, id)
        .await?
        .ok_or(ApiError::NotFound)?;
    store::delete(&st.db, guild, id).await?;
    let mut gone = true;
    if let (Some(c), Some(m)) = (p.channel_id, p.message_id) {
        gone = take_down(&st, c, m).await;
    }
    audit(
        &st,
        &s,
        guild,
        format!("deleted the reaction roles post #{id}"),
    )
    .await?;
    let warning = (!gone).then_some(
        "The post is removed here, but Brim could not delete its message in Discord: delete it by hand.",
    );
    Ok(Json(json!({"ok": true, "warning": warning})))
}

#[derive(Deserialize)]
struct RoleIn {
    name: String,
}

/// "Create role": no permissions, not shown apart in the member list. Discord puts a new role at
/// the bottom, so it is below Brim's role.
async fn create_role(
    State(st): State<AppState>,
    s: Sess,
    Path(guild): Path<i64>,
    Json(b): Json<RoleIn>,
) -> Res {
    writer(&st, &s, guild).await?;
    crate::sections::not_protecting(&st, guild).await?;
    let name = b.name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(bad("Give the role a name of 1 to 100 letters."));
    }
    let look = json!({"hoist": false, "mentionable": false});
    let made = crate::embeds::discord(
        &st,
        Method::POST,
        &format!("/guilds/{guild}/roles"),
        Some(brim_core::make::role(name, 0, look)),
    )
    .await?
    .ok_or_else(|| bad("the server no longer exists"))?;
    let id: i64 = made["id"]
        .as_str()
        .and_then(|m| m.parse().ok())
        .ok_or_else(|| anyhow::anyhow!("no role id"))?;
    store::note_made(&st.db, guild, id).await?;
    audit(
        &st,
        &s,
        guild,
        format!("made the role {name} for a reaction roles menu"),
    )
    .await?;
    Ok(Json(json!({"id": id.to_string(), "name": name})))
}

// ---------------------------------------------------------------------------------------------
// Overview

fn row(
    id: String,
    severity: Severity,
    title: &'static str,
    detail: String,
    fix: Option<(&'static str, String)>,
    keep: Option<(&'static str, String)>,
    steps: Vec<String>,
) -> Value {
    let f = |(label, setting): (&'static str, String)| json!({"label": label, "role_id": null, "channel_id": null, "setting": setting, "move_under_bot": false});
    let mut v = json!(Check {
        id,
        severity,
        title,
        detail,
        fix: None::<Fix>,
        steps,
    });
    if let Some(x) = fix {
        v["fix"] = f(x);
    }
    // The second choice of a row: the page sends it to the same Fix route.
    if let Some(x) = keep {
        v["keep"] = f(x);
    }
    v
}

const VIEW_CHANNEL: u64 = 1 << 10;
/// Discord's feature flag of its own rules screen.
const RULES_SCREEN: &str = "MEMBER_VERIFICATION_GATE_ENABLED";

/// The rows of this page for the Overview.
pub(crate) async fn overview_rows(
    st: &AppState,
    guild: i64,
    config: &Value,
    l: &Live,
) -> Result<Vec<Value>, ApiError> {
    let mut out = vec![];
    let posts = store::posts(&st.db, guild).await?;
    let alive = |id: u64| l.image.roles.iter().any(|r| r.id == id);
    let know = Know::new(st, guild, config, l).await?;
    let offered = store::offered(&st.db, guild).await?;
    // A role a menu offers that must not be: one row each, with the Fix that takes it off.
    let mut seen: Vec<i64> = offered.iter().copied().collect();
    seen.sort_unstable();
    // The menus run only while Reaction roles is on (W10): their rows follow the same switch.
    let running = crate::overview::on(config, "reaction_roles");
    if running && !l.image.roles.is_empty() {
        for r in seen {
            let Some(reason) = know.reason(r as u64, For::Menu) else {
                continue;
            };
            out.push(row(
                format!("rr_role_{r}"),
                Severity::Bad,
                "A reaction role menu offers a role that is not safe",
                format!(
                    "{} is on a menu, and {reason}. Brim stops giving it now. Taking it off the menu keeps the members who hold it.",
                    know.name(r as u64)
                ),
                Some(("Take off the menu", format!("rr_takeoff:{r}"))),
                None,
                vec![],
            ));
        }
    }
    for p in posts.iter().filter(|p| p.message_id.is_some()) {
        let channel_gone = !l.image.channels.is_empty()
            && p.channel_id
                .is_some_and(|c| !l.image.channels.iter().any(|x| x.id as i64 == c));
        if running && (p.gone || channel_gone) {
            let (detail, again) = match channel_gone {
                true => (
                    format!(
                        "The channel of the post “{}” was deleted in Discord. Open Reaction roles and post it in another channel.",
                        p.name
                    ),
                    None,
                ),
                false => (
                    format!(
                        "The post “{}” was deleted in Discord, so its buttons do nothing. Brim can post it again in the same channel.",
                        p.name
                    ),
                    Some(("Post it again", format!("rr_repost:{}", p.id))),
                ),
            };
            let mut gone = row(
                format!("rr_gone_{}", p.id),
                Severity::Warn,
                "A reaction role post is gone",
                detail,
                again,
                None,
                vec![],
            );
            if channel_gone {
                gone["page"] = json!("reaction_roles");
                gone["page_label"] = json!("Open Reaction roles");
            }
            out.push(gone);
        }
    }
    let made = store::made(&st.db, guild).await?;
    for r in made
        .iter()
        .filter(|r| !offered.contains(r) && alive(**r as u64))
    {
        out.push(row(
            format!("rr_made_{r}"),
            Severity::Warn,
            "A role Brim made for a menu has no menu any more",
            format!(
                "Brim made {} for a reaction role menu, and no menu offers it now. Removing it takes it from every member who holds it.",
                know.name(*r as u64)
            ),
            Some(("Remove role", format!("rr_delmade:{r}"))),
            Some(("Keep role", format!("rr_keepmade:{r}"))),
            vec![],
        ));
    }
    for r in store::dropped(&st.db, guild).await? {
        if offered.contains(&r) || made.contains(&r) || !alive(r as u64) {
            continue;
        }
        out.push(row(
            format!("rr_left_{r}"),
            Severity::Warn,
            "Members hold a role no reaction role menu offers any more",
            format!(
                "{} left its menu. Members who picked it still hold it.",
                know.name(r as u64)
            ),
            Some(("Remove role from members", format!("rr_strip:{r}"))),
            Some(("Keep", format!("rr_keep:{r}"))),
            vec![],
        ));
    }
    if config["verification"]["enabled"] == true && !l.image.roles.is_empty() {
        let onboarding: Vec<i64> = sqlx::query_scalar(
            "select role_id from unpermittable_roles where guild_id = $1 and source = $2 order by role_id",
        )
        .bind(guild)
        .bind(brim_core::permits::FROM_ONBOARDING)
        .fetch_all(&st.db)
        .await?;
        // Harmless: no permission, and no channel opened to it.
        let risky: Vec<String> = onboarding
            .iter()
            .filter(|r| {
                l.image
                    .roles
                    .iter()
                    .any(|x| x.id == **r as u64 && x.permissions != 0)
                    || l.image.channels.iter().any(|c| {
                        c.overwrites.iter().any(|o| {
                            o.is_role && o.target == **r as u64 && o.allow & VIEW_CHANNEL != 0
                        })
                    })
            })
            .map(|r| know.name(*r as u64))
            .collect();
        if !risky.is_empty() {
            out.push(row(
                "rr_join_questions".into(),
                Severity::Warn,
                "Discord's join questions give roles before members verify",
                format!(
                    "{} can be picked in Discord's join questions, and they open more than the verification channel. Members get them before they verify.",
                    risky.join(", ")
                ),
                None,
                None,
                vec!["In Discord, open Server Settings, then Onboarding, and take these roles off the questions. Reaction roles gives them after verification.".into()],
            ));
        }
        if l.guild["features"]
            .as_array()
            .is_some_and(|f| f.iter().any(|x| x == RULES_SCREEN))
        {
            out.push(row(
                "rr_rules_screen".into(),
                Severity::Warn,
                "Discord's rules screen is on besides Brim verification",
                "New members see Discord's own rules screen and then Brim's verification. Most servers use one of the two.".into(),
                None,
                None,
                vec!["In Discord, open Server Settings, then Safety Setup or Community, and turn off the rules screen if Brim verification is enough.".into()],
            ));
        }
    }
    Ok(out)
}

/// The Fix of one of the rows above (`rr_<action>:<id>`). The Fix bar (Trusted Admin with 2FA)
/// is checked by the route.
pub(crate) async fn fix(st: &AppState, s: &Sess, guild: i64, config: &Value, setting: &str) -> Res {
    let (act, arg) = setting.split_once(':').unwrap_or((setting, ""));
    let n: i64 = arg.parse().map_err(|_| bad("this fix is out of date"))?;
    // A change that Brim made gets its History line before the failure of a later step is told.
    let mut failed = Ok(());
    let what = match act {
        "rr_takeoff" => {
            let before = store::posts(&st.db, guild).await?;
            // One post that Discord refuses must not leave the others as they were.
            for p in store::take_off(&st.db, guild, n).await? {
                let old = before.iter().find(|o| o.id == p.id);
                let old = old.map_or(&[][..], |o| &o.menus.0);
                failed = failed.and(apply_change(st, guild, old, &p).await);
            }
            "took a role off the reaction role menus"
        }
        "rr_repost" => {
            let p = store::post(&st.db, guild, n)
                .await?
                .ok_or_else(|| bad("this post does not exist anymore"))?;
            let channel = p
                .channel_id
                .ok_or_else(|| bad("this post was never posted"))?;
            crate::feeds::check_channel(st, guild, channel)
                .await
                .map_err(|_| {
                    bad("The channel of this post is gone. Open the post and pick a channel.")
                })?;
            send(st, guild, &p, channel).await?;
            "posted a reaction role post again"
        }
        "rr_strip" => {
            if store::offered(&st.db, guild).await?.contains(&n) {
                return Err(bad("a menu offers this role again"));
            }
            // Only a role that left the menus: this Fix must not take any other role from members.
            if !store::dropped(&st.db, guild).await?.contains(&n) {
                return Err(bad("this is not a left-over reaction role"));
            }
            // Brim knows only the members its menus gave the role to (since migration 4215).
            if store::given_to(&st.db, guild, n, 1).await?.is_empty() {
                return Err(bad("Brim has no record of who got this role from a menu, so it took it from nobody. Press Keep, or take the role off in Discord."));
            }
            brim_core::jobs::enqueue(
                &st.db,
                guild,
                "rr_strip",
                json!({"role": n, "by": s.user_id}),
                now(),
            )
            .await?;
            "queued taking a left-over reaction role from its members"
        }
        "rr_keep" => {
            store::forget_dropped(&st.db, guild, n).await?;
            store::forget_given(&st.db, guild, n).await?;
            "kept the members' left-over reaction role"
        }
        "rr_delmade" => {
            if !store::made(&st.db, guild).await?.contains(&n)
                || store::offered(&st.db, guild).await?.contains(&n)
            {
                return Err(bad("this role is not a left-over role Brim made"));
            }
            crate::embeds::discord(
                st,
                Method::DELETE,
                &format!("/guilds/{guild}/roles/{n}"),
                None,
            )
            .await?;
            store::forget_made(&st.db, guild, n).await?;
            store::forget_dropped(&st.db, guild, n).await?;
            "removed a role Brim made for a reaction role menu"
        }
        "rr_keepmade" => {
            store::forget_made(&st.db, guild, n).await?;
            "kept a role Brim made for a reaction role menu"
        }
        _ => return Err(bad("this fix is out of date")),
    };
    api::log_by(st, s, guild, config, None, what).await;
    failed?;
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu(style: Style, emoji: &[&str]) -> Menu {
        serde_json::from_value(json!({"style": style, "items": emoji.iter().enumerate()
            .map(|(i, e)| json!({"role": (i + 1).to_string(), "emoji": e})).collect::<Vec<_>>()}))
        .unwrap()
    }

    #[tokio::test]
    async fn a_failed_edit_of_the_post_still_cleans_up_the_emoji() {
        // The setup's Discord address answers nothing, so the edit of the post fails.
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(9_967_700_000).await else {
            return;
        };
        let menus = [menu(Style::Reaction, &["🎫", "🎮"])];
        let id = store::save(&st.db, g, None, "p", None, &menus)
            .await
            .unwrap()
            .unwrap();
        store::record_post(&st.db, g, id, 5, 6).await.unwrap();
        assert!(fix(&st, &s, g, &json!({}), "rr_takeoff:1").await.is_err());
        let drop: Value = sqlx::query_scalar(
            "select payload->'drop' from scheduled_jobs where guild_id = $1 and kind = 'rr_react'",
        )
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        assert_eq!(drop, json!(["🎫"]));
        // The role left the menu, so History says it, also when the post could not be edited.
        let lines: i64 = sqlx::query_scalar(
            "select count(*) from dashboard_audit where guild_id = $1 and text like '%took a role off%'",
        )
        .bind(g)
        .fetch_one(&st.db)
        .await
        .unwrap();
        assert_eq!(lines, 1);
        // Neither can the post be taken down: the delete says so.
        let gone = delete(State(st.clone()), s, Path((g, id))).await.unwrap();
        assert!(gone.0["warning"]
            .as_str()
            .is_some_and(|w| w.contains("by hand")));
        for q in [
            "delete from scheduled_jobs where guild_id = $1",
            "delete from reaction_posts where guild_id = $1",
        ] {
            sqlx::query(q).bind(g).execute(&st.db).await.unwrap();
        }
    }

    #[test]
    fn only_the_emoji_that_left_the_reaction_menu_are_dropped() {
        let old = [menu(Style::Reaction, &["🎫", "🎮"])];
        let new = [menu(Style::Reaction, &["🎮", "🎨"])];
        assert_eq!(dropped_emoji(&old, &new), vec!["🎫".to_string()]);
        // A menu that is no reaction menu any more drops them all.
        let btn = [menu(Style::Button, &[""])];
        assert_eq!(dropped_emoji(&old, &btn).len(), 2);
        assert!(dropped_emoji(&btn, &new).is_empty());
    }

    #[test]
    fn a_row_with_two_choices_carries_both_as_fixes() {
        let r = row(
            "x".into(),
            Severity::Warn,
            "t",
            "d".into(),
            Some(("Remove role", "rr_delmade:5".into())),
            Some(("Keep role", "rr_keepmade:5".into())),
            vec![],
        );
        assert_eq!(r["fix"]["setting"], "rr_delmade:5");
        assert_eq!(r["keep"]["setting"], "rr_keepmade:5");
        let one = row(
            "y".into(),
            Severity::Warn,
            "t",
            "d".into(),
            None,
            None,
            vec![],
        );
        assert!(one["keep"].is_null() && one["fix"].is_null());
    }

    /// A menu's new role is not made while Brim protects the server.
    #[tokio::test]
    async fn no_role_is_made_while_brim_protects() {
        let Some((st, s, g)) = crate::api::g3_handler_tests::setup(9_962_000_000).await else {
            return;
        };
        sqlx::query("insert into scheduled_jobs (guild_id, kind, payload, run_at) values ($1, 'nuke_revert', '{}', now())")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
        let b = serde_json::from_value(json!({"name": "Red"})).unwrap();
        let got = create_role(State(st.clone()), s, Path(g), Json(b)).await;
        assert!(
            format!("{got:?}").contains("protecting the server"),
            "{got:?}"
        );
        brim_core::db::purge_guild(&st.db, g).await.unwrap();
    }
}
