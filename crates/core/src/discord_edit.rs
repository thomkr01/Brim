//! Edit in Discord: a person with the level for it edits channels and categories in Discord itself
//! for a set time, then comes back to the dashboard and presses Save or Discard. Brim gives that
//! one person a role with only Manage Channels for the time, and Anti Nuke does not count their
//! channel makes and edits (never their deletes). Save sets the permissions with Brim's own
//! shapes; Discard puts the saved layout back. One row per server (`discord_edit`).
//!
//! The one rule of what the mode lets through is [`spares`]. Protection goes first: while Brim
//! protects the server, nothing is let through, and the mode ends.
use crate::push::channels::{access_of, Access, Ctx, Draft, Item};
use brim_antinuke::{ChannelImg, Image, CATEGORY};
use serde::{Deserialize, Serialize};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};

/// The permit perm "Edit Channels in Discord". Trusted Admin and above have it always.
pub const PERM: &str = "edit_in_discord";
/// The job that ends the mode at its time (or at once after Save, Discard and End now) and takes
/// the role off. Payload `{"time": true}` for the timed end.
pub const END_JOB: &str = "discord_edit_end";
/// The mode's length in minutes: 1 to 60, 30 by default (owner decision 2026-12-09).
pub const MINUTES: (i64, i64) = (1, 60);
pub const DEFAULT_MINUTES: i64 = 30;
/// The most channel ids one mode notes: the Channel Setup draft's own limit.
pub const MAX_TOUCHED: usize = 500;
/// The name of the role with only Manage Channels.
pub const ROLE_NAME: &str = "Edit in Discord";
/// Discord's Manage Channels.
pub const MANAGE_CHANNELS: u64 = 1 << 4;

/// The mode of one server.
#[derive(Debug, Clone, Serialize, sqlx::FromRow)]
pub struct Mode {
    #[serde(serialize_with = "as_text")]
    pub started_by: i64,
    /// Unix seconds.
    pub started_at: i64,
    pub ends_at: i64,
    /// `on`, `ended` or `done`.
    pub state: String,
    pub ended_why: Option<String>,
    #[serde(skip)]
    pub touched: Vec<i64>,
    #[serde(skip)]
    pub made: Vec<i64>,
    #[serde(skip)]
    pub role_id: Option<i64>,
    #[serde(skip)]
    pub role_held: bool,
    #[serde(skip)]
    pub layout_version: Option<i32>,
}

fn as_text<S: serde::Serializer>(n: &i64, s: S) -> Result<S::Ok, S::Error> {
    s.serialize_str(&n.to_string())
}

fn opt_text<S: serde::Serializer>(n: &Option<u64>, s: S) -> Result<S::Ok, S::Error> {
    match n {
        Some(n) => s.serialize_str(&n.to_string()),
        None => s.serialize_none(),
    }
}

/// The answer that gives a channel `ows`: open to the members, some roles, or staff.
fn gives(ows: &[brim_antinuke::OverwriteImg], ctx: &Ctx) -> &'static str {
    let a = access_of(ows, ctx);
    match (a.limited == Some(true), a.roles.is_empty()) {
        (false, _) => "members",
        (true, false) => "roles",
        (true, true) => "staff",
    }
}

impl Mode {
    pub fn on(&self) -> bool {
        self.state == "on"
    }

    /// Ended with changes that are not saved or discarded yet.
    pub fn unsaved(&self) -> bool {
        self.state != "done" && !self.touched.is_empty()
    }
}

/// What an audit entry of the starter did to a channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Act {
    Make,
    /// `moves_only`: the edit changed only the name and the place (no topic, slowmode, NSFW).
    Edit {
        moves_only: bool,
    },
    /// A delete or an overwrite edit: never let through.
    Other,
}

/// Whether the mode lets this action through without a count. `noted`: the database noted the
/// channel in the mode's list ([`note`]: the starter's entry, made while the mode ran, the list not
/// full), and whether the starter made that channel. Brim does not protect the server
/// (`protecting`). A make is let through; an edit of a channel the starter made, or an edit of
/// only the name and place of another one; never a delete or an overwrite edit.
pub fn spares(noted: Option<bool>, protecting: bool, act: Act) -> bool {
    !protecting
        && match act {
            Act::Make => noted.is_some(),
            Act::Edit { moves_only } => noted.is_some_and(|made| made || moves_only),
            Act::Other => false,
        }
}

