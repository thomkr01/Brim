//! Server images and sync-style restore planning (spec 4.3). Pure: `plan` compares an image with
//! the live server and returns what to create, update and delete. The bot executes the plan.
//! Matching uses stable ids first, then name+kind(+parent) (spec 4.3).

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoleImg {
    pub id: u64,
    pub name: String,
    pub color: u32,
    pub permissions: u64,
    pub position: i64,
    pub hoist: bool,
    pub mentionable: bool,
    /// Bot/integration roles can't be created or deleted by us, so plans ignore them.
    pub managed: bool,
    /// A bot's own role (Discord's `tags.bot_id`): the one kind of managed role that keeps its
    /// access to open channels. A booster or integration role is managed but not a bot role.
    #[serde(default)]
    pub bot: bool,
    /// [`ROLE_MORE`] parts.
    #[serde(default, skip_serializing_if = "More::is_empty")]
    pub more: More,
}

/// Parts of a role or channel saved as Discord names and sends them. A part that is missing (a
/// backup from before it was saved, or one the object does not have) is left alone on a load.
pub type More = std::collections::BTreeMap<String, serde_json::Value>;

/// A role's emoji and its gradient colours. A plain colour is `color`.
pub const ROLE_MORE: &[&str] = &["unicode_emoji", "colors"];

/// Voice, slowmode, forum and thread settings of a channel.
pub const CHANNEL_MORE: &[&str] = &[
    "bitrate",
    "user_limit",
    "rate_limit_per_user",
    "default_auto_archive_duration",
    "default_thread_rate_limit_per_user",
    "default_sort_order",
    "default_forum_layout",
    "available_tags",
    "default_reaction_emoji",
    "rtc_region",
    "video_quality_mode",
    "flags",
];

/// The channel flags a bot may set: "require a tag" (forum and media) and "hide media download
/// options" (media). Discord sends other flags too (pinned, hidden from the bot), which are never
/// saved or sent.
pub const CHANNEL_FLAGS: u64 = 1 << 4 | 1 << 15;

/// Server settings saved as Discord names and sends them, next to the fixed [`Settings`] fields.
pub const SETTINGS_MORE: &[&str] = &[
    "description",
    "system_channel_flags",
    "premium_progress_bar_enabled",
    "rules_channel_id",
    "public_updates_channel_id",
    "safety_alerts_channel_id",
];

/// The [`SETTINGS_MORE`] parts that hold a channel id, mapped like the AFK channel.
pub const SETTINGS_CHANNELS: &[&str] = &[
    "rules_channel_id",
    "public_updates_channel_id",
    "safety_alerts_channel_id",
];

/// The `keys` of a role or channel as Discord sends it. Colours count only as a gradient.
pub fn more_of(obj: &serde_json::Value, keys: &[&str]) -> More {
    keys.iter()
        .filter_map(|k| {
            let v = obj.get(*k).filter(|v| !v.is_null())?;
            if *k == "colors" && v.get("secondary_color").is_none_or(|c| c.is_null()) {
                return None;
            }
            // Flags are kept only where a bot can set one: forum (15) and media (16) channels.
            if *k == "flags" {
                let kind = obj.get("type").and_then(|t| t.as_u64());
                let flags = v.as_u64().filter(|_| matches!(kind, Some(15 | 16)))?;
                return Some((k.to_string(), (flags & CHANNEL_FLAGS).into()));
            }
            Some((k.to_string(), no_nulls(v)))
        })
        .collect()
}

/// `v` without null fields, so Discord's JSON and the bot's model read the same way.
fn no_nulls(v: &serde_json::Value) -> serde_json::Value {
    use serde_json::Value;
    match v {
        Value::Object(o) => o
            .iter()
            .filter(|(_, x)| !x.is_null())
            .map(|(k, x)| (k.clone(), no_nulls(x)))
            .collect::<serde_json::Map<_, _>>()
            .into(),
        Value::Array(a) => a.iter().map(no_nulls).collect(),
        _ => v.clone(),
    }
}

