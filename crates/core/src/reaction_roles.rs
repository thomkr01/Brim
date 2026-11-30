//! Reaction roles: a post is one message with up to five menus. A member picks roles from a menu
//! with a button (a private list), a drop-down, or real reactions. This file holds the rows, the
//! checks every save and every pick share, and [`plan`], which turns a pick into the roles to add
//! and take. The bot and the dashboard both read it.
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{types::Json, PgPool};
use std::collections::{HashMap, HashSet};
use twilight_model::id::{marker::RoleMarker, Id};

/// Posts per server (abuse limit).
pub const MAX_POSTS: i64 = 25;
/// Menus under one post (Discord's five rows).
pub const MAX_MENUS: usize = 5;
/// Roles of a button or drop-down menu (Discord's limit for one list).
pub const MAX_LIST: usize = 25;
/// Roles of a reaction menu (Discord's limit for reactions on one message).
pub const MAX_REACTIONS: usize = 20;
/// A button's text (Discord's limit).
pub const MAX_LABEL: usize = 80;
/// A role's label and description in a list (Discord's limit).
pub const MAX_ITEM: usize = 100;
/// The reaction menu's emoji can be standard, Brim's or the server's own.
pub const NAME_MAX: usize = 45;

/// How a member picks. A reaction menu takes the whole post.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    /// One button opens a private list with the member's roles ticked.
    #[default]
    Button,
    /// A drop-down under the post.
    Menu,
    /// Brim adds the reactions; members press them.
    Reaction,
}

/// How many roles of one menu a member may hold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pick {
    #[default]
    Any,
    /// A new pick takes the old one.
    One,
}

/// What a pick may do. `Add` never takes a role, `Remove` never gives one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    #[default]
    Both,
    Add,
    Remove,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub role: Id<RoleMarker>,
    /// Empty: the role's name.
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub description: String,
    /// A Brim emoji (`{e:name}`), a standard one, or `<:name:id>`. Required by a reaction menu.
    #[serde(default)]
    pub emoji: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Menu {
    #[serde(default)]
    pub style: Style,
    pub items: Vec<Item>,
    #[serde(default)]
    pub pick: Pick,
    /// With `Any`: at most this many roles (0: no limit).
    #[serde(default)]
    pub max: u8,
    #[serde(default)]
    pub mode: Mode,
    /// A button menu's button text, a drop-down's placeholder.
    #[serde(default)]
    pub label: String,
    /// A button menu's button emoji.
    #[serde(default)]
    pub emoji: String,
}

impl Menu {
    pub fn roles(&self) -> impl Iterator<Item = Id<RoleMarker>> + '_ {
        self.items.iter().map(|i| i.role)
    }

    /// The most roles a member may pick at once (Discord's list limit when there is none).
    pub fn most(&self) -> usize {
        match (self.pick, self.max) {
            (Pick::One, _) => 1,
            (_, 0) => self.items.len().max(1),
            (_, m) => (m as usize).min(self.items.len().max(1)),
        }
    }
}