macro_rules! cols {
    () => {
        "started_by, extract(epoch FROM started_at)::bigint AS started_at,
         extract(epoch FROM ends_at)::bigint AS ends_at, state, ended_why,
         touched, made, role_id, role_held, layout_version"
    };
}

/// The mode of `guild`, if it ever started.
pub async fn get(db: &PgPool, guild: i64) -> sqlx::Result<Option<Mode>> {
    sqlx::query_as(concat!(
        "SELECT ",
        cols!(),
        " FROM discord_edit WHERE guild_id = $1"
    ))
    .bind(guild)
    .fetch_optional(db)
    .await
}

/// Starts the mode in `tx` for `minutes` and queues its end; none when one is on or has unsaved
/// changes. The role id stays from the last mode.
pub async fn start(
    tx: &mut sqlx::PgConnection,
    guild: i64,
    by: i64,
    minutes: i64,
    layout_version: Option<i32>,
) -> anyhow::Result<Option<Mode>> {
    let minutes = minutes.clamp(MINUTES.0, MINUTES.1);
    let m: Option<Mode> = sqlx::query_as(concat!(
        "INSERT INTO discord_edit (guild_id, started_by, ends_at, state, layout_version)
         VALUES ($1, $2, now() + make_interval(mins => $3), 'on', $4)
         ON CONFLICT (guild_id) DO UPDATE SET started_by = $2, started_at = now(),
           ends_at = now() + make_interval(mins => $3), state = 'on', ended_why = NULL,
           touched = '{}', made = '{}', layout_version = $4
         WHERE discord_edit.state = 'done'
            OR (discord_edit.state = 'ended' AND cardinality(discord_edit.touched) = 0)
         RETURNING ",
        cols!()
    ))
    .bind(guild)
    .bind(by)
    .bind(minutes as i32)
    .bind(layout_version)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some(m) = &m {
        crate::jobs::enqueue(
            &mut *tx,
            guild,
            END_JOB,
            serde_json::json!({"time": true}),
            m.ends_at,
        )
        .await?;
    }
    Ok(m)
}

/// Notes the role and that the starter holds it: before Brim gives it, so a failure between the
/// two still takes it off.
pub async fn role_given(db: &PgPool, guild: i64, role: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE discord_edit SET role_id = $2, role_held = true WHERE guild_id = $1")
        .bind(guild)
        .bind(role)
        .execute(db)
        .await
        .map(drop)
}

/// The role is off `user` (or gone): no longer held when `user` is the last starter.
pub async fn role_taken(db: &PgPool, guild: i64, user: i64) -> sqlx::Result<()> {
    sqlx::query("UPDATE discord_edit SET role_held = false WHERE guild_id = $1 AND started_by = $2")
        .bind(guild)
        .bind(user)
        .execute(db)
        .await
        .map(drop)
}

/// Ends the mode if it is on: `ended` with changes, else `done`. With `timed`, only once its time
/// is up. Queues the job that takes the role off. True when it ended now.
pub async fn end(db: &PgPool, guild: i64, why: &str, timed: bool) -> anyhow::Result<bool> {
    let mut tx = db.begin().await?;
    let ended = sqlx::query(
        "UPDATE discord_edit SET ended_why = $2, ends_at = least(ends_at, now()),
           state = CASE WHEN cardinality(touched) = 0 THEN 'done' ELSE 'ended' END
         WHERE guild_id = $1 AND state = 'on' AND (NOT $3 OR ends_at <= now() + interval '5 seconds')",
    )
    .bind(guild)
    .bind(why)
    .bind(timed)
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if ended {
        queue_role_off(&mut tx, guild).await?;
    }
    tx.commit().await?;
    Ok(ended)
}