/// Tags without their ids: a remade channel's tags get new ids. A part that is null is the same
/// as a part that is not there (Discord sends one, a saved image may keep the other).
fn tags_only(v: &serde_json::Value) -> serde_json::Value {
    match v.as_array() {
        Some(tags) => tags
            .iter()
            .map(|t| {
                let mut t = t.clone();
                if let Some(o) = t.as_object_mut() {
                    o.remove("id");
                    o.retain(|_, v| !v.is_null());
                }
                t
            })
            .collect(),
        None => v.clone(),
    }
}

/// `more` with the channel ids in [`SETTINGS_CHANNELS`] mapped through `id_map` (Discord sends
/// ids as strings). An id with no entry stays as it is.
pub fn map_more_ids(more: &More, id_map: &HashMap<u64, u64>) -> More {
    let mut out = more.clone();
    for k in SETTINGS_CHANNELS {
        let Some(v) = out.get_mut(*k) else { continue };
        let id = v.as_str().and_then(|s| s.parse::<u64>().ok());
        if let Some(new) = id.and_then(|i| id_map.get(&i)) {
            *v = new.to_string().into();
        }
    }
    out
}

/// The body that sets the saved server parts ([`SETTINGS_MORE`]) that differ from `live`, with
/// channel ids mapped. Only differing parts are sent: a Community channel sent to a server
/// without Community is refused, and an unchanged one must not fail the step.
pub fn settings_more_body(
    saved: &More,
    live: &More,
    id_map: &HashMap<u64, u64>,
) -> serde_json::Value {
    map_more_ids(saved, id_map)
        .into_iter()
        .filter(|(k, v)| SETTINGS_MORE.contains(&k.as_str()) && live.get(k) != Some(v))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// A saved part differs from the live one.
pub fn more_differs(saved: &More, live: &More) -> bool {
    saved.iter().any(|(k, v)| match (k.as_str(), live.get(k)) {
        ("available_tags", Some(l)) => tags_only(v) != tags_only(l),
        (_, l) => l.unwrap_or(&serde_json::Value::Null) != v,
    })
}

/// The body that sets the saved parts named in `keys` ([`ROLE_MORE`] or [`CHANNEL_MORE`]): any
/// other key in a stored image is never sent. A tag keeps its id only when the live channel still
/// has it, so its posts keep the tag; other tags are made new.
pub fn more_body(saved: &More, live: Option<&More>, keys: &[&str]) -> serde_json::Value {
    let live_ids: Vec<&serde_json::Value> = live
        .and_then(|l| l.get("available_tags"))
        .and_then(|t| t.as_array())
        .map(|t| t.iter().filter_map(|t| t.get("id")).collect())
        .unwrap_or_default();
    let mut body = serde_json::Map::new();
    for (k, v) in saved.iter().filter(|(k, _)| keys.contains(&k.as_str())) {
        let v = match (k.as_str(), v.as_array()) {
            ("available_tags", Some(tags)) => tags
                .iter()
                .map(|t| match t.get("id") {
                    Some(id) if live_ids.contains(&id) => t.clone(),
                    _ => tags_only(&serde_json::Value::Array(vec![t.clone()]))[0].clone(),
                })
                .collect(),
            _ => v.clone(),
        };
        body.insert(k.clone(), v);
    }
    serde_json::Value::Object(body)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OverwriteImg {
    pub target: u64,
    pub is_role: bool,
    pub allow: u64,
    pub deny: u64,
}

/// `kind` is Discord's channel type number; 4 is a category.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChannelImg {
    pub id: u64,
    pub name: String,
    pub kind: u8,
    pub parent: Option<u64>,
    pub position: i64,
    pub topic: Option<String>,
    pub nsfw: bool,
    pub overwrites: Vec<OverwriteImg>,
    /// [`CHANNEL_MORE`] parts.
    #[serde(default, skip_serializing_if = "More::is_empty")]
    pub more: More,
}

pub const CATEGORY: u8 = 4;

/// Server-level settings a nuker can change. Channel ids are image ids, mapped on restore.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    pub name: String,
    pub verification: u8,
    pub notifications: u8,
    pub content_filter: u8,
    pub afk_channel: Option<u64>,
    pub afk_timeout: u64,
    pub system_channel: Option<u64>,
    pub locale: String,
    /// Icon hash; Brim keeps a copy (`guild_icons`). `None`: no icon, or a backup made before.
    #[serde(default)]
    pub icon: Option<String>,
    /// [`SETTINGS_MORE`] parts.
    #[serde(default, skip_serializing_if = "More::is_empty")]
    pub more: More,
}

