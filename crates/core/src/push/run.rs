//! A queued push: the checks at its start, the Discord request of each step, and the copy of the
//! draft it sends (`channel_drafts.pushing`). The dashboard queues it; the bot runs it.
use super::{
    channels::{
        desired, draft_issues, hold_fixed, is_new, pin_follows, plan, prune, remap, validate,
        Draft, Issue, Node, Step, Titles, World, ICON,
    },
    layout::{blocking, safety_with},
    live::{overwrite_body, Live},
};
use crate::{make, roles};
use brim_antinuke::{ChannelImg, RoleImg};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};

/// The job kind of a queued push (heavy lane).
pub const KIND: &str = "channel_push";
/// How long after the 2FA check of the people who pressed a push may still start.
pub const START_SECS: i64 = 3600;

/// One Discord call of a step.
#[derive(Debug, PartialEq)]
pub struct Request {
    pub method: &'static str,
    /// The path after the API version, without a leading slash: `guilds/1/channels`.
    pub path: String,
    pub body: Option<Value>,
}

/// The call of one step. `made` maps the draft keys made so far to their new ids.
pub fn request(guild: i64, step: &Step, made: &HashMap<String, String>) -> anyhow::Result<Request> {
    let resolve = |k: &str| -> anyhow::Result<String> {
        if is_new(k) {
            made.get(k)
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("its category was not created"))
        } else {
            Ok(k.into())
        }
    };
    let r = |method, path: String, body| Request { method, path, body };
    Ok(match step {
        Step::Create {
            kind,
            name,
            parent,
            position,
            overwrites,
            ..
        } => {
            let parent = parent.as_deref().map(resolve).transpose()?;
            let ows = make::Access::Own(make::overwrites(overwrites));
            let place = json!({"parent_id": parent, "position": position});
            r(
                "POST",
                format!("guilds/{guild}/channels"),
                Some(make::channel(name, *kind, ows, place)),
            )
        }
        Step::Rename { id, name } => r(
            "PATCH",
            format!("channels/{id}"),
            Some(json!({"name": name})),
        ),
        Step::Positions(moves) => {
            let mut body = vec![];
            for m in moves {
                let mut e = json!({"id": m.id.to_string(), "position": m.position});
                if let Some(p) = &m.parent {
                    e["parent_id"] = json!(p.as_deref().map(resolve).transpose()?);
                }
                body.push(e);
            }
            r(
                "PATCH",
                format!("guilds/{guild}/channels"),
                Some(json!(body)),
            )
        }
        Step::Overwrite { channel, ow } => r(
            "PUT",
            format!("channels/{channel}/permissions/{}", ow.target),
            Some(overwrite_body(ow)),
        ),
        Step::DropOverwrite { channel, target } => r(
            "DELETE",
            format!("channels/{channel}/permissions/{target}"),
            None,
        ),
        Step::Delete { id } => r("DELETE", format!("channels/{id}"), None),
        Step::RoleCreate { body, .. } => {
            r("POST", format!("guilds/{guild}/roles"), Some(body.clone()))
        }
        Step::RoleEdit { id, body } => r(
            "PATCH",
            format!("guilds/{guild}/roles/{id}"),
            Some(body.clone()),
        ),
        // It needs Discord's own positions of the moment: see `role_order`.
        Step::RoleOrder(_) => anyhow::bail!("the role order has its own request"),
        Step::RoleDelete { id } => r("DELETE", format!("guilds/{guild}/roles/{id}"), None),
        Step::Server(body) => r("PATCH", format!("guilds/{guild}"), Some(body.clone())),
    })
}