/// After Save or Discard, in the caller's transaction: the mode ends and the ids it worked on
/// (`done_ids`) leave the list. Ids noted since stay: then it is `ended`, not `done`.
pub async fn finish(
    tx: &mut sqlx::PgConnection,
    guild: i64,
    why: &str,
    done_ids: &[i64],
) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE discord_edit SET ends_at = least(ends_at, now()),
           ended_why = coalesce(CASE WHEN state = 'on' THEN $2 END, ended_why),
           touched = array(SELECT t FROM unnest(touched) t WHERE t <> ALL($3)),
           made = array(SELECT t FROM unnest(made) t WHERE t <> ALL($3)),
           state = CASE WHEN EXISTS (SELECT 1 FROM unnest(touched) t WHERE t <> ALL($3))
                        THEN 'ended' ELSE 'done' END
         WHERE guild_id = $1",
    )
    .bind(guild)
    .bind(why)
    .bind(done_ids)
    .execute(&mut *tx)
    .await?;
    queue_role_off(tx, guild).await
}

/// Queues the job that takes the role off the starter now. It names the person and the role, so
/// a new mode started before it runs does not keep it on the last starter.
pub async fn queue_role_off(tx: &mut sqlx::PgConnection, guild: i64) -> anyhow::Result<()> {
    let row: Option<(i64, Option<i64>)> =
        sqlx::query_as("SELECT started_by, role_id FROM discord_edit WHERE guild_id = $1")
            .bind(guild)
            .fetch_optional(&mut *tx)
            .await?;
    let Some((user, Some(role))) = row else {
        return Ok(());
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    let p = serde_json::json!({"user": user.to_string(), "role": role.to_string()});
    crate::jobs::enqueue(&mut *tx, guild, END_JOB, p, now).await?;
    Ok(())
}

/// Notes a channel of an audit entry of `by` made at `at_ms` (the entry's own time, so an entry
/// read after downtime is judged at its time): only while the mode of `by` ran then and was not
/// saved or discarded yet, at most [`MAX_TOUCHED`]. `made`: the entry made the channel. The
/// database decides: Some(whether the starter made the channel) when it is in the list now.
pub async fn note(
    db: &PgPool,
    guild: i64,
    by: i64,
    channel: i64,
    at_ms: i64,
    made: bool,
) -> sqlx::Result<Option<bool>> {
    sqlx::query_scalar(
        "UPDATE discord_edit SET
           touched = CASE WHEN $3 = ANY(touched) THEN touched ELSE array_append(touched, $3) END,
           made = CASE WHEN $5 AND NOT ($3 = ANY(made)) THEN array_append(made, $3) ELSE made END
         WHERE guild_id = $1 AND started_by = $2 AND state <> 'done'
           AND to_timestamp($4 / 1000.0) >= started_at AND to_timestamp($4 / 1000.0) < ends_at
           AND ($3 = ANY(touched) OR cardinality(touched) < $6)
         RETURNING $3 = ANY(made)",
    )
    .bind(guild)
    .bind(by)
    .bind(channel)
    .bind(at_ms as f64)
    .bind(made)
    .bind(MAX_TOUCHED as i32)
    .fetch_optional(db)
    .await
}

/// What the starter did to one channel, for the Save list.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Change {
    pub id: String,
    pub name: String,
    pub kind: u8,
    /// The name of its category now (made and changed) or before (deleted).
    pub category: Option<String>,
    /// Its category's id, so the Save list follows a new category's answer.
    #[serde(serialize_with = "opt_text")]
    pub category_id: Option<u64>,
    /// For a new channel in a category the starter did not make: what that category gives, as
    /// an answer (`members`, `staff` or `roles`). The list never offers it twice.
    pub category_gives: Option<&'static str>,
    /// `new`, `changed` or `deleted`.
    pub what: &'static str,
    /// The answer Save takes when none is given: `category` or `members`. None: one must be
    /// picked (no verification, so no safe default).
    pub default: Option<&'static str>,
}