/// The checks of a post before it is saved: shapes only. Which roles may be offered is
/// [`refusal`], and needs what Discord says about the roles.
pub fn check(menus: &[Menu]) -> Result<(), String> {
    if menus.is_empty() {
        return Err("Add a menu.".into());
    }
    if menus.len() > MAX_MENUS {
        return Err(format!("A post has at most {MAX_MENUS} menus."));
    }
    if menus.iter().any(|m| m.style == Style::Reaction) && menus.len() > 1 {
        return Err("A reaction menu takes the whole post. Use one menu.".into());
    }
    for (n, m) in menus.iter().enumerate() {
        let at = if menus.len() > 1 {
            format!("Menu {}: ", n + 1)
        } else {
            String::new()
        };
        let limit = if m.style == Style::Reaction {
            MAX_REACTIONS
        } else {
            MAX_LIST
        };
        if m.items.is_empty() {
            return Err(format!("{at}Add at least one role."));
        }
        if m.items.len() > limit {
            return Err(format!(
                "{at}A menu of this kind has at most {limit} roles."
            ));
        }
        let mut seen = HashSet::new();
        let mut emojis = HashSet::new();
        for i in &m.items {
            if !seen.insert(i.role) {
                return Err(format!("{at}A role is on the menu twice."));
            }
            if i.label.chars().count() > MAX_ITEM || i.description.chars().count() > MAX_ITEM {
                return Err(format!(
                    "{at}A label or description is over {MAX_ITEM} letters."
                ));
            }
            if m.style == Style::Reaction {
                if crate::giveaways::button_emoji(&i.emoji).is_none() {
                    return Err(format!("{at}Every role of a reaction menu needs an emoji."));
                }
                if !emojis.insert(i.emoji.trim().to_string()) {
                    return Err(format!("{at}An emoji is used twice."));
                }
            } else if !i.emoji.trim().is_empty()
                && crate::giveaways::button_emoji(&i.emoji).is_none()
            {
                return Err(format!("{at}An emoji is not one Discord takes."));
            }
        }
        if m.label.chars().count() > MAX_LABEL {
            return Err(format!("{at}The button text is over {MAX_LABEL} letters."));
        }
        if m.max as usize > MAX_LIST || (m.pick == Pick::Any && m.max as usize > m.items.len()) {
            return Err(format!(
                "{at}The number limit is more than the roles on the menu."
            ));
        }
        if m.pick == Pick::One && m.mode != Mode::Both {
            return Err(format!(
                "{at}\"One\" needs adding and taking, so it cannot be add-only or remove-only."
            ));
        }
    }
    Ok(())
}

/// What a member did, as [`plan`] reads it.
pub enum How<'a> {
    /// The ticked roles of the private list: the member wants exactly these of the menu.
    List(&'a [Id<RoleMarker>]),
    /// The drop-down: each role picked is switched (given, or taken when held).
    Toggle(&'a [Id<RoleMarker>]),
    /// A reaction added or removed.
    Add(Id<RoleMarker>),
    Remove(Id<RoleMarker>),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Change {
    pub add: Vec<Id<RoleMarker>>,
    pub remove: Vec<Id<RoleMarker>>,
}

/// More roles than the menu's limit.
#[derive(Debug, PartialEq, Eq)]
pub struct Limit(pub usize);

/// The roles to give and take so the member ends where `how` says. `have` is every role the
/// member holds. Only roles of the menu change, in the menu's order.
pub fn plan(menu: &Menu, have: &HashSet<Id<RoleMarker>>, how: How<'_>) -> Result<Change, Limit> {
    let offered: Vec<Id<RoleMarker>> = menu.roles().collect();
    let held: HashSet<Id<RoleMarker>> = offered
        .iter()
        .copied()
        .filter(|r| have.contains(r))
        .collect();
    let on = |r: &Id<RoleMarker>| offered.contains(r);
    let mut want: HashSet<Id<RoleMarker>> = match how {
        How::List(p) => p.iter().copied().filter(on).collect(),
        How::Toggle(p) => {
            let p: HashSet<_> = p.iter().copied().filter(on).collect();
            held.symmetric_difference(&p).copied().collect()
        }
        How::Add(r) => held.iter().copied().chain(on(&r).then_some(r)).collect(),
        How::Remove(r) => held.iter().copied().filter(|x| *x != r).collect(),
    };
    if menu.pick == Pick::One && want.len() > 1 {
        // The newest pick stays; with no new one (a menu changed under the member) the first.
        let new = offered
            .iter()
            .rev()
            .find(|r| want.contains(r) && !held.contains(r));
        let keep = new
            .or_else(|| offered.iter().find(|r| want.contains(r)))
            .copied();
        want = keep.into_iter().collect();
    }
    let mut add: Vec<_> = offered
        .iter()
        .copied()
        .filter(|r| want.contains(r) && !held.contains(r))
        .collect();
    let mut remove: Vec<_> = offered
        .iter()
        .copied()
        .filter(|r| held.contains(r) && !want.contains(r))
        .collect();
    match menu.mode {
        Mode::Add => remove.clear(),
        Mode::Remove => add.clear(),
        Mode::Both => {}
    }
    if menu.pick == Pick::Any && menu.max > 0 {
        let after = held.len() + add.len() - remove.len();
        // Giving more than the limit allows is refused; taking is always fine.
        if after > menu.max as usize && !add.is_empty() {
            return Err(Limit(menu.max as usize));
        }
    }
    Ok(Change { add, remove })
}

/// Why a role cannot be on a menu. Shared by the save, the Overview and every pick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    Gone,
    Everyone,
    Managed,
    Above,
    Dangerous,
    Channel,
    Permit,
    Verification,
    Quarantine,
    Winner,
}

impl Why {
    pub fn text(self) -> &'static str {
        match self {
            Why::Gone => "the role is not in this server any more",
            Why::Everyone => "it is @everyone",
            Why::Managed => "Discord manages it (a bot, booster or integration role)",
            Why::Above => "it is not below Brim's highest role",
            Why::Dangerous => "it has a dangerous permission",
            Why::Channel => "it has a dangerous permission in a channel",
            Why::Permit => "it is a permit or staff role",
            Why::Verification => "it is a verification role",
            Why::Quarantine => "it is a quarantine, warned or timeout role",
            Why::Winner => "it is a giveaway winner role",
        }
    }
}