/// The call of [`Step::RoleOrder`], from a fresh read after the roles were made: `raw` holds every
/// role with Discord's own position, `mine` the bot's roles, `want` the wanted roles highest first.
/// None when they stand right.
pub fn role_order(
    guild: i64,
    want: &[String],
    made: &HashMap<String, String>,
    raw: &HashMap<u64, i64>,
    mine: &[u64],
) -> Option<Request> {
    let everyone = guild as u64;
    let want: Vec<u64> = want
        .iter()
        .filter_map(|k| made.get(k).unwrap_or(k).parse().ok())
        .collect();
    let top = roles::top_of(raw, everyone, mine);
    match roles::order(raw, everyone, top, &want) {
        roles::Order::Right => None,
        roles::Order::Send(list) => Some(Request {
            method: "PATCH",
            path: format!("guilds/{guild}/roles"),
            body: Some(roles::order_body(&list)),
        }),
    }
}

/// What a step made, from Discord's answer: a create gives (draft key, new id), a new server icon
/// gives its hash under [`ICON`].
pub fn made(step: &Step, answer: &Value) -> anyhow::Result<Option<(String, String)>> {
    match step {
        Step::Create { key, .. } | Step::RoleCreate { key, .. } => {
            let id = answer["id"]
                .as_str()
                .ok_or_else(|| anyhow::anyhow!("discord returned no id"))?;
            Ok(Some((key.clone(), id.into())))
        }
        // The layout keeps the icon's new hash. Discord answers 200 with no hash for image data it
        // cannot use (PITFALLS.md), so a new icon without one is a failure.
        Step::Server(body) if body.get("icon").is_some() => {
            let hash = answer["icon"].as_str().unwrap_or_default();
            if body["icon"].is_string() && hash.is_empty() {
                anyhow::bail!("Discord did not take the icon");
            }
            Ok(Some((ICON.into(), hash.into())))
        }
        _ => Ok(None),
    }
}

/// The live channels and roles a step needs: if one is deleted in Discord, the step must not go out.
pub fn needs(step: &Step) -> Vec<u64> {
    let id = |k: &str| k.parse::<u64>().ok();
    match step {
        Step::Create { parent, .. } => parent.as_deref().and_then(id).into_iter().collect(),
        Step::Rename { id, .. } | Step::Delete { id } => vec![*id],
        Step::Positions(m) => m
            .iter()
            .flat_map(|m| {
                [
                    Some(m.id),
                    m.parent.clone().flatten().as_deref().and_then(id),
                ]
            })
            .flatten()
            .collect(),
        Step::Overwrite { channel, ow } => vec![*channel, ow.target],
        Step::DropOverwrite { channel, .. } => vec![*channel],
        Step::RoleEdit { id, .. } | Step::RoleDelete { id } => vec![*id],
        Step::RoleOrder(l) => l.iter().filter_map(|k| id(k)).collect(),
        Step::RoleCreate { .. } | Step::Server(_) => vec![],
    }
}