/// One answer of the Save list for a new channel or category.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pick {
    /// `category` (same as its category), `members` (the verified members, or @everyone without
    /// verification), `staff`, or `roles`.
    pub see: String,
    #[serde(default)]
    pub roles: Vec<String>,
    /// `staff`: members read and staff write (text and announcement channels).
    #[serde(default)]
    pub write: Option<String>,
}

/// The ids Save and Discard work on: the noted channels, the channels of a saved category that
/// was deleted (Discord moved them out of it), never a temporary channel (`temp`).
pub fn ids(
    touched: &[i64],
    live: &[ChannelImg],
    saved: &[ChannelImg],
    temp: &HashSet<u64>,
) -> Vec<u64> {
    let mut out: Vec<u64> = touched.iter().map(|&t| t as u64).collect();
    let gone_cats: Vec<u64> = out
        .iter()
        .copied()
        .filter(|id| !live.iter().any(|c| c.id == *id))
        .filter(|id| saved.iter().any(|c| c.id == *id && c.kind == CATEGORY))
        .collect();
    out.extend(
        saved
            .iter()
            .filter(|c| c.parent.is_some_and(|p| gone_cats.contains(&p)))
            .filter(|c| live.iter().any(|l| l.id == c.id))
            .map(|c| c.id),
    );
    out.retain(|id| !temp.contains(id));
    out.sort_unstable();
    out.dedup();
    out
}

/// The saved layout with the ids of now: a role or channel that was made again has a new id.
/// Matched as a restore matches (by id, then by name), never to a channel the starter made
/// (`made`). The old id of a remade channel is then in neither list, so Save and Discard skip it.
pub fn as_now(saved: &Image, live: &Image, made: &[i64]) -> Image {
    let mut others = live.clone();
    others.channels.retain(|c| !is_made(made, c.id));
    let map = brim_antinuke::plan(saved, &others, &HashSet::new(), false).id_map;
    let now = |id: u64| map.get(&id).copied().unwrap_or(id);
    let mut out = saved.clone();
    for c in &mut out.channels {
        c.id = now(c.id);
        c.parent = c.parent.map(now);
        for o in c.overwrites.iter_mut().filter(|o| o.is_role) {
            o.target = now(o.target);
        }
    }
    for r in &mut out.roles {
        r.id = now(r.id);
    }
    out
}

/// Whether the starter made `id` in the mode (the mode's `made` list): only these are new.
fn is_made(made: &[i64], id: u64) -> bool {
    made.contains(&(id as i64))
}

/// The answer Save takes for a new channel when none is given.
fn default_pick(c: &ChannelImg, verified: bool) -> Option<&'static str> {
    if c.kind != CATEGORY && c.parent.is_some() {
        Some("category")
    } else if verified {
        Some("members")
    } else {
        None
    }
}

/// The Save list: what the starter made, changed and deleted. With main roles (`ctx`) "members"
/// means the verified members and is a safe default.
pub fn changes(
    ids: &[u64],
    live: &[ChannelImg],
    saved: &[ChannelImg],
    made: &[i64],
    ctx: &Ctx,
) -> Vec<Change> {
    let verified = !ctx.setup.main_roles.is_empty();
    let name_in = |list: &[ChannelImg], id: Option<u64>| {
        id.and_then(|p| list.iter().find(|c| c.id == p))
            .map(|c| c.name.clone())
    };
    let mut out = vec![];
    for &id in ids {
        let (l, s) = (
            live.iter().find(|c| c.id == id),
            saved.iter().find(|c| c.id == id),
        );
        let (c, what) = match (l, s) {
            (Some(l), _) if is_made(made, id) => (l, "new"),
            (Some(l), _) => (l, "changed"),
            (None, Some(s)) => (s, "deleted"),
            (None, None) => continue,
        };
        out.push(Change {
            id: id.to_string(),
            name: c.name.clone(),
            kind: c.kind,
            category: match what {
                "deleted" => name_in(saved, c.parent),
                _ => name_in(live, c.parent),
            },
            what,
            default: (what == "new").then(|| default_pick(c, verified)).flatten(),
            category_id: c.parent,
            category_gives: c
                .parent
                .filter(|p| what == "new" && c.kind != CATEGORY && !is_made(made, *p))
                .and_then(|p| live.iter().find(|x| x.id == p))
                .map(|cat| gives(&cat.overwrites, ctx)),
        });
    }
    out
}