/// What Discord says about one role.
pub struct Facts {
    pub managed: bool,
    pub rank: i64,
    pub perms: u64,
    /// A dangerous permission that a channel overwrite gives this role, when the dashboard knows
    /// the channels (the bot's press does not).
    pub channel: bool,
}

/// A permission a channel overwrite must not give a role that a menu offers: Manage Channel,
/// Manage Messages, Mention Everyone, Manage Webhooks, Manage Threads.
pub const CHANNEL_DANGER: u64 = (1 << 4) | (1 << 13) | (1 << 17) | (1 << 29) | (1 << 34);

/// Roles that Brim's own settings tie to something: never offered.
#[derive(Default)]
pub struct Tied(pub HashMap<i64, Why>);

impl Tied {
    /// The roles the dashboard's saved settings tie to something.
    pub async fn read(pool: &PgPool, guild: i64, config: &Value) -> Result<Self> {
        let ids = |v: &Value| -> Vec<i64> {
            v.as_array()
                .into_iter()
                .flatten()
                .filter_map(|x| x.as_str()?.parse().ok())
                .collect()
        };
        let mut listed: Vec<(i64, Why)> = vec![];
        let mut verification = ids(&config["verification"]["roles"]);
        // Verified members get the main roles when verification names none of its own.
        if verification.is_empty() && config["verification"]["enabled"] == true {
            verification = ids(&config["lockdown"]["main_roles"]);
        }
        listed.extend(verification.into_iter().map(|r| (r, Why::Verification)));
        if let Some(r) = config["antinuke"]["quarantine_role"]
            .as_str()
            .and_then(|r| r.parse().ok())
        {
            listed.push((r, Why::Quarantine));
        }
        let warned = ids(&config["panic"]["warned_roles"])
            .into_iter()
            .chain(ids(&config["joinraid"]["warned_roles"]));
        listed.extend(warned.map(|r| (r, Why::Quarantine)));
        Self::with(pool, guild, listed).await
    }

    /// The roles in `listed`, and the permit, level and giveaway winner roles of the server.
    /// The bot passes what its parsed settings tie.
    pub async fn with(pool: &PgPool, guild: i64, listed: Vec<(i64, Why)>) -> Result<Self> {
        let mut m: HashMap<i64, Why> = listed.into_iter().collect();
        for r in crate::permits::permit_roles(pool, guild).await? {
            m.insert(r, Why::Permit);
        }
        let winners: Vec<i64> = sqlx::query_scalar(
            "SELECT DISTINCT (extras->>'winner_role')::bigint FROM giveaways
             WHERE guild_id = $1 AND extras->>'winner_role' IS NOT NULL",
        )
        .bind(guild)
        .fetch_all(pool)
        .await?;
        for r in winners {
            m.insert(r, Why::Winner);
        }
        Ok(Self(m))
    }
}