/// A webhook as it existed when the image was taken.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebhookImg {
    pub id: u64,
    pub name: String,
    pub channel: u64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    pub guild: u64,
    pub name: String,
    pub roles: Vec<RoleImg>,
    pub channels: Vec<ChannelImg>,
    /// `None` in backups made before settings were captured and in dashboard previews.
    #[serde(default)]
    pub settings: Option<Settings>,
    /// `None` in backups made before webhooks were captured: restores must not delete any then.
    #[serde(default)]
    pub webhooks: Option<Vec<WebhookImg>>,
}

/// A planned change. Ids on `Update`/`Delete` are live ids; `Create` carries the image object.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change<T> {
    Create(T),
    Update { live: u64, to: T },
    Delete(u64),
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub roles: Vec<Change<RoleImg>>,
    /// Categories first, so children can resolve their parent through the id map.
    pub channels: Vec<Change<ChannelImg>>,
    /// Server settings to restore, still with image channel ids.
    pub settings: Option<Settings>,
    /// Image id -> live id for objects that already exist. The bot adds created objects as it goes.
    pub id_map: HashMap<u64, u64>,
}

/// One line per change for the diff preview: `+` create, `~` update, `-` delete. Deletes are
/// named from the live server.
pub fn describe(plan: &Plan, live: &Image) -> Vec<String> {
    let mut out = vec![];
    for c in &plan.roles {
        out.push(match c {
            Change::Create(r) => format!("+ role {}", r.name),
            Change::Update { to, .. } => format!("~ role {}", to.name),
            Change::Delete(id) => {
                let name = live.roles.iter().find(|r| r.id == *id).map(|r| &r.name);
                format!("- role {}", name.map_or(id.to_string(), Clone::clone))
            }
        });
    }
    for c in &plan.channels {
        out.push(match c {
            Change::Create(c) => format!("+ channel {}", c.name),
            Change::Update { to, .. } => format!("~ channel {}", to.name),
            Change::Delete(id) => {
                let name = live.channels.iter().find(|c| c.id == *id).map(|c| &c.name);
                format!("- channel {}", name.map_or(id.to_string(), Clone::clone))
            }
        });
    }
    if plan.settings.is_some() {
        out.push("~ server settings".into());
    }
    out
}

/// Rewrites role overwrite targets from image ids to live ids; unmapped roles are dropped.
/// Member overwrites stay as they are, since a user id does not change; the bot drops a
/// quarantined member's and strips dangerous allows before it writes them (`guard_members`).
pub fn map_overwrites(ows: &[OverwriteImg], id_map: &HashMap<u64, u64>) -> Vec<OverwriteImg> {
    ows.iter()
        .filter_map(|o| {
            if !o.is_role {
                return Some(o.clone());
            }
            id_map.get(&o.target).map(|t| OverwriteImg {
                target: *t,
                ..o.clone()
            })
        })
        .collect()
}

/// `channel`'s live overwrites for the managed roles that the image does not list. A layout file
/// lists none, and a backup cannot list a bot that came after it: a load keeps what they have.
pub fn unlisted_managed<'a>(
    image: &'a Image,
    live: &'a Image,
    channel: &'a ChannelImg,
) -> impl Iterator<Item = OverwriteImg> + 'a {
    channel
        .overwrites
        .iter()
        .filter(move |o| {
            o.is_role
                && live.roles.iter().any(|r| r.id == o.target && r.managed)
                && !image.roles.iter().any(|r| r.id == o.target)
        })
        .cloned()
}

/// Role fields that matter for "needs an update"; position is restored separately in one call.
fn role_same(a: &RoleImg, b: &RoleImg) -> bool {
    (&a.name, a.color, a.permissions, a.hoist, a.mentionable)
        == (&b.name, b.color, b.permissions, b.hoist, b.mentionable)
}