/// The access of one answer.
fn access(c: &ChannelImg, p: &Pick, ctx: &Ctx) -> Result<Option<Access>, String> {
    let write_staff = matches!(c.kind, 0 | 5) && p.write.as_deref() == Some("staff");
    Ok(Some(
        match p.see.as_str() {
            "category" if c.kind == CATEGORY || c.parent.is_none() => {
                return Err(format!("{} has no category to follow", c.name))
            }
            "category" => return Ok(None),
            "members" => Access {
                limited: Some(false),
                read_only: write_staff,
                ..Default::default()
            },
            "staff" => Access {
                limited: Some(true),
                ..Default::default()
            },
            "roles" => {
                let ok = !p.roles.is_empty()
                    && p.roles.len() <= 25
                    && p.roles.iter().all(|r| {
                        r.parse()
                            .is_ok_and(|r| ctx.pickable(r) && ctx.roles.iter().any(|x| x.id == r))
                    });
                if !ok {
                    return Err(format!("pick a role that can see {}", c.name));
                }
                Access {
                    roles: p.roles.clone(),
                    limited: Some(true),
                    ..Default::default()
                }
            }
            _ => return Err(format!("pick who can see {}", c.name)),
        }
        .with_staff(),
    ))
}

trait Staff {
    fn with_staff(self) -> Self;
}

impl Staff for Access {
    /// Staff see every channel the mode makes: hiding one from staff is Channel Setup's.
    fn with_staff(mut self) -> Self {
        self.staff = true;
        self
    }
}

/// The Channel Setup draft of a Save. Only a channel or category the starter made gets a step: it
/// starts from no overwrites (`clean`), so an overwrite made by hand is never taken, and gets its
/// answer's access, or its category's. Every other channel keeps its access: the starter could not
/// change it (no Manage Roles), so Save never opens a channel wider. Deleted channels need no step.
pub fn save_draft(
    ids: &[u64],
    live: &[ChannelImg],
    made: &[i64],
    ctx: &Ctx,
    picks: &HashMap<String, Pick>,
) -> Result<Draft, String> {
    let verified = !ctx.setup.main_roles.is_empty();
    let mut d = Draft::default();
    for &id in ids {
        let Some(c) = live.iter().find(|c| c.id == id) else {
            continue;
        };
        if !is_made(made, id) {
            continue;
        }
        let key = id.to_string();
        let pick = match picks.get(&key) {
            Some(p) => p.clone(),
            None => Pick {
                see: default_pick(c, verified)
                    .ok_or_else(|| format!("pick who can see {}", c.name))?
                    .into(),
                ..Default::default()
            },
        };
        let access = access(c, &pick, ctx)?;
        let it = Item {
            clean: true,
            reset: access.is_none(),
            access,
            ..Default::default()
        };
        d.items.insert(key, it);
    }
    Ok(d)
}

