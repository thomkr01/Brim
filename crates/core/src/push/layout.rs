//! Layout Guard's part of a push: the saved layout with a pushed draft on top, the check that it
//! brings no serious problem, and the save as a new version.
use super::{
    access::{live_staff, staff_access_check, staff_plan},
    channels::{desired, normalized, Ctx, Draft, World},
    live::{log_channel_ids, Live},
};
use brim_antinuke::{
    plan,
    security::{checks_named, Check, Named, Severity},
    ChannelImg, Image, RoleImg, Settings,
};
use serde_json::{json, Value};
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};

/// Versions kept per server (plan 2.2).
const KEEP: i32 = 50;

/// The server settings a layout keeps, from Discord's guild JSON.
pub fn settings_of(g: &Value) -> Settings {
    let id = |k: &str| g[k].as_str().and_then(|x| x.parse().ok());
    let n = |k: &str| g[k].as_u64().unwrap_or(0);
    Settings {
        name: g["name"].as_str().unwrap_or_default().into(),
        verification: n("verification_level") as u8,
        notifications: n("default_message_notifications") as u8,
        content_filter: n("explicit_content_filter") as u8,
        afk_channel: id("afk_channel_id"),
        afk_timeout: n("afk_timeout"),
        system_channel: id("system_channel_id"),
        locale: g["preferred_locale"].as_str().unwrap_or_default().into(),
        icon: g["icon"].as_str().map(String::from),
        more: brim_antinuke::more_of(g, brim_antinuke::SETTINGS_MORE),
    }
}

/// The temporary channels among `ids`: ticket channels and the lockdown's `#server-locked`, from
/// Brim's own ticket and lock records (never from a name or a category, so nobody can hide a
/// channel from the guard). `open` are the channels of tickets not closed yet and of locks still
/// held, which are never part of a layout; `all` also holds the channels of closed tickets, so a
/// layout saved with a ticket channel in it does not miss it once it closes. `lock` is the lock
/// part of `open`. One query by the channel ids the page already has, however many are open.
pub async fn temp_channels(
    db: &sqlx::PgPool,
    guild: i64,
    ids: impl Iterator<Item = u64>,
) -> sqlx::Result<Temp> {
    temp(db, guild, Some(ids.map(|i| i as i64).collect())).await
}

/// Every channel Brim made for itself after a layout or a backup (open tickets, held locks, form
/// channels, temporary voice). The same list as [`temp_channels`], for the whole server: a
/// restore keeps these, so the guard and the restore can never disagree.
pub async fn own_channels(db: &sqlx::PgPool, guild: i64) -> sqlx::Result<HashSet<u64>> {
    Ok(temp(db, guild, None).await?.open)
}

/// Every channel Brim made for one case or one person and removes later: ticket channels (open
/// or closed), the lock's `#server-locked`, form channels and temporary voice channels. The one
/// list a layout file leaves out; fixed parts (the ticket category, panels, logs) are not in it.
pub async fn short_lived(db: &sqlx::PgPool, guild: i64) -> sqlx::Result<HashSet<u64>> {
    Ok(temp(db, guild, None).await?.all)
}

/// `ids` None = every channel of the server.
async fn temp(db: &sqlx::PgPool, guild: i64, ids_i: Option<Vec<i64>>) -> sqlx::Result<Temp> {
    let ids = &ids_i;
    let rows: Vec<(i64, bool, bool)> = sqlx::query_as(
        "SELECT channel_id, status <> 'closed', false FROM tickets
         WHERE guild_id = $1 AND channel_id IS NOT NULL AND ($2::bigint[] IS NULL OR channel_id = ANY($2))
         UNION ALL
         SELECT (snapshot->>'locked_channel')::bigint, true, true FROM lock_snapshots
         WHERE guild_id = $1 AND snapshot ? 'locked_channel'
           AND ($2::bigint[] IS NULL OR (snapshot->>'locked_channel')::bigint = ANY($2))",
    )
    .bind(guild)
    .bind(ids)
    .fetch_all(db)
    .await?;
    let ids = |f: fn(&(i64, bool, bool)) -> bool| {
        rows.iter().filter(|r| f(r)).map(|r| r.0 as u64).collect()
    };
    // A channel Brim made for a form: temporary until the form closes.
    let form: HashSet<u64> = sqlx::query_scalar::<_, i64>(
        "SELECT channel_id FROM forms WHERE guild_id = $1 AND channel_made AND channel_id IS NOT NULL
           AND ($2::bigint[] IS NULL OR channel_id = ANY($2))",
    )
    .bind(guild)
    .bind(&ids_i)
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|c| c as u64)
    .collect();
    let mut t = Temp {
        open: ids(|r| r.1),
        all: ids(|_| true),
        lock: ids(|r| r.2),
        form: HashSet::new(),
        voice: HashSet::new(),
    };
    // A temporary voice channel: it goes when its members leave.
    let voice = sqlx::query_scalar::<_, i64>(
        "SELECT channel_id FROM temp_voice_channels WHERE guild_id = $1 AND ($2::bigint[] IS NULL OR channel_id = ANY($2))",
    )
    .bind(guild)
    .bind(&ids_i)
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|c| c as u64)
    .collect::<HashSet<u64>>();
    t.open.extend(&voice);
    t.all.extend(&voice);
    t.voice = voice;
    t.open.extend(&form);
    t.all.extend(&form);
    t.form = form;
    Ok(t)
}