pub fn same_overwrites(a: &[OverwriteImg], b: &[OverwriteImg]) -> bool {
    let key = |o: &OverwriteImg| (o.target, o.is_role, o.allow, o.deny);
    let (mut x, mut y): (Vec<_>, Vec<_>) =
        (a.iter().map(key).collect(), b.iter().map(key).collect());
    x.sort_unstable();
    y.sort_unstable();
    x == y
}

/// `keep` holds live ids that must never be deleted (the quarantine role, log channels).
/// `respect_lock` leaves permissions of existing roles and overwrites of existing channels alone
/// (panic mode must not undo its own lock); created objects always get theirs.
pub fn plan(image: &Image, live: &Image, keep: &HashSet<u64>, respect_lock: bool) -> Plan {
    let mut p = Plan::default();
    // @everyone shares the guild id; it always exists, so it only maps.
    p.id_map.insert(image.guild, live.guild);
    let mut used = HashSet::new();
    // Live objects an image object matches by id are never taken by another one's name: two
    // same-named roles or channels, one deleted, must not both map to the survivor.
    let role_hits: HashSet<u64> = image.roles.iter().map(|r| r.id).collect();
    let chan_hits: HashSet<u64> = image.channels.iter().map(|c| c.id).collect();

    for r in image
        .roles
        .iter()
        .filter(|r| !r.managed && r.id != image.guild)
    {
        let hit = live.roles.iter().find(|l| l.id == r.id).or_else(|| {
            live.roles
                .iter()
                .find(|l| l.name == r.name && !used.contains(&l.id) && !role_hits.contains(&l.id))
        });
        match hit.filter(|l| !l.managed) {
            Some(l) => {
                used.insert(l.id);
                p.id_map.insert(r.id, l.id);
                let mut to = r.clone();
                if respect_lock {
                    to.permissions = l.permissions;
                }
                if !role_same(l, &to) || more_differs(&to.more, &l.more) {
                    p.roles.push(Change::Update { live: l.id, to });
                }
            }
            None => p.roles.push(Change::Create(r.clone())),
        }
    }
    for l in &live.roles {
        if !l.managed && l.id != live.guild && !used.contains(&l.id) && !keep.contains(&l.id) {
            p.roles.push(Change::Delete(l.id));
        }
    }

    // A managed role is never made or changed, but its channel overwrites are written.
    for r in image.roles.iter().filter(|r| r.managed) {
        if live.roles.iter().any(|l| l.id == r.id) {
            p.id_map.insert(r.id, r.id);
        }
    }

    let mut chans: Vec<&ChannelImg> = image.channels.iter().collect();
    chans.sort_by_key(|c| c.kind != CATEGORY);
    for c in chans {
        let parent = c.parent.and_then(|id| p.id_map.get(&id)).copied();
        let hit = live.channels.iter().find(|l| l.id == c.id).or_else(|| {
            live.channels.iter().find(|l| {
                l.name == c.name
                    && l.kind == c.kind
                    && l.parent == parent
                    && !used.contains(&l.id)
                    && !chan_hits.contains(&l.id)
            })
        });
        match hit {
            Some(l) => {
                used.insert(l.id);
                p.id_map.insert(c.id, l.id);
                let parent_ok = match c.parent {
                    None => l.parent.is_none(),
                    Some(_) => parent.is_some() && parent == l.parent,
                };
                let mut ows = map_overwrites(&c.overwrites, &p.id_map);
                let all_mapped = ows.len() == c.overwrites.len();
                ows.extend(unlisted_managed(image, live, l));
                let ows_ok = respect_lock || (all_mapped && same_overwrites(&ows, &l.overwrites));
                if (&c.name, &c.topic, c.nsfw) != (&l.name, &l.topic, l.nsfw)
                    || !parent_ok
                    || !ows_ok
                    || more_differs(&c.more, &l.more)
                {
                    // `to` keeps image ids for parent and overwrites; the bot maps them when it runs.
                    let mut to = c.clone();
                    to.id = l.id;
                    if respect_lock {
                        to.overwrites = vec![];
                    }
                    p.channels.push(Change::Update { live: l.id, to });
                }
            }
            None => p.channels.push(Change::Create(c.clone())),
        }
    }
    for l in &live.channels {
        if !used.contains(&l.id) && !keep.contains(&l.id) {
            p.channels.push(Change::Delete(l.id));
        }
    }
    // Channel ids compare after mapping, so a recreated AFK channel doesn't look changed.
    let map = |id: &Option<u64>| id.map(|i| p.id_map.get(&i).copied().unwrap_or(i));
    p.settings = image.settings.clone().filter(|want| {
        live.settings.as_ref().is_some_and(|now| {
            let mut want = want.clone();
            want.afk_channel = map(&want.afk_channel);
            want.system_channel = map(&want.system_channel);
            // A backup without an icon never removes the live one.
            if want.icon.is_none() {
                want.icon.clone_from(&now.icon);
            }
            // Parts an older backup did not save are left alone, as for roles and channels.
            let more = map_more_ids(&want.more, &p.id_map);
            if !more_differs(&more, &now.more) {
                want.more.clone_from(&now.more);
            }
            &want != now
        })
    });
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_channel_parts_are_loaded_and_missing_ones_left_alone() {
        use serde_json::json;
        let discord = json!({"id": "9", "bitrate": 96000, "user_limit": 5, "topic": "x",
            "rate_limit_per_user": null,
            "available_tags": [{"id": "1", "name": "bug", "moderated": false}, {"id": "2", "name": "idea"}]});
        let saved = more_of(&discord, CHANNEL_MORE);
        assert_eq!(
            saved.keys().collect::<Vec<_>>(),
            ["available_tags", "bitrate", "user_limit"]
        );
        // A live channel that lost a tag and its bitrate differs; one that equals it does not.
        let mut live = saved.clone();
        assert!(!more_differs(&saved, &live));
        live.insert("bitrate".into(), json!(64000));
        assert!(more_differs(&saved, &live));
        // An older backup saved nothing: nothing differs, nothing is sent.
        assert!(!more_differs(&More::new(), &live));
        // Tag 1 still exists live and keeps its id; tag 2 is gone and is made new.
        let live = more_of(
            &json!({"available_tags": [{"id": "1", "name": "bug"}]}),
            CHANNEL_MORE,
        );
        let body = more_body(&saved, Some(&live), CHANNEL_MORE);
        assert_eq!(
            body["available_tags"],
            json!([{"id": "1", "name": "bug", "moderated": false}, {"name": "idea"}])
        );
        assert_eq!(body["bitrate"], 96000);
        // A remade channel: every tag is new.
        assert!(more_body(&saved, None, CHANNEL_MORE)["available_tags"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t.get("id").is_none()));
        // Same tags under new ids are the same tags.
        let renumbered = more_of(
            &json!({"bitrate": 96000, "user_limit": 5,
            "available_tags": [{"id": "7", "name": "bug", "moderated": false}, {"id": "8", "name": "idea"}]}),
            CHANNEL_MORE,
        );
        assert!(!more_differs(&saved, &renumbered));
        // A null part is the same as no part, in a tag and in the channel.
        let with_nulls: More = [
            ("bitrate".to_string(), json!(96000)),
            ("user_limit".to_string(), json!(5)),
            (
                "default_reaction_emoji".to_string(),
                serde_json::Value::Null,
            ),
            (
                "available_tags".to_string(),
                json!([{"name": "bug", "moderated": false, "emoji_id": null}, {"name": "idea"}]),
            ),
        ]
        .into_iter()
        .collect();
        assert!(!more_differs(&with_nulls, &renumbered));
    }

    #[test]
    fn only_allowed_parts_are_sent_and_nulls_are_dropped() {
        use serde_json::json;
        let mut forged = More::new();
        forged.insert("permissions".into(), json!("8"));
        forged.insert("bitrate".into(), json!(64000));
        assert_eq!(
            more_body(&forged, None, CHANNEL_MORE),
            json!({"bitrate": 64000})
        );
        let a = more_of(
            &json!({"available_tags": [{"id": "1", "name": "x", "emoji_id": null}]}),
            CHANNEL_MORE,
        );
        let b = more_of(
            &json!({"available_tags": [{"id": "1", "name": "x"}]}),
            CHANNEL_MORE,
        );
        assert_eq!(a, b);
    }

    #[test]
    fn a_role_gradient_is_saved_but_a_plain_colour_is_not() {
        use serde_json::json;
        let plain =
            json!({"colors": {"primary_color": 5, "secondary_color": null}, "unicode_emoji": "🔥"});
        assert_eq!(
            more_of(&plain, ROLE_MORE).keys().collect::<Vec<_>>(),
            ["unicode_emoji"]
        );
        let gradient = json!({"colors": {"primary_color": 5, "secondary_color": 6}});
        assert!(more_of(&gradient, ROLE_MORE).contains_key("colors"));
    }

    #[test]
    fn a_changed_saved_part_plans_an_update() {
        let mut img = chan(20, "voice", 2, None);
        img.more.insert("bitrate".into(), serde_json::json!(96000));
        let mut now = img.clone();
        now.more.insert("bitrate".into(), serde_json::json!(8000));
        let image = Image {
            guild: 1,
            channels: vec![img],
            ..Default::default()
        };
        let live = Image {
            guild: 1,
            channels: vec![now],
            ..Default::default()
        };
        let p = plan(&image, &live, &HashSet::new(), false);
        assert!(matches!(p.channels[..], [Change::Update { live: 20, .. }]));
    }

    fn role(id: u64, name: &str) -> RoleImg {
        RoleImg {
            more: Default::default(),
            id,
            name: name.into(),
            color: 0,
            permissions: 0,
            position: 1,
            hoist: false,
            mentionable: false,
            managed: false,
            bot: false,
        }
    }
    fn chan(id: u64, name: &str, kind: u8, parent: Option<u64>) -> ChannelImg {
        ChannelImg {
            more: Default::default(),
            id,
            name: name.into(),
            kind,
            parent,
            position: 0,
            topic: None,
            nsfw: false,
            overwrites: vec![],
        }
    }
    fn is_empty(p: &Plan) -> bool {
        p.roles.is_empty() && p.channels.is_empty()
    }
    fn img(roles: Vec<RoleImg>, channels: Vec<ChannelImg>) -> Image {
        Image {
            guild: 1,
            name: "g".into(),
            roles,
            channels,
            ..Default::default()
        }
    }

    #[test]
    fn a_deleted_twin_is_recreated_not_merged_into_the_survivor() {
        let i = img(
            vec![role(10, "Mod"), role(11, "Mod")],
            vec![chan(20, "ticket", 0, None), chan(21, "ticket", 0, None)],
        );
        let live = img(vec![role(11, "Mod")], vec![chan(21, "ticket", 0, None)]);
        let p = plan(&i, &live, &HashSet::new(), false);
        assert!(matches!(p.roles[..], [Change::Create(ref r)] if r.id == 10));
        assert!(matches!(p.channels[..], [Change::Create(ref c)] if c.id == 20));
    }

    #[test]
    fn identical_server_is_an_empty_plan() {
        let i = img(vec![role(10, "Mod")], vec![chan(20, "general", 0, None)]);
        assert!(is_empty(&plan(&i, &i, &HashSet::new(), false)));
    }

    #[test]
    fn nuke_is_reversed_roles_and_channels() {
        let image = img(
            vec![role(10, "Mod"), role(11, "Member")],
            vec![
                chan(20, "cat", CATEGORY, None),
                chan(21, "general", 0, Some(20)),
            ],
        );
        // Mod role deleted, "cat" category deleted, attacker added a role and a channel.
        let live = img(
            vec![role(11, "Member"), role(99, "evil")],
            vec![chan(21, "general", 0, None), chan(98, "spam", 0, None)],
        );
        let p = plan(&image, &live, &HashSet::new(), false);
        assert_eq!(
            p.roles,
            vec![Change::Create(role(10, "Mod")), Change::Delete(99)]
        );
        assert_eq!(
            p.channels,
            vec![
                Change::Create(chan(20, "cat", CATEGORY, None)),
                Change::Update {
                    live: 21,
                    to: chan(21, "general", 0, Some(20))
                },
                Change::Delete(98),
            ]
        );
    }

    #[test]
    fn recreated_objects_match_by_name_and_get_updated() {
        let mut changed = role(55, "Mod");
        changed.permissions = 8;
        let p = plan(
            &img(vec![role(10, "Mod")], vec![]),
            &img(vec![changed], vec![]),
            &HashSet::new(),
            false,
        );
        assert_eq!(
            p.roles,
            vec![Change::Update {
                live: 55,
                to: role(10, "Mod")
            }]
        );
        assert_eq!(p.id_map[&10], 55);
    }

    #[test]
    fn managed_and_kept_objects_survive() {
        let mut bot = role(30, "Bot");
        bot.managed = true;
        let live = img(
            vec![bot, role(31, "Quarantine")],
            vec![chan(40, "logs", 0, None)],
        );
        let keep = HashSet::from([31, 40]);
        assert!(is_empty(&plan(&img(vec![], vec![]), &live, &keep, false)));
    }

    #[test]
    fn a_load_keeps_the_access_of_managed_roles() {
        let ow = |target| OverwriteImg {
            target,
            is_role: true,
            allow: 1024,
            deny: 0,
        };
        let mut bot = role(30, "Bot");
        bot.managed = true;
        let mut ch = chan(20, "general", 0, None);
        ch.overwrites = vec![ow(30)];
        let live = img(vec![bot.clone()], vec![ch.clone()]);
        // A backup lists the managed role and its overwrite.
        let p = plan(&live, &live, &HashSet::new(), false);
        assert!(is_empty(&p), "{p:?}");
        assert_eq!(map_overwrites(&ch.overwrites, &p.id_map), [ow(30)]);
        // A layout file lists neither.
        let mut file = img(vec![], vec![chan(20, "general", 0, None)]);
        assert!(is_empty(&plan(&file, &live, &HashSet::new(), false)));
        file.channels[0].topic = Some("new".into());
        assert_eq!(plan(&file, &live, &HashSet::new(), false).channels.len(), 1);
    }

    #[test]
    fn overwrites_sync_flag_and_mapping() {
        let ow = |t| OverwriteImg {
            target: t,
            is_role: true,
            allow: 0,
            deny: 1024,
        };
        let mut want = chan(20, "general", 0, None);
        want.overwrites = vec![ow(10)];
        let mut now = chan(20, "general", 0, None);
        now.overwrites = vec![ow(1)]; // locked: @everyone denied
        let (image, live) = (
            img(vec![role(10, "Mod")], vec![want]),
            img(vec![role(10, "Mod")], vec![now]),
        );
        assert_eq!(plan(&image, &live, &HashSet::new(), true).channels, vec![]);
        assert_eq!(
            plan(&image, &live, &HashSet::new(), false).channels.len(),
            1
        );
        assert_eq!(
            map_overwrites(&[ow(10), ow(77)], &HashMap::from([(10, 500)])),
            vec![ow(500)]
        );
        let member = OverwriteImg {
            is_role: false,
            ..ow(77)
        };
        assert_eq!(
            map_overwrites(&[ow(10), member.clone()], &HashMap::from([(10, 500)])),
            vec![ow(500), member]
        );
    }

    #[test]
    fn respect_lock_keeps_live_role_permissions() {
        let mut locked = role(10, "Mod");
        locked.permissions = 0;
        let mut want = role(10, "Mod");
        want.permissions = 8;
        let (image, live) = (img(vec![want], vec![]), img(vec![locked], vec![]));
        assert!(is_empty(&plan(&image, &live, &HashSet::new(), true)));
        assert_eq!(plan(&image, &live, &HashSet::new(), false).roles.len(), 1);
    }

    #[test]
    fn settings_restore_only_when_changed() {
        let mut image = img(vec![], vec![chan(20, "afk", 2, None)]);
        let want = Settings {
            name: "Home".into(),
            afk_channel: Some(20),
            ..Default::default()
        };
        image.settings = Some(want.clone());
        let mut live = img(vec![], vec![chan(20, "afk", 2, None)]);
        live.settings = Some(want.clone());
        assert_eq!(plan(&image, &live, &HashSet::new(), false).settings, None);
        live.settings = Some(Settings {
            name: "hacked".into(),
            ..want.clone()
        });
        let p = plan(&image, &live, &HashSet::new(), false);
        assert_eq!(p.settings, Some(want.clone()));
        assert_eq!(describe(&p, &live).last().unwrap(), "~ server settings");
        // A backup without an icon never counts as a change against the live icon.
        live.settings = Some(Settings {
            icon: Some("a".into()),
            ..want.clone()
        });
        assert_eq!(plan(&image, &live, &HashSet::new(), false).settings, None);
    }

    #[test]
    fn describe_names_each_change() {
        let image = img(vec![role(10, "Mod")], vec![chan(20, "general", 0, None)]);
        let live = img(vec![role(99, "evil")], vec![chan(98, "spam", 0, None)]);
        let p = plan(&image, &live, &HashSet::new(), false);
        assert_eq!(
            describe(&p, &live),
            [
                "+ role Mod",
                "- role evil",
                "+ channel general",
                "- channel spam"
            ]
        );
    }

    #[test]
    fn channel_flags_are_kept_only_where_a_bot_can_set_them() {
        use serde_json::json;
        // A forum with "require a tag" and the read-only "pinned" bit: only the first is kept.
        let forum = json!({"type": 15, "flags": (1 << 4) | (1 << 1), "rtc_region": null});
        assert_eq!(more_of(&forum, CHANNEL_MORE)["flags"], json!(1 << 4));
        // A forum with no flag keeps 0, so a flag added later by hand differs.
        assert_eq!(
            more_of(&json!({"type": 15, "flags": 0}), CHANNEL_MORE)["flags"],
            json!(0)
        );
        // A text channel or a category never sends its flags back.
        assert!(!more_of(&json!({"type": 0, "flags": 16}), CHANNEL_MORE).contains_key("flags"));
        assert!(!more_of(&json!({"type": 4, "flags": 0}), CHANNEL_MORE).contains_key("flags"));
        // Voice region and camera quality are saved as sent; an automatic region (null) is not.
        let voice = json!({"type": 2, "rtc_region": "rotterdam", "video_quality_mode": 2});
        let m = more_of(&voice, CHANNEL_MORE);
        assert_eq!(
            (m["rtc_region"].clone(), m["video_quality_mode"].clone()),
            (json!("rotterdam"), json!(2))
        );
        assert!(
            !more_of(&json!({"type": 2, "rtc_region": null}), CHANNEL_MORE)
                .contains_key("rtc_region")
        );
    }

    #[test]
    fn server_details_compare_and_send_through_the_id_map() {
        use serde_json::json;
        let guild = json!({"description": "Hi", "system_channel_flags": 5,
            "premium_progress_bar_enabled": true, "rules_channel_id": "20",
            "public_updates_channel_id": null, "afk_channel_id": "20"});
        let saved = more_of(&guild, SETTINGS_MORE);
        assert_eq!(
            saved.keys().collect::<Vec<_>>(),
            [
                "description",
                "premium_progress_bar_enabled",
                "rules_channel_id",
                "system_channel_flags"
            ]
        );
        let settings = |more: More| Settings {
            name: "g".into(),
            more,
            ..Default::default()
        };
        // The rules channel was made again as 30: the live server is the same once mapped.
        let mut live_more = saved.clone();
        live_more.insert("rules_channel_id".into(), json!("30"));
        let mut image = img(vec![], vec![chan(20, "rules", 0, None)]);
        image.settings = Some(settings(saved.clone()));
        let mut live = img(vec![], vec![chan(30, "rules", 0, None)]);
        live.settings = Some(settings(live_more.clone()));
        assert!(plan(&image, &live, &HashSet::new(), false)
            .settings
            .is_none());
        // A changed description is planned, and only that part is sent, with the id mapped.
        live_more.insert("description".into(), json!("Other"));
        live.settings = Some(settings(live_more.clone()));
        let p = plan(&image, &live, &HashSet::new(), false);
        assert!(p.settings.is_some());
        assert_eq!(
            settings_more_body(&saved, &live_more, &p.id_map),
            json!({"description": "Hi"})
        );
        // An older backup saved no details: nothing differs and nothing is sent.
        image.settings = Some(settings(More::new()));
        assert!(plan(&image, &live, &HashSet::new(), false)
            .settings
            .is_none());
        assert_eq!(
            settings_more_body(&More::new(), &live_more, &p.id_map),
            json!({})
        );
    }
}