/// Why `role` of `guild` cannot be offered, or none. `facts` is none for a role Discord does not
/// list. `bot_top` is Brim's highest role, as a [`crate::roles::ranks`] position.
pub fn refusal(
    guild: u64,
    role: u64,
    facts: Option<&Facts>,
    bot_top: i64,
    tied: &Tied,
    dangerous: u64,
) -> Option<Why> {
    let Some(f) = facts else {
        return Some(Why::Gone);
    };
    if role == guild {
        return Some(Why::Everyone);
    }
    if f.managed {
        return Some(Why::Managed);
    }
    if f.rank >= bot_top {
        return Some(Why::Above);
    }
    if let Some(w) = tied.0.get(&(role as i64)) {
        return Some(*w);
    }
    if f.perms & dangerous != 0 {
        return Some(Why::Dangerous);
    }
    f.channel.then_some(Why::Channel)
}

// ---------------------------------------------------------------------------------------------
// Rows

#[derive(Clone, Debug, sqlx::FromRow)]
pub struct Post {
    pub id: i64,
    pub guild_id: i64,
    pub name: String,
    pub message: Option<Json<Value>>,
    pub menus: Json<Vec<Menu>>,
    pub channel_id: Option<i64>,
    pub message_id: Option<i64>,
    pub gone: bool,
}

const COLS: &str = "id, guild_id, name, message, menus, channel_id, message_id, gone";

pub async fn posts(pool: &PgPool, guild: i64) -> Result<Vec<Post>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM reaction_posts WHERE guild_id = $1 ORDER BY id"
    )))
    .bind(guild)
    .fetch_all(pool)
    .await?)
}

pub async fn post(pool: &PgPool, guild: i64, id: i64) -> Result<Option<Post>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM reaction_posts WHERE id = $1 AND guild_id = $2"
    )))
    .bind(id)
    .bind(guild)
    .fetch_optional(pool)
    .await?)
}

/// The posted post whose message this is. A button id names the menu only; the message says
/// which post, so a copied id cannot reach another server's post.
pub async fn at_message(pool: &PgPool, guild: i64, message: i64) -> Result<Option<Post>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM reaction_posts WHERE guild_id = $1 AND message_id = $2 AND NOT gone"
    )))
    .bind(guild)
    .bind(message)
    .fetch_optional(pool)
    .await?)
}

/// The posted reaction menus of one server, for the catch-up.
pub async fn reaction_posts(pool: &PgPool, guild: i64) -> Result<Vec<Post>> {
    Ok(sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM reaction_posts WHERE guild_id = $1 AND message_id IS NOT NULL AND NOT gone
           AND menus->0->>'style' = 'reaction' ORDER BY id"
    )))
    .bind(guild)
    .fetch_all(pool)
    .await?)
}

/// The servers that have a posted reaction menu.
pub async fn reaction_guilds(pool: &PgPool) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT DISTINCT guild_id FROM reaction_posts WHERE message_id IS NOT NULL AND NOT gone
           AND menus->0->>'style' = 'reaction'",
    )
    .fetch_all(pool)
    .await?)
}

/// The posted messages of a server's reaction menus, for the reaction events.
pub async fn reaction_messages(pool: &PgPool, guild: i64) -> Result<HashSet<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT message_id FROM reaction_posts WHERE guild_id = $1 AND message_id IS NOT NULL AND NOT gone
           AND menus->0->>'style' = 'reaction'",
    )
    .bind(guild)
    .fetch_all(pool)
    .await?
    .into_iter()
    .collect())
}