/// See [`temp_channels`].
#[derive(Default)]
pub struct Temp {
    pub open: HashSet<u64>,
    pub all: HashSet<u64>,
    pub lock: HashSet<u64>,
    /// The part of `open` made for a form.
    pub form: HashSet<u64>,
    /// The part of `open` that is a temporary voice channel.
    pub voice: HashSet<u64>,
}

/// `img` without the channels in `ids`.
pub fn without(mut img: Image, ids: &HashSet<u64>) -> Image {
    img.channels.retain(|c| !ids.contains(&c.id));
    img
}

type Row = (
    i32,
    sqlx::types::Json<Image>,
    chrono::DateTime<chrono::Utc>,
    i64,
);

pub async fn newest(db: &PgPool, guild: i64) -> sqlx::Result<Option<Row>> {
    sqlx::query_as(
        "SELECT version, image, created_at, created_by FROM server_layouts
         WHERE guild_id = $1 ORDER BY version DESC LIMIT 1",
    )
    .bind(guild)
    .fetch_optional(db)
    .await
}

/// What [`blocking`] found.
pub struct Problems {
    pub rows: Vec<Check>,
    named: Named,
}

impl Problems {
    /// The titles of the problems that `before` did not have: another one, or one that now names
    /// a role, channel or permission more. One that names less is not new.
    pub fn new_since(&self, before: &Self) -> Vec<&'static str> {
        let had = |id: &str| before.named.get(id).map_or(&[][..], |n| n);
        let more = |id: &str| {
            let now = self.named.get(id).into_iter().flatten();
            now.into_iter().any(|n| !had(id).contains(n))
        };
        self.rows
            .iter()
            .filter(|c| more(&c.id) || !before.rows.iter().any(|b| b.id == c.id))
            .map(|c| c.title)
            .collect()
    }
}

/// The serious problems that stop roles and channels from being saved as the correct layout, read
/// with the live server's settings and staff roles.
#[allow(clippy::too_many_arguments)]
pub async fn blocking(
    db: &PgPool,
    guild: i64,
    config: &Value,
    l: &Live,
    safety: &brim_antinuke::security::GuildSafety,
    bot_pos: i64,
    roles: &[RoleImg],
    channels: &[ChannelImg],
) -> sqlx::Result<Problems> {
    let staff: Vec<u64> = crate::permits::all_staff_roles(db, guild)
        .await?
        .into_iter()
        .map(|r| r as u64)
        .collect();
    let (mut rows, mut named) = checks_named(safety, roles, channels, bot_pos, &l.setup);
    rows.retain(|c| c.severity == Severity::Bad);
    // A staff or log channel members can see is the first thing a guard must not take as correct.
    let (staff, logs) = (live_staff(&staff, roles), log_channel_ids(config));
    if let Some(row) = staff_access_check(channels, &staff, &logs) {
        let shut = staff_plan(channels, &staff, &logs);
        named.insert(row.id.clone(), shut.into_iter().map(|(c, _)| c).collect());
        rows.push(row);
    }
    Ok(Problems { rows, named })
}

/// The live server's safety numbers with the verification level and content filter of `s`.
pub fn safety_with(l: &Live, s: Option<&Settings>) -> brim_antinuke::security::GuildSafety {
    brim_antinuke::security::GuildSafety {
        id: l.safety.id,
        mfa: l.safety.mfa,
        notifications: l.safety.notifications,
        verification: s.map_or(l.safety.verification, |s| s.verification),
        content_filter: s.map_or(l.safety.content_filter, |s| s.content_filter),
    }
}