/// The Channel Setup draft of a Discard: the saved layout back for the noted channels. A channel
/// the starter made is deleted, a changed one gets its saved name and place (its access did not
/// change), a deleted one is made again empty with its saved access (new keys from `next`). A
/// saved category that is gone and not made again leaves its channel without a category. A
/// channel made again names the old one (`was`), so the settings move there.
pub fn discard_draft(
    ids: &[u64],
    live: &[ChannelImg],
    saved: &[ChannelImg],
    made: &[i64],
    ctx: &Ctx,
    next: u64,
) -> Draft {
    let mut d = Draft {
        next,
        ..Default::default()
    };
    // Deleted ones first, categories first: a remade channel names its remade category's key.
    let mut keys: HashMap<u64, String> = HashMap::new();
    let mut gone: Vec<&ChannelImg> = ids
        .iter()
        .filter(|id| !live.iter().any(|c| c.id == **id))
        .filter_map(|id| saved.iter().find(|c| c.id == *id))
        .collect();
    gone.sort_by_key(|c| c.kind != CATEGORY);
    for (c, n) in gone.iter().zip(next..) {
        keys.insert(c.id, format!("new-{n}"));
    }
    let parent_key = |p: Option<u64>| {
        p.and_then(|p| {
            keys.get(&p)
                .cloned()
                .or_else(|| live.iter().any(|c| c.id == p).then(|| p.to_string()))
        })
    };
    for c in gone {
        d.items.insert(
            keys[&c.id].clone(),
            Item {
                kind: Some(c.kind),
                name: Some(c.name.clone()),
                parent: Some(parent_key(c.parent)),
                position: Some(c.position),
                access: Some(access_of(&c.overwrites, ctx)),
                was: Some(c.id),
                ..Default::default()
            },
        );
    }
    for &id in ids {
        let Some(l) = live.iter().find(|c| c.id == id) else {
            continue;
        };
        let key = id.to_string();
        if is_made(made, id) {
            let it = Item {
                delete: true,
                ..Default::default()
            };
            d.items.insert(key, it);
            continue;
        }
        // Without a saved layout a changed channel stays as it is.
        let Some(s) = saved.iter().find(|c| c.id == id) else {
            continue;
        };
        let mut it = Item::default();
        if s.name != l.name {
            it.name = Some(s.name.clone());
        }
        if s.parent != l.parent || s.position != l.position {
            it.parent = Some(parent_key(s.parent));
            it.position = Some(s.position);
        }
        if it != Item::default() {
            d.items.insert(key, it);
        }
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_starters_makes_and_moves_go_through_while_calm() {
        let edit = |moves_only| Act::Edit { moves_only };
        // Not noted (another person, outside the time, the list full): never.
        assert!(!spares(None, false, Act::Make));
        assert!(spares(Some(true), false, Act::Make));
        // A channel the starter made: any edit; another channel: only its name and place.
        assert!(spares(Some(true), false, edit(false)));
        assert!(spares(Some(false), false, edit(true)));
        assert!(!spares(Some(false), false, edit(false)));
        // A delete or an overwrite edit, or Brim protects the server.
        assert!(!spares(Some(true), false, Act::Other));
        assert!(!spares(Some(true), true, Act::Make));
    }

    use crate::push::channels::{desired, tests::ctx, VIEW};
    use brim_antinuke::OverwriteImg;

    const G: u64 = 1;
    const STAFF: u64 = 50;
    const MAIN: u64 = 99;
    /// A channel and a category the starter made.
    const NEW: u64 = 1_000;
    const MADE: [i64; 2] = [NEW as i64, NEW as i64 + 1];

    fn ow(target: u64, is_role: bool, allow: u64, deny: u64) -> OverwriteImg {
        OverwriteImg {
            target,
            is_role,
            allow,
            deny,
        }
    }

    fn ch(id: u64, kind: u8, parent: Option<u64>, overwrites: Vec<OverwriteImg>) -> ChannelImg {
        ChannelImg {
            more: Default::default(),
            id,
            name: format!("c{id}"),
            kind,
            parent,
            position: 0,
            topic: None,
            nsfw: false,
            overwrites,
        }
    }

    fn sees(c: &ChannelImg, target: u64) -> bool {
        c.overwrites
            .iter()
            .any(|o| o.target == target && o.allow & VIEW != 0)
    }

    fn after(live: &[ChannelImg], d: &Draft, id: u64) -> ChannelImg {
        desired(live, d, &ctx())
            .into_iter()
            .find(|n| n.img.id == id)
            .unwrap()
            .img
    }

    /// A staff-only category (10), and in it a hand-made new channel that a member opened to
    /// themselves (member 777), and an old channel (11) someone else opened to @everyone.
    fn server() -> (Vec<ChannelImg>, Vec<ChannelImg>) {
        let staff_only = vec![ow(G, true, 0, VIEW), ow(STAFF, true, VIEW, 0)];
        let saved = vec![
            ch(10, CATEGORY, None, staff_only.clone()),
            ch(11, 0, Some(10), staff_only.clone()),
        ];
        let live = vec![
            ch(10, CATEGORY, None, staff_only.clone()),
            ch(11, 0, Some(10), vec![ow(G, true, VIEW, 0)]),
            ch(
                NEW,
                0,
                Some(10),
                vec![ow(G, true, 0, VIEW), ow(777, false, VIEW, 0)],
            ),
            ch(NEW + 1, CATEGORY, None, vec![ow(777, false, VIEW, 0)]),
        ];
        (saved, live)
    }

    #[test]
    fn save_never_keeps_a_hand_made_overwrite_or_touches_another_channel() {
        let (_, live) = server();
        let ids = [11, NEW, NEW + 1];
        let d = save_draft(&ids, &live, &MADE, &ctx(), &HashMap::new()).unwrap();
        // The new channel follows its category; the member's own overwrite is gone.
        let c = after(&live, &d, NEW);
        assert!(!sees(&c, 777) && sees(&c, STAFF), "{c:?}");
        // The new category is for the verified members by default, nothing by hand.
        let cat = after(&live, &d, NEW + 1);
        assert!(
            !sees(&cat, 777) && sees(&cat, MAIN) && !sees(&cat, G),
            "{cat:?}"
        );
        // A channel the starter did not make gets no step: Save sets no access there.
        assert!(!d.items.contains_key("11"));
        // A channel made after the start by someone else is not new either.
        let d = save_draft(&[NEW], &live, &[], &ctx(), &HashMap::new()).unwrap();
        assert!(d.items.is_empty());
    }

    #[test]
    fn save_answers_are_checked() {
        let (_, live) = server();
        let pick = |see: &str, roles: &[&str]| {
            HashMap::from([(
                NEW.to_string(),
                Pick {
                    see: see.into(),
                    roles: roles.iter().map(|r| r.to_string()).collect(),
                    write: Some("staff".into()),
                },
            )])
        };
        let run = |p| save_draft(&[NEW], &live, &MADE, &ctx(), &p);
        // A staff role or an unknown one is no role to pick; a known custom role is.
        assert!(run(pick("roles", &[&STAFF.to_string()])).is_err());
        assert!(run(pick("roles", &["123456"])).is_err());
        assert!(run(pick("roles", &["5"])).is_ok());
        assert!(run(pick("nobody", &[])).is_err());
        let d = run(pick("members", &[])).unwrap();
        assert!(d.items[&NEW.to_string()].access.as_ref().unwrap().read_only);
        // Without verification a channel outside a category has no safe default.
        let mut c = ctx();
        c.setup.main_roles.clear();
        let loose = vec![ch(NEW, 0, None, vec![])];
        assert!(save_draft(&[NEW], &loose, &MADE, &c, &HashMap::new()).is_err());
        let cat = vec![ch(NEW, CATEGORY, None, vec![])];
        assert!(save_draft(&[NEW], &cat, &MADE, &ctx(), &pick("category", &[])).is_err());
    }

    #[test]
    fn discard_puts_the_saved_layout_back() {
        let (mut saved, mut live) = server();
        saved.push(ch(12, CATEGORY, None, vec![]));
        saved.push(ch(13, 0, Some(12), vec![]));
        // 12 was deleted in Discord, so its channel 13 is now outside a category.
        live.push(ch(13, 0, None, vec![]));
        live[1].name = "renamed".into();
        let ids = ids(&[11, 12, NEW as i64], &live, &saved, &HashSet::new());
        assert_eq!(ids, vec![11, 12, 13, NEW]);
        let d = discard_draft(&ids, &live, &saved, &MADE, &ctx(), 4);
        assert_eq!(d.items["new-4"].was, Some(12));
        assert!(d.items[&NEW.to_string()].delete);
        assert_eq!(d.items["11"].name.as_deref(), Some("c11"));
        // Its access is not the starter's work: Discard leaves it.
        assert!(!d.items["11"].clean && d.items["11"].access.is_none());
        let remade = &d.items["new-4"];
        assert_eq!(
            (remade.kind, remade.name.as_deref()),
            (Some(CATEGORY), Some("c12"))
        );
        assert_eq!(d.items["13"].parent, Some(Some("new-4".into())));
        // A channel someone else made is never deleted; a gone category not made again leaves
        // its channel without one.
        let d = discard_draft(&[NEW], &live, &saved, &[], &ctx(), 4);
        assert!(d.items.is_empty());
        let d = discard_draft(&[13], &live, &saved, &MADE, &ctx(), 4);
        assert_eq!(d.items["13"].parent, Some(None));
        // A temporary channel is never part of it.
        assert!(super::ids(&[11], &live, &saved, &HashSet::from([11])).is_empty());
    }

    #[test]
    fn the_save_list_names_each_change() {
        let (saved, live) = server();
        let list = changes(&[11, NEW, NEW + 1, 12], &live, &saved, &MADE, &ctx());
        let what: Vec<_> = list.iter().map(|c| (c.what, c.default)).collect();
        assert_eq!(
            what,
            vec![
                ("changed", None),
                ("new", Some("category")),
                ("new", Some("members"))
            ]
        );
        assert_eq!(list[1].category.as_deref(), Some("c10"));
        // Its category 10 is staff only and was not made in the mode.
        assert_eq!(list[1].category_gives, Some("staff"));
        let mut c = ctx();
        c.setup.main_roles.clear();
        let list = changes(&[NEW + 1], &live, &saved, &MADE, &c);
        assert_eq!(list[0].default, None);
    }

    /// Runs only when DATABASE_URL points at a scratch Postgres.
    #[tokio::test]
    async fn one_mode_at_a_time_and_unsaved_work_blocks_a_new_one() {
        let Ok(url) = crate::db::test_url() else {
            return;
        };
        let db = crate::db::connect(&url).await.unwrap();
        let g: i64 = 7_280_000_000 + std::process::id() as i64;
        let clean = || async {
            for q in [
                "DELETE FROM discord_edit WHERE guild_id = $1",
                "DELETE FROM scheduled_jobs WHERE guild_id = $1",
            ] {
                sqlx::query(q).bind(g).execute(&db).await.unwrap();
            }
        };
        clean().await;
        let mut tx = db.begin().await.unwrap();
        let m = start(&mut tx, g, 7, 30, None).await.unwrap().unwrap();
        assert!(m.on());
        assert!(start(&mut tx, g, 8, 30, None).await.unwrap().is_none());
        tx.commit().await.unwrap();
        // Only the starter's channels of entries made while it runs are noted, once each.
        // `started_at` is whole seconds, rounded: one second on is always inside the mode.
        let now = (m.started_at + 1) * 1000;
        assert_eq!(note(&db, g, 7, 11, now, true).await.unwrap(), Some(true));
        assert_eq!(note(&db, g, 7, 11, now, false).await.unwrap(), Some(true));
        assert_eq!(note(&db, g, 7, 14, now, false).await.unwrap(), Some(false));
        assert_eq!(note(&db, g, 8, 12, now, true).await.unwrap(), None);
        assert_eq!(note(&db, g, 7, 13, now - 5_000, true).await.unwrap(), None);
        let m = get(&db, g).await.unwrap().unwrap();
        assert_eq!((m.touched, m.made), (vec![11, 14], vec![11]));
        // The timed end waits for its time; an end with changes keeps them for Save.
        assert!(!end(&db, g, "time", true).await.unwrap());
        assert!(end(&db, g, "ended", false).await.unwrap());
        let m = get(&db, g).await.unwrap().unwrap();
        assert!(m.unsaved() && !m.on());
        let mut tx = db.begin().await.unwrap();
        assert!(start(&mut tx, g, 7, 30, None).await.unwrap().is_none());
        // Save worked on 11 only: 14 stays, so no new mode yet.
        finish(&mut tx, g, "saved", &[11]).await.unwrap();
        assert!(start(&mut tx, g, 7, 30, None).await.unwrap().is_none());
        finish(&mut tx, g, "saved", &[14]).await.unwrap();
        assert!(start(&mut tx, g, 7, 30, None).await.unwrap().is_some());
        tx.commit().await.unwrap();
        clean().await;
    }
}