/// Takes out of `draft` each change whose channel, role or category was deleted in Discord, and
/// each change that needs one (a channel moved into a deleted category, access for a deleted
/// role). A delete whose target is gone is done, not cancelled. Returns what it cancelled, by name.
/// `names` are the names of the last read, for targets the live server no longer has.
pub fn cancel_gone(
    draft: &mut Draft,
    channels: &[ChannelImg],
    roles: &[RoleImg],
    names: &HashMap<u64, String>,
) -> Vec<String> {
    let ch: HashSet<String> = channels.iter().map(|c| c.id.to_string()).collect();
    let ro: HashSet<String> = roles.iter().map(|r| r.id.to_string()).collect();
    // Live ids of this guild that are gone; the guild id is @everyone and never goes.
    let gone_ch = |k: &str| !is_new(k) && !ch.contains(k);
    let gone_ro = |k: &str| !is_new(k) && !ro.contains(k) && k.parse::<u64>().is_ok();
    let name = |k: &str, what: &str| -> String {
        let n = k.parse().ok().and_then(|id: u64| names.get(&id).cloned());
        match n {
            Some(n) => format!("{what}{n}"),
            None => format!("{what}{k}"),
        }
    };
    let mut out = vec![];
    let mut cut: Vec<String> = vec![];
    for (k, it) in &draft.items {
        let label = it
            .name
            .clone()
            .map_or_else(|| name(k, "#"), |n| format!("#{n}"));
        let why = if gone_ch(k) {
            (!it.delete).then(|| format!("{} was deleted in Discord", name(k, "#")))
        } else if let Some(p) = it.parent.clone().flatten().filter(|p| gone_ch(p)) {
            Some(format!(
                "{label}: its category {} was deleted in Discord",
                name(&p, "")
            ))
        } else {
            let roles = it.access.iter().flat_map(|a| a.roles.iter());
            roles
                .chain(it.grid.keys())
                .find(|r| gone_ro(r))
                .map(|r| format!("{label}: the role {} was deleted in Discord", name(r, "@")))
        };
        if gone_ch(k) || why.is_some() {
            cut.push(k.clone());
        }
        out.extend(why);
    }
    for k in &cut {
        draft.items.remove(k);
    }
    draft.roles.retain(|k, r| {
        let gone = gone_ro(k);
        if gone && !r.delete {
            out.push(format!("{} was deleted in Discord", name(k, "@")));
        }
        !gone
    });
    if let Some(o) = &mut draft.role_order {
        o.retain(|k| !gone_ro(k));
    }
    if let Some(s) = &mut draft.server {
        for (field, what) in [
            (&mut s.system_channel, "system messages channel"),
            (&mut s.afk_channel, "AFK channel"),
        ] {
            if field.clone().flatten().is_some_and(|c| gone_ch(&c)) {
                *field = None;
                out.push(format!("the {what}: it was deleted in Discord"));
            }
        }
    }
    out
}

/// After a backup load or a panic restore rewrote the server: cancels each change to a channel or
/// role that existed, and the role order and server settings, because the load put them back as
/// the owner chose (owner decision 2026-12-05, "otherwise cancel"). New channels and roles still
/// go. Returns what was cancelled, by name.
pub fn cancel_loaded(draft: &mut Draft, names: &HashMap<u64, String>) -> Vec<String> {
    let name = |k: &str, what: &str| {
        let n = k.parse().ok().and_then(|id: u64| names.get(&id).cloned());
        format!("{what}{}", n.as_deref().unwrap_or(k))
    };
    let mut out = vec![];
    draft.items.retain(|k, _| {
        let new = is_new(k);
        if !new {
            out.push(format!("{}: a backup was loaded", name(k, "#")));
        }
        new
    });
    draft.roles.retain(|k, _| {
        let new = is_new(k);
        if !new {
            out.push(format!("{}: a backup was loaded", name(k, "@")));
        }
        new
    });
    if draft.role_order.take().is_some() {
        out.push("the role order: a backup was loaded".into());
    }
    if draft.server.take().is_some() {
        out.push("the server settings: a backup was loaded".into());
    }
    out
}

/// Removes from `live` each change that is still the same as in `sent`: what a finished push sent.
/// A change made after the press stays, as a change not pushed yet.
pub fn minus(live: &mut Draft, sent: &Draft) {
    live.items.retain(|k, it| sent.items.get(k) != Some(it));
    live.roles.retain(|k, r| sent.roles.get(k) != Some(r));
    if live.role_order.is_some() && live.role_order == sent.role_order {
        live.role_order = None;
    }
    if live.server.is_some() && live.server == sent.server {
        live.server = None;
    }
    live.next = live.next.max(sent.next);
}

/// How many changes of `live` are not in `sent` as they are: the changes made after the press,
/// which a push that runs now does not send.
pub fn queued(live: &Draft, sent: &Draft) -> usize {
    let mut l = live.clone();
    minus(&mut l, sent);
    l.items.len()
        + l.roles.len()
        + usize::from(l.role_order.is_some())
        + usize::from(l.server.is_some())
}