pub async fn pick(pool: &PgPool, post: i64, guild: i64, user: i64, role: i64) -> Result<()> {
    sqlx::query("INSERT INTO rr_picks (post_id, guild_id, user_id, role_id) VALUES ($1, $2, $3, $4) ON CONFLICT DO NOTHING")
        .bind(post)
        .bind(guild)
        .bind(user)
        .bind(role)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn unpick(pool: &PgPool, post: i64, user: i64, role: i64) -> Result<()> {
    sqlx::query("DELETE FROM rr_picks WHERE post_id = $1 AND user_id = $2 AND role_id = $3")
        .bind(post)
        .bind(user)
        .bind(role)
        .execute(pool)
        .await?;
    Ok(())
}

/// Forgets who picked through reactions on this post: all of it (the post is a new message with no
/// reactions yet) or one role (its emoji changed). The members keep their roles.
pub async fn forget_picks(pool: &PgPool, post: i64, role: Option<i64>) -> Result<()> {
    sqlx::query("DELETE FROM rr_picks WHERE post_id = $1 AND ($2::bigint IS NULL OR role_id = $2)")
        .bind(post)
        .bind(role)
        .execute(pool)
        .await?;
    Ok(())
}

/// The members Brim gave `role` to through reactions on this post.
pub async fn picked(pool: &PgPool, post: i64, role: i64) -> Result<HashSet<i64>> {
    Ok(
        sqlx::query_scalar("SELECT user_id FROM rr_picks WHERE post_id = $1 AND role_id = $2")
            .bind(post)
            .bind(role)
            .fetch_all(pool)
            .await?
            .into_iter()
            .collect(),
    )
}

/// Saves a post (a new one when `id` is none) and returns its id, or why not. Roles that left
/// the post are remembered ([`dropped`]) so the Overview can ask what to do with their holders.
pub async fn save(
    pool: &PgPool,
    guild: i64,
    id: Option<i64>,
    name: &str,
    message: Option<&Value>,
    menus: &[Menu],
) -> Result<Result<i64, String>> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > NAME_MAX {
        return Ok(Err(format!(
            "Give the post a name of 1 to {NAME_MAX} letters."
        )));
    }
    if let Err(e) = check(menus) {
        return Ok(Err(e));
    }
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('reaction_posts:' || $1::text, 0))")
        .bind(guild)
        .execute(&mut *tx)
        .await?;
    let id = match id {
        Some(id) => {
            let old: Option<Json<Vec<Menu>>> = sqlx::query_scalar(
                "SELECT menus FROM reaction_posts WHERE id = $1 AND guild_id = $2 FOR UPDATE",
            )
            .bind(id)
            .bind(guild)
            .fetch_optional(&mut *tx)
            .await?;
            let Some(old) = old else {
                return Ok(Err("This post does not exist anymore.".into()));
            };
            sqlx::query("UPDATE reaction_posts SET name = $3, message = $4, menus = $5 WHERE id = $1 AND guild_id = $2")
                .bind(id)
                .bind(guild)
                .bind(name)
                .bind(message.map(Json))
                .bind(Json(menus))
                .execute(&mut *tx)
                .await?;
            let now: HashSet<Id<RoleMarker>> = menus.iter().flat_map(Menu::roles).collect();
            let gone: Vec<i64> = old
                .0
                .iter()
                .flat_map(Menu::roles)
                .filter(|r| !now.contains(r))
                .map(|r| r.get() as i64)
                .collect();
            note_dropped(&mut tx, guild, &gone).await?;
            id
        }
        None => {
            let n: i64 =
                sqlx::query_scalar("SELECT count(*) FROM reaction_posts WHERE guild_id = $1")
                    .bind(guild)
                    .fetch_one(&mut *tx)
                    .await?;
            if n >= MAX_POSTS {
                return Ok(Err(format!(
                    "This server has {n} posts. The limit is {MAX_POSTS}."
                )));
            }
            sqlx::query_scalar("INSERT INTO reaction_posts (guild_id, name, message, menus) VALUES ($1, $2, $3, $4) RETURNING id")
                .bind(guild)
                .bind(name)
                .bind(message.map(Json))
                .bind(Json(menus))
                .fetch_one(&mut *tx)
                .await?
        }
    };
    // A role that came back on a menu is not "left over" any more.
    let now: Vec<i64> = menus
        .iter()
        .flat_map(Menu::roles)
        .map(|r| r.get() as i64)
        .collect();
    sqlx::query("DELETE FROM rr_dropped_roles WHERE guild_id = $1 AND role_id = ANY($2)")
        .bind(guild)
        .bind(&now)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Ok(id))
}