/// Keeps the newest `KEEP` versions.
pub async fn prune(db: &mut sqlx::PgConnection, guild: i64, version: i32) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM server_layouts WHERE guild_id = $1 AND version <= $2")
        .bind(guild)
        .bind(version - KEEP)
        .execute(db)
        .await
        .map(drop)
}

/// Saves `image` as the next version, only while `expected` is still the newest one: a change
/// made on top of an older version must not hide a newer one. `None` when it was not the newest.
pub async fn record(
    db: &mut sqlx::PgConnection,
    guild: i64,
    image: &Image,
    source: &str,
    user: i64,
    note: &str,
    expected: i32,
) -> sqlx::Result<Option<i32>> {
    let note: String = note.chars().take(200).collect();
    let version: Option<i32> = sqlx::query_scalar(
        "INSERT INTO server_layouts (guild_id, version, image, source, created_by, note)
         SELECT $1, max(version) + 1, $2, $3, $4, $5 FROM server_layouts
         WHERE guild_id = $1 HAVING max(version) = $6
         ON CONFLICT DO NOTHING RETURNING version",
    )
    .bind(guild)
    .bind(sqlx::types::Json(image))
    .bind(source)
    .bind(user)
    .bind(note)
    .bind(expected)
    .fetch_optional(&mut *db)
    .await?;
    if let Some(v) = version {
        prune(db, guild, v).await?;
    }
    Ok(version)
}

/// The saved layout with a pushed draft on top: the layout's own channels (moved onto the live ids
/// `plan` matches them to) take exactly the draft's edits, and the channels the push made take
/// their new ids. Discord's own differences on other channels stay differences: nothing made in
/// Discord is adopted. A live channel the draft edits that the layout lacks (made by a push that
/// stopped halfway, or in Discord) is taken in with its category, since the push was reviewed with
/// it; the caller checks the result with [`blocking`]. `Ok(None)` when the channels do not change,
/// an error when a made channel has no id.
pub fn with_draft(
    saved: &Image,
    live: &Image,
    draft: &Draft,
    ctx: &Ctx,
    made: &HashMap<String, String>,
) -> Result<Option<Image>, &'static str> {
    let map = plan(saved, live, &HashSet::new(), false).id_map;
    let own: HashSet<u64> = saved.channels.iter().map(|c| c.id).collect();
    let m = |id: u64| match own.contains(&id) {
        true => map.get(&id).copied().unwrap_or(id),
        false => id,
    };
    let mut base: Vec<ChannelImg> = saved
        .channels
        .iter()
        .map(|c| ChannelImg {
            id: m(c.id),
            parent: c.parent.map(m),
            ..c.clone()
        })
        .collect();
    let before = normalized(base.clone());
    let mut want: Vec<u64> = draft
        .items
        .iter()
        .flat_map(|(k, it)| {
            [
                Some(k.as_str()),
                it.parent.as_ref().and_then(|p| p.as_deref()),
            ]
        })
        .flatten()
        .filter_map(|k| k.parse().ok())
        .collect();
    while let Some(id) = want.pop() {
        if base.iter().any(|c| c.id == id) {
            continue;
        }
        if let Some(c) = live.channels.iter().find(|c| c.id == id) {
            want.extend(c.parent);
            base.push(c.clone());
        }
    }
    let nodes = desired(&normalized(base), draft, ctx);
    let stand_in: HashMap<u64, u64> = nodes
        .iter()
        .filter(|n| n.new && !n.deleted)
        .map(|n| Some((n.img.id, made.get(&n.id)?.parse().ok()?)))
        .collect::<Option<_>>()
        .ok_or("a channel the push made has no id")?;
    // A deleted channel that was made again (`Item::was`) is the same layout channel: its saved
    // entry goes, and what named it names the new id.
    let remade: HashMap<u64, u64> = draft
        .items
        .iter()
        .filter_map(|(k, it)| Some((m(it.was?), made.get(k).unwrap_or(k).parse().ok()?)))
        .collect();
    let real = |id: u64| stand_in.get(&id).or(remade.get(&id)).copied().unwrap_or(id);
    let roles = roles_with(saved, live, &map, draft, ctx, made)?;
    let gone: HashSet<u64> = saved
        .roles
        .iter()
        .map(|r| map.get(&r.id).copied().unwrap_or(r.id))
        .filter(|id| !roles.iter().any(|r| r.id == *id))
        .collect();
    let mut channels = normalized(
        nodes
            .into_iter()
            .filter(|n| !n.deleted && !remade.contains_key(&n.img.id))
            .map(|n| ChannelImg {
                id: real(n.img.id),
                parent: n.img.parent.map(real),
                ..n.img
            })
            .collect(),
    );
    // Discord drops the overwrites of a deleted role.
    for c in &mut channels {
        c.overwrites
            .retain(|o| !(o.is_role && gone.contains(&o.target)));
    }
    // A channel the draft deletes is no longer the AFK or system messages channel.
    let kept = |id: Option<u64>| {
        id.map(|i| real(m(i)))
            .filter(|i| channels.iter().any(|c| c.id == *i))
    };
    let settings = saved.settings.clone().map(|mut s| {
        s.afk_channel = kept(s.afk_channel);
        s.system_channel = kept(s.system_channel);
        if let Some(d) = &draft.server {
            s = super::roles::want_settings(&s, d);
            if let Some(h) = made.get(super::channels::ICON) {
                s.icon = (!h.is_empty()).then(|| h.clone());
            }
        }
        s
    });
    if channels == before && roles == saved.roles && settings == saved.settings {
        return Ok(None);
    }
    Ok(Some(Image {
        channels,
        roles,
        settings,
        ..saved.clone()
    }))
}