/// What a push sends, after its checks.
pub struct Ready {
    pub tree: Vec<Node>,
    /// The draft as the people who pressed made it: the layout takes this one.
    pub reviewed: Draft,
    /// [`Ready::reviewed`] with the live followers pinned (see [`pin_follows`]).
    pub draft: Draft,
    pub steps: Vec<Step>,
}

/// Why a push does not go out.
#[derive(Debug)]
pub enum Refused {
    Text(String),
    Issues(Vec<Issue>),
}

impl Refused {
    /// One line for the page and History.
    pub fn text(&self) -> String {
        match self {
            Refused::Text(t) => t.clone(),
            Refused::Issues(i) => {
                let mut t: Vec<&str> = Vec::new();
                for x in i {
                    if !t.contains(&x.title.as_str()) {
                        t.push(x.title.as_str());
                    }
                }
                format!("the draft is not safe yet: {}", t.join("; "))
            }
        }
    }
}

/// The checks of a push against the live server, and its steps: a draft that no longer fits is
/// refused and nothing is sent.
pub async fn check(
    db: &PgPool,
    w: &World,
    l: &Live,
    mut draft: Draft,
    titles: Titles,
) -> sqlx::Result<Result<Ready, Refused>> {
    let guild = w.ctx.guild as i64;
    prune(&mut draft, &w.channels);
    super::roles::prune(&mut draft, &w.ctx.roles);
    hold_fixed(&mut draft, w);
    let valid = validate(&mut draft, &w.channels, &w.ctx)
        .and_then(|_| super::roles::validate(&mut draft, &w.channels, &w.config, &w.rc(), titles));
    if let Err(e) = valid {
        return Ok(Err(Refused::Text(e)));
    }
    if let Some(c) = super::roles::server_uses_deleted(&draft) {
        return Ok(Err(Refused::Text(format!(
            "<#{c}> is deleted in this draft: pick another AFK or system messages channel first"
        ))));
    }
    let tree = desired(&w.channels, &draft, &w.ctx);
    let issues = draft_issues(&w.channels, &tree, &w.ctx, &w.config, titles);
    let role_nodes = super::roles::desired(&w.ctx.roles, &draft, &w.rc());
    let server = draft
        .server
        .as_ref()
        .and_then(|s| super::roles::server_body(&w.settings, s));
    // A role or server change must not bring a serious problem (the quarantine role below
    // another one) or a weaker server; the channel part is checked by `issues`.
    if role_nodes.iter().any(|n| n.changed) || server.is_some() {
        let want =
            super::roles::want_settings(&w.settings, &draft.server.clone().unwrap_or_default());
        if let Some(why) = super::roles::weaker(&w.settings, &want) {
            return Ok(Err(Refused::Text(format!(
                "this push would make the server less safe: {why}"
            ))));
        }
        let safety = safety_with(l, Some(&want));
        let roles: Vec<RoleImg> = role_nodes
            .iter()
            .filter(|n| !n.deleted)
            .map(|n| n.img.clone())
            .collect();
        let c = &w.config;
        // New roles renumber the list, Brim's role too.
        let top = super::roles::bot_top(&roles, &w.ctx.setup.bot_roles, l.bot_pos);
        let after = blocking(db, guild, c, l, &safety, top, &roles, &w.channels).await?;
        let before = blocking(
            db,
            guild,
            c,
            l,
            &l.safety,
            l.bot_pos,
            &w.ctx.roles,
            &w.channels,
        )
        .await?;
        let new = after.new_since(&before);
        if !new.is_empty() {
            return Ok(Err(Refused::Text(format!(
                "this push would bring a serious problem: {}",
                new.join("; ")
            ))));
        }
    }
    if !issues.is_empty() {
        return Ok(Err(Refused::Issues(issues)));
    }
    let (pre, post) = super::roles::plan(&w.ctx.roles, &role_nodes, &w.ctx, server);
    let steps: Vec<Step> = pre
        .into_iter()
        .chain(plan(&w.channels, &tree))
        .chain(post)
        .collect();
    if let Some(why) = locked(db, guild, &steps).await? {
        return Ok(Err(Refused::Text(why)));
    }
    let reviewed = draft.clone();
    pin_follows(&mut draft, &tree);
    Ok(Ok(Ready {
        tree,
        reviewed,
        draft,
        steps,
    }))
}