/// Remembers roles that left every post, so their holders can be asked about.
async fn note_dropped(c: &mut sqlx::PgConnection, guild: i64, roles: &[i64]) -> Result<()> {
    if roles.is_empty() {
        return Ok(());
    }
    // Still on a menu of another post: not dropped.
    let rest: Vec<Json<Vec<Menu>>> =
        sqlx::query_scalar("SELECT menus FROM reaction_posts WHERE guild_id = $1")
            .bind(guild)
            .fetch_all(&mut *c)
            .await?;
    let on: HashSet<i64> = rest
        .iter()
        .flat_map(|m| m.0.iter().flat_map(Menu::roles))
        .map(|r| r.get() as i64)
        .collect();
    let gone: Vec<i64> = roles.iter().copied().filter(|r| !on.contains(r)).collect();
    sqlx::query("INSERT INTO rr_dropped_roles (guild_id, role_id) SELECT $1, r FROM unnest($2::bigint[]) r ON CONFLICT DO NOTHING")
        .bind(guild)
        .bind(&gone)
        .execute(&mut *c)
        .await?;
    Ok(())
}

/// Where the post is now.
pub async fn record_post(
    pool: &PgPool,
    guild: i64,
    id: i64,
    channel: i64,
    message: i64,
) -> Result<()> {
    sqlx::query("UPDATE reaction_posts SET channel_id = $3, message_id = $4, gone = false WHERE id = $1 AND guild_id = $2")
        .bind(id)
        .bind(guild)
        .bind(channel)
        .bind(message)
        .execute(pool)
        .await?;
    Ok(())
}

/// A post that somebody deleted in Discord (a delete event names the message).
pub async fn mark_gone(pool: &PgPool, guild: i64, messages: &[i64]) -> Result<()> {
    sqlx::query(
        "UPDATE reaction_posts SET gone = true WHERE guild_id = $1 AND message_id = ANY($2)",
    )
    .bind(guild)
    .bind(messages)
    .execute(pool)
    .await?;
    Ok(())
}

/// Deletes a post. Its roles are remembered as left over. False: no such post.
pub async fn delete(pool: &PgPool, guild: i64, id: i64) -> Result<bool> {
    let mut tx = pool.begin().await?;
    sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended('reaction_posts:' || $1::text, 0))")
        .bind(guild)
        .execute(&mut *tx)
        .await?;
    let old: Option<Json<Vec<Menu>>> = sqlx::query_scalar(
        "DELETE FROM reaction_posts WHERE id = $1 AND guild_id = $2 RETURNING menus",
    )
    .bind(id)
    .bind(guild)
    .fetch_optional(&mut *tx)
    .await?;
    let Some(old) = old else {
        return Ok(false);
    };
    let gone: Vec<i64> = old
        .0
        .iter()
        .flat_map(Menu::roles)
        .map(|r| r.get() as i64)
        .collect();
    note_dropped(&mut tx, guild, &gone).await?;
    tx.commit().await?;
    Ok(true)
}

/// Every role on a menu of this server.
pub async fn offered(pool: &PgPool, guild: i64) -> Result<HashSet<i64>> {
    let rows: Vec<Json<Vec<Menu>>> =
        sqlx::query_scalar("SELECT menus FROM reaction_posts WHERE guild_id = $1")
            .bind(guild)
            .fetch_all(pool)
            .await?;
    Ok(rows
        .iter()
        .flat_map(|m| m.0.iter().flat_map(Menu::roles))
        .map(|r| r.get() as i64)
        .collect())
}