/// The saved roles with the pushed role edits, new roles and order on top. Roles the draft does not
/// name are not taken in from Discord. Without role edits the saved roles stay exactly as they are.
fn roles_with(
    saved: &Image,
    live: &Image,
    map: &HashMap<u64, u64>,
    draft: &Draft,
    ctx: &Ctx,
    made: &HashMap<String, String>,
) -> Result<Vec<RoleImg>, &'static str> {
    if draft.roles.is_empty() && draft.role_order.is_none() {
        return Ok(saved.roles.clone());
    }
    let mut base: Vec<RoleImg> = saved
        .roles
        .iter()
        .map(|r| RoleImg {
            id: map.get(&r.id).copied().unwrap_or(r.id),
            ..r.clone()
        })
        .collect();
    for k in draft.roles.keys() {
        let Ok(id) = k.parse::<u64>() else { continue };
        if !base.iter().any(|r| r.id == id) {
            base.extend(live.roles.iter().find(|r| r.id == id).cloned());
        }
    }
    let rc = super::roles::RoleCtx { ctx, permit: &[] };
    // shortcut: a saved role deleted in Discord since sorts with the roles above Brim, as its
    // live place is unknown; L9's restore puts it back where Discord has room.
    super::roles::desired(&base, draft, &rc)
        .into_iter()
        .filter(|n| !n.deleted)
        .map(|n| {
            let id = match n.new {
                true => made
                    .get(&n.id)
                    .and_then(|i| i.parse().ok())
                    .ok_or("a role the push made has no id")?,
                false => n.img.id,
            };
            Ok(RoleImg { id, ..n.img })
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|mut v| {
            // Top first: renumber without the gaps of deleted roles.
            let n = v.len() as i64;
            for (i, r) in v.iter_mut().enumerate() {
                r.position = if r.id == saved.guild {
                    0
                } else {
                    n - 1 - i as i64
                };
            }
            v
        })
}

/// What a push did to the server layout.
pub enum Recorded {
    /// No layout is saved, or the push changed nothing in it.
    None,
    Saved(i32),
    /// The layout changed while the push ran; the push is not in it.
    Skipped,
    /// The layout with the push has a serious problem, so it is not saved as correct.
    Unsafe(Vec<String>),
    Failed,
}

impl Recorded {
    pub fn reply(&self) -> Value {
        match self {
            Recorded::None => Value::Null,
            Recorded::Saved(v) => json!({"version": v}),
            Recorded::Skipped => json!({"skipped": true}),
            Recorded::Unsafe(t) => json!({"unsafe": t}),
            Recorded::Failed => json!({"failed": true}),
        }
    }

    pub fn log_text(&self) -> String {
        match self {
            Recorded::None => String::new(),
            Recorded::Saved(v) => format!(", saved as server layout v{v}"),
            Recorded::Skipped => {
                ", not saved in the server layout (it changed during the push)".into()
            }
            Recorded::Unsafe(t) => format!(
                ", not saved in the server layout (serious problem: {})",
                t.join("; ")
            ),
            Recorded::Failed => ", the server layout could not be saved".into(),
        }
    }
}