/// Why `steps` must not go out: one of them writes the access of a channel that staff locked alone.
/// It would open the channel, and the unlock would put the old access back over the push.
pub async fn locked(db: &PgPool, guild: i64, steps: &[Step]) -> sqlx::Result<Option<String>> {
    let writes: Vec<u64> = steps
        .iter()
        .filter_map(|s| match s {
            Step::Overwrite { channel, .. } | Step::DropOverwrite { channel, .. } => Some(*channel),
            _ => None,
        })
        .collect();
    if writes.is_empty() {
        return Ok(None);
    }
    let locked = crate::protect::locked_channels(db, guild).await?;
    let hit = writes.iter().find(|c| locked.contains(c));
    Ok(hit.map(|c| format!("<#{c}> is locked: unlock it first, then push its access")))
}

/// The draft being sent (`pushing`), who pressed last, when the 2FA of the people who pressed
/// was, and the state the page shows.
pub struct Sending {
    pub sent: Draft,
    pub by: i64,
    /// Unix seconds of the oldest 2FA check among the people whose changes it holds.
    pub twofa_at: i64,
    pub state: Value,
}

/// The push being sent in `guild`, or None (none queued, or it was stopped).
pub async fn sending(db: &PgPool, guild: i64) -> sqlx::Result<Option<Sending>> {
    let row: Option<(Value, i64, f64, Option<Value>)> = sqlx::query_as(
        "SELECT pushing, coalesce(pushing_by, updated_by),
                coalesce(extract(epoch FROM pushing_at), 0)::float8, push_state
         FROM channel_drafts WHERE guild_id = $1 AND pushing IS NOT NULL",
    )
    .bind(guild)
    .fetch_optional(db)
    .await?;
    Ok(row.map(|(sent, by, at, state)| Sending {
        sent: serde_json::from_value(sent).unwrap_or_default(),
        by,
        twofa_at: at as i64,
        state: state.unwrap_or_else(|| json!({})),
    }))
}

/// What [`take`] found.
pub struct Taken {
    /// The job's payload as it is now.
    pub payload: Value,
    /// The push being sent (or stopped) is this job's. When false, another push of the server
    /// runs (it was held for later and this job was claimed meanwhile): this job waits for it.
    pub mine: bool,
}