/// Takes a role off every menu (the Overview Fix, a deleted role) and remembers it as left over.
/// Returns the posts that changed, for the caller to edit in Discord.
pub async fn take_off(pool: &PgPool, guild: i64, role: i64) -> Result<Vec<Post>> {
    let mut changed = vec![];
    for p in posts(pool, guild).await? {
        let mut menus = p.menus.0.clone();
        for m in &mut menus {
            m.items.retain(|i| i.role.get() as i64 != role);
        }
        menus.retain(|m| !m.items.is_empty());
        if menus == p.menus.0 {
            continue;
        }
        sqlx::query("UPDATE reaction_posts SET menus = $3 WHERE id = $1 AND guild_id = $2")
            .bind(p.id)
            .bind(guild)
            .bind(Json(&menus))
            .execute(pool)
            .await?;
        changed.push(Post {
            menus: Json(menus),
            ..p
        });
    }
    let mut c = pool.acquire().await?;
    note_dropped(&mut c, guild, &[role]).await?;
    Ok(changed)
}

pub async fn made(pool: &PgPool, guild: i64) -> Result<Vec<i64>> {
    Ok(
        sqlx::query_scalar(
            "SELECT role_id FROM rr_made_roles WHERE guild_id = $1 ORDER BY role_id",
        )
        .bind(guild)
        .fetch_all(pool)
        .await?,
    )
}

pub async fn note_made(pool: &PgPool, guild: i64, role: i64) -> Result<()> {
    sqlx::query(
        "INSERT INTO rr_made_roles (guild_id, role_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
    )
    .bind(guild)
    .bind(role)
    .execute(pool)
    .await?;
    Ok(())
}

pub async fn forget_made(pool: &PgPool, guild: i64, role: i64) -> Result<()> {
    sqlx::query("DELETE FROM rr_made_roles WHERE guild_id = $1 AND role_id = $2")
        .bind(guild)
        .bind(role)
        .execute(pool)
        .await?;
    Ok(())
}

pub async fn dropped(pool: &PgPool, guild: i64) -> Result<Vec<i64>> {
    Ok(sqlx::query_scalar(
        "SELECT role_id FROM rr_dropped_roles WHERE guild_id = $1 ORDER BY role_id",
    )
    .bind(guild)
    .fetch_all(pool)
    .await?)
}

pub async fn forget_dropped(pool: &PgPool, guild: i64, role: i64) -> Result<()> {
    sqlx::query("DELETE FROM rr_dropped_roles WHERE guild_id = $1 AND role_id = $2")
        .bind(guild)
        .bind(role)
        .execute(pool)
        .await?;
    Ok(())
}

/// A member left: the reaction picks and held roles that name them go.
pub async fn forget_member(pool: &PgPool, guild: i64, user: i64) -> Result<()> {
    for q in [
        "DELETE FROM rr_picks WHERE guild_id = $1 AND user_id = $2",
        "DELETE FROM rr_held_roles WHERE guild_id = $1 AND user_id = $2",
    ] {
        sqlx::query(q).bind(guild).bind(user).execute(pool).await?;
    }
    Ok(())
}

/// The variable `{rr_roles}`: one line for each role of the menus, with its mention, emoji and
/// description.
pub fn roles_text(menus: &[Menu]) -> String {
    let mut lines = vec![];
    for m in menus {
        for i in &m.items {
            let e = brim_logging::emoji::fill(i.emoji.trim());
            let mut l = if e.is_empty() {
                format!("<@&{}>", i.role)
            } else {
                format!("{e} <@&{}>", i.role)
            };
            let d = i.description.trim();
            if !d.is_empty() {
                l.push_str(&format!(" {d}"));
            }
            lines.push(l);
        }
    }
    lines.join("\n")
}

// ---------------------------------------------------------------------------------------------
// The message as Discord gets it

/// The start of a custom id: the button of a menu (the menu's number follows), the drop-down of a
/// menu, and the private list (the post's message id and the menu's number follow).
pub const OPEN_ID: &str = "rr:o:";
pub const DROP_ID: &str = "rr:m:";
pub const LIST_ID: &str = "rr:l:";
/// A button's text when the owner wrote none.
const BUTTON_TEXT: &str = "Pick roles";