/// The newest layout version, read inside the push lock before the push runs.
pub async fn base(db: &PgPool, guild: i64) -> sqlx::Result<Option<(i32, Image)>> {
    Ok(newest(db, guild)
        .await?
        .map(|(v, sqlx::types::Json(img), ..)| (v, img)))
}

/// What a push read before it ran.
pub struct Push<'a> {
    pub w: &'a World,
    pub l: &'a Live,
    /// [`base`], or `None` without a saved layout.
    pub base: Option<(i32, Image)>,
    /// Draft key -> id of each channel the push made.
    pub made: &'a HashMap<String, String>,
}

/// After a push that finished: saves the layout it read first with the pushed draft on top as a
/// new version, unless another version came in meanwhile or the result has a serious problem.
pub async fn after_push(
    db: &PgPool,
    p: Push<'_>,
    draft: &Draft,
    user: i64,
    note: &str,
) -> Recorded {
    let guild = p.w.ctx.guild as i64;
    let Some((version, saved)) = p.base else {
        return Recorded::None;
    };
    // Ticket and lock channels stay out: the live ones cannot be taken in, and an older layout that
    // holds a ticket channel drops it.
    let saved = match temp_channels(db, guild, saved.channels.iter().map(|c| c.id)).await {
        Ok(t) => without(saved, &t.all),
        Err(e) => {
            tracing::warn!("layout: temporary channel read after a push in {guild} failed: {e}");
            return Recorded::Failed;
        }
    };
    let live = Image {
        guild: p.w.ctx.guild,
        roles: p.w.ctx.roles.clone(),
        channels: p.w.channels.clone(),
        ..Default::default()
    };
    let live = without(live, &p.w.temp.open);
    let image = match with_draft(&saved, &live, draft, &p.w.ctx, p.made) {
        Ok(Some(i)) => i,
        Ok(None) => return Recorded::None,
        Err(e) => {
            tracing::warn!("layout: push in {guild}: {e}");
            return Recorded::Failed;
        }
    };
    // Only a problem the push brings stops it: one the saved layout already has (anti-nuke off,
    // no quarantine role) is the Overview's, and must not keep every push out of the layout.
    let c = &p.w.config;
    let (sa, sb) = (
        safety_with(p.l, image.settings.as_ref()),
        safety_with(p.l, saved.settings.as_ref()),
    );
    // Made roles renumber the list: Brim's top is read from the image it is checked with.
    let mine = &p.w.ctx.setup.bot_roles;
    let (ba, bb) = (
        super::roles::bot_top(&image.roles, mine, p.l.bot_pos),
        super::roles::bot_top(&saved.roles, mine, p.l.bot_pos),
    );
    let after = blocking(db, guild, c, p.l, &sa, ba, &image.roles, &image.channels).await;
    let before = blocking(db, guild, c, p.l, &sb, bb, &saved.roles, &saved.channels).await;
    let (after, before) = match (after, before) {
        (Ok(a), Ok(b)) => (a, b),
        (Err(e), _) | (_, Err(e)) => {
            tracing::warn!("layout: check after a push in {guild} failed: {e:?}");
            return Recorded::Failed;
        }
    };
    let new = after.new_since(&before);
    if !new.is_empty() {
        return Recorded::Unsafe(new.into_iter().map(String::from).collect());
    }
    let mut c = match db.acquire().await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("layout: save after a push in {guild} failed: {e}");
            return Recorded::Failed;
        }
    };
    match record(&mut c, guild, &image, "dashboard push", user, note, version).await {
        Ok(Some(v)) => Recorded::Saved(v),
        Ok(None) => Recorded::Skipped,
        Err(e) => {
            tracing::warn!("layout: save after a push in {guild} failed: {e}");
            Recorded::Failed
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::push::channels::Item;
    use brim_antinuke::security::{GuildSafety, Setup};

    /// A problem that names one thing more is new, one that names less is not, and a new name of a
    /// role is not.
    #[test]
    fn a_problem_is_new_only_when_it_names_something_more() {
        let problems = |ids: &[u64]| Problems {
            rows: vec![Check {
                id: "role_5".into(),
                severity: Severity::Bad,
                title: "Role holds dangerous permissions",
                detail: format!("{ids:?}"),
                fix: None,
                steps: vec![],
            }],
            named: Named::from([("role_5".to_string(), ids.to_vec())]),
        };
        let none = Problems {
            rows: vec![],
            named: Named::new(),
        };
        let (two, one) = (problems(&[2, 4]), problems(&[4]));
        assert_eq!(two.new_since(&one), ["Role holds dangerous permissions"]);
        assert_eq!(one.new_since(&none).len(), 1);
        for before in [&one, &two] {
            assert!(one.new_since(before).is_empty());
        }
    }

    /// The saved layout already has a channel that staff cannot use. A push that adds one more
    /// brings a problem, though the check has the same id.
    #[tokio::test]
    async fn a_push_that_shuts_staff_out_of_one_more_channel_is_not_saved() {
        let Ok(url) = crate::db::test_url() else {
            return;
        };
        let db = crate::db::connect(&url).await.unwrap();
        let guild = 7_200_000_000 + std::process::id() as i64;
        let (g, staff) = (guild as u64, 50);
        let clean = |q: &'static str| sqlx::query(q).bind(guild).execute(&db);
        let tables = [
            "DELETE FROM server_layouts WHERE guild_id = $1",
            "DELETE FROM level_roles WHERE guild_id = $1",
        ];
        for q in tables {
            clean(q).await.unwrap();
        }
        clean("INSERT INTO level_roles (guild_id, level, role_id) VALUES ($1, 'staff', 50)")
            .await
            .unwrap();
        let role = |id| RoleImg {
            more: Default::default(),
            id,
            name: format!("r{id}"),
            color: 0,
            permissions: 0,
            position: 1,
            hoist: false,
            mentionable: false,
            managed: false,
            bot: false,
        };
        let logs = ChannelImg {
            more: Default::default(),
            id: 100,
            name: "Logs".into(),
            kind: 4,
            parent: None,
            position: 0,
            topic: None,
            nsfw: false,
            overwrites: vec![],
        };
        let saved = Image {
            guild: g,
            roles: vec![role(g), role(staff)],
            channels: vec![logs],
            ..Default::default()
        };
        sqlx::query("INSERT INTO server_layouts (guild_id, version, image, source, created_by) VALUES ($1, 1, $2, 'test', 1)")
            .bind(guild)
            .bind(sqlx::types::Json(&saved))
            .execute(&db)
            .await
            .unwrap();
        let setup = Setup {
            quarantine_role: None,
            log_fallback: true,
            unwhitelisted_staff: vec![],
            bot_roles: vec![],
            mod_log: true,
            modules: vec![],
            main_roles: vec![],
            mod_roles: vec![],
            trusted: vec![],
            log_channels: vec![],
            bot: 7,
            verification_channel: None,
            quarantine_channel: None,
            enforce_quarantine: true,
            verification_roles: vec![],
            staff_roles: vec![],
        };
        let ctx = Ctx {
            guild: g,
            bot: 7,
            staff: vec![staff],
            levels: vec![],
            staff_role: None,
            admins: vec![],
            owners: vec![],
            locked: false,
            roles: saved.roles.clone(),
            setup: setup.clone(),
            bot_pos: 10,
        };
        let w = World {
            config: json!({}),
            ctx,
            channels: saved.channels.clone(),
            permit: vec![],
            settings: Default::default(),
            raw: (json!([]), json!([])),
            temp: Default::default(),
        };
        let l = Live {
            safety: GuildSafety {
                id: g,
                mfa: 1,
                notifications: 1,
                verification: 2,
                content_filter: 2,
            },
            setup,
            bot_pos: 10,
            image: saved.clone(),
            roles: json!([]),
            channels: json!([]),
            guild: json!({}),
        };
        let mut draft = Draft::default();
        let new = Item {
            kind: Some(0),
            name: Some("more-logs".into()),
            parent: Some(Some("100".into())),
            ..Default::default()
        };
        draft.items.insert("new-0".into(), new);
        let made = HashMap::from([("new-0".to_string(), "101".to_string())]);
        let p = Push {
            w: &w,
            l: &l,
            base: Some((1, saved)),
            made: &made,
        };
        let got = after_push(&db, p, &draft, 1, "test").await;
        for q in tables {
            clean(q).await.unwrap();
        }
        assert!(matches!(got, Recorded::Unsafe(_)));
    }
}