/// Starts the push of job `job`: the live draft becomes the copy it sends, unless a copy is there
/// already (a run of this job or of another job took it) or this job took one before (it was
/// stopped since). The payload is read under the draft's row lock: an edit that joins the waiting
/// push writes its editor and 2FA time into the payload in the same lock, so the push never takes
/// a change without its editor. None when the job was cancelled: nothing is taken.
/// The 2FA time (`twofa_at`, unix seconds) is never later than now.
pub async fn take(db: &PgPool, guild: i64, job: i64) -> sqlx::Result<Option<Taken>> {
    let mut tx = db.begin().await?;
    sqlx::query("SELECT 1 FROM channel_drafts WHERE guild_id = $1 FOR UPDATE")
        .bind(guild)
        .execute(&mut *tx)
        .await?;
    let payload: Option<Value> =
        sqlx::query_scalar("SELECT payload FROM scheduled_jobs WHERE id = $1 AND kind = $2")
            .bind(job)
            .bind(KIND)
            .fetch_optional(&mut *tx)
            .await?;
    let Some(p) = payload else {
        tx.rollback().await?;
        return Ok(None);
    };
    let by = p["by"]
        .as_i64()
        .or_else(|| p["by"].as_str()?.parse().ok())
        .unwrap_or_default();
    sqlx::query(
        "UPDATE channel_drafts SET pushing = draft, pushing_by = $3,
                pushing_at = least(to_timestamp($4::float8), now()),
                push_state = jsonb_strip_nulls(jsonb_build_object(
                  'editors', push_state->'editors', 'pressed_at', push_state->'pressed_at',
                  'job', $2::bigint, 'phase', 'pushing'))
         WHERE guild_id = $1 AND pushing IS NULL
           AND coalesce((push_state->>'job')::bigint, 0) <> $2",
    )
    .bind(guild)
    .bind(job)
    .bind(by)
    .bind(p["twofa_at"].as_i64().unwrap_or(0) as f64)
    .execute(&mut *tx)
    .await?;
    let mine: Option<bool> = sqlx::query_scalar(
        "SELECT coalesce((push_state->>'job')::bigint, 0) = $2 FROM channel_drafts WHERE guild_id = $1",
    )
    .bind(guild)
    .bind(job)
    .fetch_optional(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(Some(Taken {
        payload: p,
        mine: mine.unwrap_or(false),
    }))
}

/// Whether the push of `guild` (running or stopped) is job `job`'s.
pub async fn owns(db: &PgPool, guild: i64, job: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM channel_drafts WHERE guild_id = $1
                         AND coalesce((push_state->>'job')::bigint, 0) = $2)",
    )
    .bind(guild)
    .bind(job)
    .fetch_one(db)
    .await
}

/// Whether a push is being sent (it was not stopped), without reading the draft.
pub async fn pushing(db: &PgPool, guild: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM channel_drafts WHERE guild_id = $1 AND pushing IS NOT NULL)",
    )
    .bind(guild)
    .fetch_one(db)
    .await
}

/// Changes the sent copy and the live draft together, under the row lock: the live draft gets
/// edits meanwhile, so both are read and written in one go. `f` returns false to write nothing.
/// Returns false when no push is being sent (it was stopped); then nothing is written.
pub async fn update(
    db: &PgPool,
    guild: i64,
    f: impl FnOnce(&mut Draft, &mut Draft) -> bool,
) -> sqlx::Result<bool> {
    change(db, guild, false, f).await
}