/// An emoji as a component takes it.
pub fn emoji_json(s: &str) -> Option<Value> {
    use crate::giveaways::ButtonEmoji;
    Some(match crate::giveaways::button_emoji(s)? {
        ButtonEmoji::Unicode(name) => serde_json::json!({"name": name}),
        ButtonEmoji::Custom { animated, name, id } => {
            serde_json::json!({"id": id.to_string(), "name": name, "animated": animated})
        }
    })
}

fn clip(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

/// The options of a menu's list. A role's label is its name (the dashboard fills it at save).
fn options(menu: &Menu, held: &HashSet<Id<RoleMarker>>) -> Vec<Value> {
    menu.items
        .iter()
        .map(|i| {
            let label = Some(i.label.trim()).filter(|l| !l.is_empty()).unwrap_or("Role");
            let mut o = serde_json::json!({"label": clip(label, MAX_ITEM), "value": i.role.to_string(), "default": held.contains(&i.role)});
            if !i.description.trim().is_empty() {
                o["description"] = clip(i.description.trim(), MAX_ITEM).into();
            }
            if let Some(e) = emoji_json(&i.emoji) {
                o["emoji"] = e;
            }
            o
        })
        .collect()
}

fn select(menu: &Menu, id: String, placeholder: &str, held: &HashSet<Id<RoleMarker>>) -> Value {
    let mut s = serde_json::json!({"type": 3, "custom_id": id, "min_values": 0, "max_values": menu.most().min(menu.items.len().max(1)), "options": options(menu, held)});
    if !placeholder.trim().is_empty() {
        s["placeholder"] = clip(placeholder.trim(), 150).into();
    }
    serde_json::json!({"type": 1, "components": [s]})
}

/// The post: the `rr.post` entry (`look` is its own text, else the server's or the default) with
/// `{rr_roles}` filled, and a row for each button or drop-down menu. A reaction menu has no row:
/// Brim adds its reactions after the post.
pub fn post_message(look: Option<&Value>, menus: &[Menu]) -> Value {
    use serde_json::json;
    let text = roles_text(menus);
    let vars = [("rr_roles", text.as_str())];
    let mut m = brim_logging::botmsg::render("rr.post", look, &vars);
    if m["embeds"].as_array().is_none_or(Vec::is_empty)
        && m["content"].as_str().is_none_or(str::is_empty)
    {
        m = brim_logging::botmsg::render("rr.post", None, &vars);
    }
    let fill = |v: &mut Value| {
        if let Some(t) = v.as_str() {
            *v = json!(brim_logging::emoji::fill(t).trim());
        }
    };
    fill(&mut m["content"]);
    for e in m["embeds"].as_array_mut().into_iter().flatten() {
        for p in ["/title", "/description", "/footer/text"] {
            e.pointer_mut(p).map(fill);
        }
        for f in e["fields"].as_array_mut().into_iter().flatten() {
            fill(&mut f["name"]);
            fill(&mut f["value"]);
        }
    }
    let none = HashSet::new();
    let rows: Vec<Value> = menus
        .iter()
        .enumerate()
        .filter_map(|(n, menu)| match menu.style {
            Style::Button => {
                let label = Some(menu.label.trim()).filter(|l| !l.is_empty()).unwrap_or(BUTTON_TEXT);
                let mut b = json!({"type": 2, "style": 1, "label": clip(label, MAX_LABEL), "custom_id": format!("{OPEN_ID}{n}")});
                if let Some(e) = emoji_json(&menu.emoji) {
                    b["emoji"] = e;
                }
                Some(json!({"type": 1, "components": [b]}))
            }
            Style::Menu => Some(select(menu, format!("{DROP_ID}{n}"), &menu.label, &none)),
            Style::Reaction => None,
        })
        .collect();
    json!({"content": m["content"], "embeds": m["embeds"].clone(), "components": rows, "allowed_mentions": {"parse": []}})
}

/// The private list a button opens: the member's roles of the menu ticked.
pub fn list_row(
    menu: &Menu,
    idx: usize,
    post_message: i64,
    held: &HashSet<Id<RoleMarker>>,
) -> Value {
    select(menu, format!("{LIST_ID}{post_message}:{idx}"), "", held)
}

#[cfg(test)]
mod tests;