/// [`update`]; with `stopped` the live draft is written also when the push was stopped (the sent
/// copy is then empty and not written).
async fn change(
    db: &PgPool,
    guild: i64,
    stopped: bool,
    f: impl FnOnce(&mut Draft, &mut Draft) -> bool,
) -> sqlx::Result<bool> {
    let mut tx = db.begin().await?;
    let row: Option<(Option<Value>, Value)> =
        sqlx::query_as("SELECT pushing, draft FROM channel_drafts WHERE guild_id = $1 FOR UPDATE")
            .bind(guild)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((sent, live)) = row else {
        return Ok(false);
    };
    let pushing = sent.is_some();
    if !pushing && !stopped {
        return Ok(false);
    }
    let mut sent: Draft = sent
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let mut live: Draft = serde_json::from_value(live).unwrap_or_default();
    if f(&mut sent, &mut live) {
        sqlx::query(
            "UPDATE channel_drafts SET pushing = CASE WHEN pushing IS NULL THEN NULL ELSE $2 END,
                    draft = $3
             WHERE guild_id = $1",
        )
        .bind(guild)
        .bind(sqlx::types::Json(&sent))
        .bind(sqlx::types::Json(&live))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(pushing)
}

/// After `key` was made as `id`: both copies take the new id, so a later push or a resume never
/// makes it twice. The live draft takes it also when the push was stopped while Discord made it.
/// A new server icon leaves both copies, so a resume does not send it again. Returns false when
/// the push was stopped.
pub async fn swap(db: &PgPool, guild: i64, key: &str, id: &str) -> sqlx::Result<bool> {
    change(db, guild, true, |sent, live| {
        if key == ICON {
            let icon = |d: &Draft| d.server.as_ref().map(|s| s.icon.clone());
            if icon(live) == icon(sent) {
                if let Some(s) = &mut live.server {
                    s.icon = None;
                }
            }
            if let Some(s) = &mut sent.server {
                s.icon = None;
            }
            return true;
        }
        for d in [sent, live] {
            remap(d, key, id);
            if let Some(n) = super::channels::new_num(key) {
                d.next = d.next.max(n + 1);
            }
        }
        true
    })
    .await
}

/// The channels made in place of a deleted one (`Item::was`) whose settings did not move yet: old id
/// -> new id. Read from both copies: a push that stopped leaves them in the live draft.
pub async fn made_again(db: &PgPool, guild: i64) -> sqlx::Result<HashMap<u64, u64>> {
    let copies: Option<(Option<Value>, Value)> =
        sqlx::query_as("SELECT pushing, draft FROM channel_drafts WHERE guild_id = $1")
            .bind(guild)
            .fetch_optional(db)
            .await?;
    let (sent, live) = copies.unwrap_or_default();
    Ok([sent.unwrap_or_default(), live]
        .into_iter()
        .filter_map(|v| serde_json::from_value::<Draft>(v).ok())
        .flat_map(|d| d.items)
        .filter_map(|(key, it)| Some((it.was?, key.parse().ok()?)))
        .collect())
}

/// The settings of the channels in `moved` name the new ids now.
pub async fn settings_moved(
    db: &PgPool,
    guild: i64,
    moved: &HashMap<u64, u64>,
) -> sqlx::Result<bool> {
    change(db, guild, true, |sent, live| {
        for (old, new) in moved {
            for d in [&mut *sent, &mut *live] {
                if let Some(it) = d.items.get_mut(&new.to_string()) {
                    it.was = it.was.filter(|w| w != old);
                }
            }
        }
        true
    })
    .await
}

/// The channel or role Discord made for `key` before a crash or a stop kept its id from being
/// stored: one with the same name (and kind and category for a channel) made at `after_ms` or
/// later (owner decision 2026-12-05). None when there is none, or more than one.
pub fn adopt(
    sent: &Draft,
    key: &str,
    after_ms: i64,
    channels: &[ChannelImg],
    roles: &[RoleImg],
) -> Option<u64> {
    // Discord ids hold the time they were made.
    let new = |id: u64| ((id >> 22) as i64 + 1_420_070_400_000) >= after_ms;
    let one = |mut ids: Vec<u64>| (ids.len() == 1).then(|| ids.remove(0));
    if let Some(it) = sent.items.get(key) {
        let parent = it
            .parent
            .clone()
            .flatten()
            .and_then(|p| p.parse::<u64>().ok());
        return one(channels
            .iter()
            .filter(|c| new(c.id) && Some(c.kind) == it.kind && c.parent == parent)
            .filter(|c| {
                it.name
                    .as_deref()
                    .is_some_and(|n| c.name.eq_ignore_ascii_case(n))
            })
            .map(|c| c.id)
            .collect());
    }
    let r = sent.roles.get(key)?;
    one(roles
        .iter()
        .filter(|x| new(x.id) && r.name.as_deref() == Some(x.name.as_str()))
        .map(|x| x.id)
        .collect())
}

/// Writes `pinned` (the sent copy with its followers pinned) as the sent copy, and pins the same
/// items in the live draft where they are not changed since the press.
pub async fn pin(db: &PgPool, guild: i64, pinned: &Draft) -> sqlx::Result<bool> {
    update(db, guild, |sent, live| {
        let mut changed = false;
        for (k, it) in &pinned.items {
            if sent.items.get(k) == Some(it) {
                continue;
            }
            if live.items.get(k) == sent.items.get(k) {
                live.items.insert(k.clone(), it.clone());
            }
            sent.items.insert(k.clone(), it.clone());
            changed = true;
        }
        changed
    })
    .await
}

/// A step ended: the job's failed tries start again from none. A long push with a few Discord
/// hiccups, each followed by progress, is not stopped by the limit of tries in a row.
pub async fn progressed(db: &PgPool, job: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE scheduled_jobs SET attempts = 0 WHERE id = $1 AND attempts > 0")
        .bind(job)
        .execute(db)
        .await?;
    Ok(())
}

/// Writes the state the page shows (merged into what is there), while a push is sent. After a
/// Stop or a Cancel the row is not touched: a late write of the bot would hide "Push stopped".
pub async fn set_state(db: &PgPool, guild: i64, state: Value) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE channel_drafts SET push_state = coalesce(push_state, '{}'::jsonb) || $2
         WHERE guild_id = $1 AND pushing IS NOT NULL",
    )
    .bind(guild)
    .bind(state)
    .execute(db)
    .await?;
    Ok(())
}

/// Ends the push: nothing more is sent. With `done`, the changes it sent leave the live draft;
/// without, every change stays for the next Push. `state` is what the page shows after.
pub async fn end(db: &PgPool, guild: i64, done: bool, state: Value) -> sqlx::Result<()> {
    // One transaction under the row lock: an edit saved between the two writes would lose its
    // editor from the list.
    let mut tx = db.begin().await?;
    let row: Option<(Option<Value>, Value)> =
        sqlx::query_as("SELECT pushing, draft FROM channel_drafts WHERE guild_id = $1 FOR UPDATE")
            .bind(guild)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((sent, live)) = row else {
        return Ok(());
    };
    let mut live: Draft = serde_json::from_value(live).unwrap_or_default();
    if done {
        if let Some(sent) = sent.and_then(|v| serde_json::from_value::<Draft>(v).ok()) {
            minus(&mut live, &sent);
        }
    }
    // What belongs to this push only goes: the next one takes its own backup and 2FA check. With
    // no change left, nobody's change waits, so the list of editors goes too.
    let gone: &[&str] = match done && live.is_empty() {
        true => &["started", "backup", "creating", "editors", "pressed_at"],
        false => &["started", "backup", "creating"],
    };
    sqlx::query(
        "UPDATE channel_drafts SET pushing = NULL, draft = $4,
                push_state = (coalesce(push_state, '{}'::jsonb) - $3::text[]) || $2
         WHERE guild_id = $1",
    )
    .bind(guild)
    .bind(state)
    .bind(gone)
    .bind(sqlx::types::Json(&live))
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}

/// A History line of the push, as the dashboard's change lines.
pub async fn history(db: &PgPool, guild: i64, by: i64, text: &str) {
    let r =
        sqlx::query("INSERT INTO dashboard_audit (guild_id, user_id, text) VALUES ($1, $2, $3)")
            .bind(guild)
            .bind(by)
            .bind(text)
            .execute(db)
            .await;
    if let Err(e) = r {
        tracing::warn!(guild, "channel push history line not stored: {e:#}");
    }
}

/// Pushes whose job is gone (an older bot dropped a kind it did not know) end with every change
/// kept: the job held who pressed, so it is not made again without them.
pub async fn end_lost(db: &PgPool) -> sqlx::Result<u64> {
    Ok(sqlx::query(
        "UPDATE channel_drafts d SET pushing = NULL,
                push_state = (coalesce(push_state, '{}'::jsonb) - 'started' - 'backup' - 'creating')
                  || '{\"phase\": \"stopped\", \"why\": \"Brim was updated while it pushed; push again to finish\"}'
         WHERE d.pushing IS NOT NULL AND NOT EXISTS (
           SELECT 1 FROM scheduled_jobs j WHERE j.guild_id = d.guild_id AND j.kind = $1)",
    )
    .bind(KIND)
    .execute(db)
    .await?
    .rows_affected())
}

#[cfg(test)]
#[path = "run_tests.rs"]
mod tests;
