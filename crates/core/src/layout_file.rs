//! The server layout file: a server's roles, channels, categories and settings, to make another
//! server the same. Its body is a backup image ([`Image`]), so a load of the file is a restore.
//! It holds no member data: no member, no single-member channel permission and no person in
//! Brim's settings. Roles that Discord manages (bots, boosts, integrations) and channels Brim
//! makes for a time (tickets, temporary voice) stay out.
use brim_antinuke::Image;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, HashSet};

pub const KIND: &str = "brim-layout";
pub const FORMAT: u32 = 1;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct LayoutFile {
    pub kind: String,
    pub format: u32,
    /// The ids in it are labels that tie the parts of the file together; none exists elsewhere.
    pub image: Image,
    #[serde(default)]
    pub pictures: Pictures,
    /// Brim's settings, with only the ids of roles and channels in `image`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<Value>,
    /// Brim's saved messages (name, text and embeds), as the settings export makes them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub messages: Option<Value>,
    #[serde(default)]
    pub left_out: LeftOut,
    /// Emojis, stickers and soundboard sounds: each only when the export asked for it.
    #[serde(default, skip_serializing_if = "Extras::is_empty")]
    pub extras: Extras,
}

/// The server's own emojis, stickers and soundboard sounds, each with its file as a `data:` URI.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Extras {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub emojis: Vec<EmojiItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stickers: Vec<StickerItem>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sounds: Vec<SoundItem>,
}

impl Extras {
    pub fn is_empty(&self) -> bool {
        self.emojis.is_empty() && self.stickers.is_empty() && self.sounds.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EmojiItem {
    /// The emoji's id on the old server: forum tags and sounds name it.
    pub id: String,
    pub name: String,
    /// Only these roles may use it (ids of `image`); empty for everyone.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub roles: Vec<String>,
    pub data: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StickerItem {
    pub name: String,
    #[serde(default)]
    pub description: String,
    /// The emoji name Discord suggests the sticker for.
    pub tags: String,
    pub data: String,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SoundItem {
    pub name: String,
    #[serde(default = "full_volume")]
    pub volume: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_name: Option<String>,
    pub data: String,
}

fn full_volume() -> f64 {
    1.0
}

/// Free places a server has by its boost level (0 to 3): emojis (static and animated each),
/// stickers and soundboard sounds.
pub fn slots(tier: u64) -> (usize, usize, usize) {
    match tier {
        0 => (50, 5, 8),
        1 => (100, 15, 24),
        2 => (150, 30, 36),
        _ => (250, 60, 48),
    }
}

/// What a server already has: emojis (id, name, animated), sticker names and sound names.
#[derive(Clone, Debug, Default)]
pub struct Have {
    pub emojis: Vec<(u64, String, bool)>,
    pub stickers: Vec<String>,
    pub sounds: Vec<String>,
}

impl Have {
    /// From Discord's JSON: the guild (its `emojis` and `stickers`) and the sound list.
    pub fn of(guild: &Value, sounds: &Value) -> Have {
        let all = |v: &Value| v.as_array().cloned().unwrap_or_default();
        let name = |v: &Value| v["name"].as_str().unwrap_or_default().to_string();
        Have {
            emojis: all(&guild["emojis"])
                .iter()
                .filter_map(|e| {
                    let id = e["id"].as_str()?.parse().ok()?;
                    Some((id, name(e), e["animated"].as_bool() == Some(true)))
                })
                .collect(),
            stickers: all(&guild["stickers"]).iter().map(name).collect(),
            sounds: all(&sounds["items"]).iter().map(name).collect(),
        }
    }
}

/// What a load does with the extras of a file: the ones it adds (by their place in the file),
/// emojis the server has under the same name (file index, the server's emoji id), and how many
/// find no free place at the server's boost level.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExtrasPlan {
    pub emojis: Vec<usize>,
    pub stickers: Vec<usize>,
    pub sounds: Vec<usize>,
    pub same_emojis: Vec<(usize, u64)>,
    pub same_name: usize,
    pub no_room: usize,
}

/// An item whose name the server already has is not added again; the rest are added while the
/// server has room.
pub fn extras_plan(x: &Extras, have: &Have, tier: u64) -> ExtrasPlan {
    let (emoji_room, sticker_room, sound_room) = slots(tier);
    let mut p = ExtrasPlan::default();
    let mut used = [false, true].map(|a| have.emojis.iter().filter(|e| e.2 == a).count());
    for (i, e) in x.emojis.iter().enumerate() {
        let a = usize::from(animated(&e.data));
        if let Some(same) = have.emojis.iter().find(|h| h.1 == e.name) {
            p.same_emojis.push((i, same.0));
            p.same_name += 1;
        } else if used[a] < emoji_room {
            used[a] += 1;
            p.emojis.push(i);
        } else {
            p.no_room += 1;
        }
    }
    let mut pick = |names: Vec<&String>, had: &[String], room: usize, out: &mut Vec<usize>| {
        let mut n = had.len();
        for (i, name) in names.into_iter().enumerate() {
            if had.contains(name) {
                p.same_name += 1;
            } else if n < room {
                n += 1;
                out.push(i);
            } else {
                p.no_room += 1;
            }
        }
    };
    let (mut st, mut so) = (vec![], vec![]);
    pick(
        x.stickers.iter().map(|s| &s.name).collect(),
        &have.stickers,
        sticker_room,
        &mut st,
    );
    pick(
        x.sounds.iter().map(|s| &s.name).collect(),
        &have.sounds,
        sound_room,
        &mut so,
    );
    p.stickers = st;
    p.sounds = so;
    p
}

/// Discord's largest emoji, and largest sticker or sound.
pub const EMOJI_MAX: usize = 256 * 1024;
pub const STICKER_MAX: usize = 512 * 1024;

/// An animated emoji is a GIF; Discord counts those apart from the still ones.
pub fn animated(data: &str) -> bool {
    data.starts_with("data:image/gif")
}

/// The decoded size of a base64 `data:` URI.
fn data_len(uri: &str) -> usize {
    uri.split_once(',').map_or(0, |(_, b)| b.len() * 3 / 4)
}

/// Custom emoji ids in the forum tags and default reactions of `image`: one in `map` becomes
/// the new id, one in `known` (an emoji of the server) stays, and any other is taken out, since
/// Discord refuses an emoji the server does not have.
pub fn emojis_mapped(
    image: &mut Image,
    map: &std::collections::HashMap<u64, u64>,
    known: &HashSet<u64>,
) {
    let fix = |v: &mut Value| {
        let Some(id) = v.get("emoji_id").filter(|i| !i.is_null()) else {
            return;
        };
        let old = id
            .as_str()
            .and_then(|s| s.parse::<u64>().ok())
            .or(id.as_u64());
        v["emoji_id"] =
            match old.and_then(|o| map.get(&o).copied().or(known.contains(&o).then_some(o))) {
                Some(n) => Value::String(n.to_string()),
                None => Value::Null,
            };
    };
    for c in &mut image.channels {
        if let Some(tags) = c
            .more
            .get_mut("available_tags")
            .and_then(Value::as_array_mut)
        {
            tags.iter_mut().for_each(fix);
        }
        if let Some(r) = c.more.get_mut("default_reaction_emoji") {
            if r.is_object() {
                fix(r);
                // A reaction with neither an emoji id nor an emoji name is no reaction.
                if r["emoji_id"].is_null() && r["emoji_name"].is_null() {
                    *r = Value::Null;
                }
            }
        }
    }
}

/// Pictures as `data:` URIs: a backup has only Discord's hash, and the old server may be gone.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pictures {
    /// Role id -> its icon picture.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub roles: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub banner: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub splash: Option<String>,
}

/// What the file leaves out, as counts for the page.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LeftOut {
    /// Bot, booster and integration roles.
    pub managed_roles: usize,
    /// Channel permissions for those roles.
    pub managed_role_permissions: usize,
    /// Channel permissions for one member.
    pub member_permissions: usize,
    /// Tickets, temporary voice, form and lock channels.
    pub short_lived_channels: usize,
    /// Brim has no Administrator, so channels it cannot see may be missing.
    pub may_miss_hidden: bool,
}

/// The file of `live` (a server read as a backup image). `short_lived` are the channels Brim
/// made for a time ([`crate::push::layout::short_lived`]).
pub fn shape(mut live: Image, short_lived: &HashSet<u64>, may_miss_hidden: bool) -> LayoutFile {
    let mut out = LeftOut {
        may_miss_hidden,
        ..Default::default()
    };
    let managed: HashSet<u64> = live
        .roles
        .iter()
        .filter(|r| r.managed)
        .map(|r| r.id)
        .collect();
    out.managed_roles = managed.len();
    live.roles.retain(|r| !r.managed);
    let before = live.channels.len();
    live.channels.retain(|c| !short_lived.contains(&c.id));
    out.short_lived_channels = before - live.channels.len();
    for c in &mut live.channels {
        c.overwrites.retain(|o| {
            if !o.is_role {
                out.member_permissions += 1;
                false
            } else if managed.contains(&o.target) {
                out.managed_role_permissions += 1;
                false
            } else {
                true
            }
        });
    }
    // Webhooks carry no layout and belong to their server.
    live.webhooks = None;
    LayoutFile {
        kind: KIND.into(),
        format: FORMAT,
        image: live,
        left_out: out,
        ..Default::default()
    }
}

/// Every id the file's image knows: the server (its @everyone role), roles and channels.
pub fn ids(image: &Image) -> HashSet<u64> {
    std::iter::once(image.guild)
        .chain(image.roles.iter().map(|r| r.id))
        .chain(image.channels.iter().map(|c| c.id))
        .collect()
}

fn as_id(v: &Value) -> Option<u64> {
    let n = match v {
        Value::String(s) => s.parse::<u64>().ok(),
        Value::Number(n) => n.as_u64(),
        _ => None,
    };
    // Snowflakes; smaller numbers are counts and times.
    n.filter(|n| *n >= 10u64.pow(16))
}

/// Brim's settings for the file: every id that is not a role or channel of the layout goes
/// (people, messages, emojis, other servers), as a value, a list entry or a key. The permits
/// stay with their server.
pub fn settings_part(mut config: Value, layout: &HashSet<u64>) -> Value {
    if let Some(o) = config.as_object_mut() {
        o.remove("permits");
    }
    keep_ids(&mut config, layout);
    config
}

fn keep_ids(v: &mut Value, layout: &HashSet<u64>) {
    let ok = |x: &Value| as_id(x).is_none_or(|i| layout.contains(&i));
    match v {
        Value::Object(o) => {
            o.retain(|k, x| ok(&Value::String(k.clone())) && ok(x));
            o.values_mut().for_each(|x| keep_ids(x, layout));
        }
        Value::Array(a) => {
            a.retain(|x| ok(x));
            a.iter_mut().for_each(|x| keep_ids(x, layout));
        }
        _ => {}
    }
}

/// The most roles and channels a server can have (Discord's errors 30005 and 30013).
pub const MAX_ROLES: usize = 250;
pub const MAX_CHANNELS: usize = 500;
/// The most bytes of one picture in a file.
const PICTURE_MAX: usize = 10 * 1024 * 1024;

/// What is wrong with a file before anything is planned: its kind and format, Discord's limits,
/// name lengths and pictures that are no image.
pub fn check(f: &LayoutFile) -> Result<(), String> {
    if f.kind != KIND {
        return Err("This is not a Brim layout file".into());
    }
    if f.format > FORMAT {
        return Err("This layout file is from a newer Brim. Update Brim first.".into());
    }
    if f.image.roles.len() > MAX_ROLES || f.image.channels.len() > MAX_CHANNELS {
        return Err(format!(
            "The file has more than Discord allows: {MAX_ROLES} roles and {MAX_CHANNELS} channels"
        ));
    }
    let long = |n: &str| n.chars().count() > 100 || n.trim().is_empty();
    if let Some(r) = f.image.roles.iter().find(|r| long(&r.name)) {
        return Err(format!("A role name is empty or too long: {:.40}", r.name));
    }
    if let Some(c) = f.image.channels.iter().find(|c| long(&c.name)) {
        return Err(format!(
            "A channel name is empty or too long: {:.40}",
            c.name
        ));
    }
    let p = &f.pictures;
    let all = p
        .roles
        .values()
        .chain(&p.icon)
        .chain(&p.banner)
        .chain(&p.splash);
    for uri in all {
        if !uri.starts_with("data:image/") || uri.len() > PICTURE_MAX * 4 / 3 + 64 {
            return Err("A picture in the file is not an image or is too large".into());
        }
    }
    let x = &f.extras;
    let (emojis, stickers, sounds) = slots(3);
    if x.emojis.len() > 2 * emojis || x.stickers.len() > stickers || x.sounds.len() > sounds {
        return Err("The file has more emojis, stickers or sounds than a server can have".into());
    }
    let emoji_name = |n: &str| {
        (2..=32).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
    };
    for e in &x.emojis {
        if !emoji_name(&e.name)
            || !e.data.starts_with("data:image/")
            || data_len(&e.data) > EMOJI_MAX
        {
            return Err(format!("The emoji {:.40} in the file is not valid", e.name));
        }
    }
    for s in &x.stickers {
        let ok = (2..=30).contains(&s.name.chars().count())
            && s.description.chars().count() <= 100
            && s.data.starts_with("data:image/")
            && data_len(&s.data) <= STICKER_MAX;
        if !ok {
            return Err(format!(
                "The sticker {:.40} in the file is not valid",
                s.name
            ));
        }
    }
    for s in &x.sounds {
        let ok = (2..=32).contains(&s.name.chars().count())
            && (0.0..=1.0).contains(&s.volume)
            && s.data.starts_with("data:audio/")
            && data_len(&s.data) <= STICKER_MAX;
        if !ok {
            return Err(format!("The sound {:.40} in the file is not valid", s.name));
        }
    }
    Ok(())
}

/// The server features a file needs to load in full, named as Discord names them.
pub fn needs(f: &LayoutFile) -> Vec<&'static str> {
    let mut out = vec![];
    let r = &f.image.roles;
    if r.iter().any(|r| r.more.contains_key("colors")) {
        out.push("ENHANCED_ROLE_COLORS");
    }
    if !f.pictures.roles.is_empty() || r.iter().any(|r| r.more.contains_key("unicode_emoji")) {
        out.push("ROLE_ICONS");
    }
    if f.image.channels.iter().any(|c| matches!(c.kind, 5 | 13)) {
        out.push("COMMUNITY");
    }
    if f.pictures.banner.is_some() {
        out.push("BANNER");
    }
    if f.pictures.splash.is_some() {
        out.push("INVITE_SPLASH");
    }
    out
}

/// Replaces every id in `map` (string or number value, object key, or a mention in a text: see
/// [`topic_mapped`]); returns how many values changed.
pub fn swap_ids(v: &mut Value, map: &std::collections::HashMap<u64, u64>) -> usize {
    let hit = |s: &str| s.parse::<u64>().ok().and_then(|i| map.get(&i)).copied();
    match v {
        Value::String(s) => {
            let new = hit(s).map(|n| n.to_string());
            new.or_else(|| topic_mapped(s, map)).map_or(0, |new| {
                *s = new;
                1
            })
        }
        Value::Number(x) => match x.as_u64().and_then(|i| map.get(&i)) {
            Some(n) => {
                *v = Value::from(*n);
                1
            }
            None => 0,
        },
        Value::Array(a) => a.iter_mut().map(|x| swap_ids(x, map)).sum(),
        Value::Object(o) => {
            let mut n = 0;
            for (k, x) in std::mem::take(o) {
                let k = match hit(&k) {
                    Some(new) => {
                        n += 1;
                        new.to_string()
                    }
                    None => k,
                };
                let mut x = x;
                n += swap_ids(&mut x, map);
                o.insert(k, x);
            }
            n
        }
        _ => 0,
    }
}

/// The file's settings with its ids moved to this server's: an id with no role or channel here
/// (one that failed to load) goes, so no setting points at nothing.
pub fn mapped_settings(part: &Value, map: &std::collections::HashMap<u64, u64>) -> Value {
    let mut v = part.clone();
    swap_ids(&mut v, map);
    let here: HashSet<u64> = map.values().copied().collect();
    keep_ids(&mut v, &here);
    v
}

/// Lays `part` over `doc`, section by section: a value of the file wins, a value only this server
/// has stays. On a server with no Brim settings yet `doc` is empty, so every value the file does
/// not set is Brim's default (blank means default).
pub fn lay_over(doc: &mut Value, part: &Value) {
    match (doc, part) {
        (Value::Object(d), Value::Object(p)) => {
            for (k, v) in p {
                match d.get_mut(k) {
                    Some(x) if x.is_object() && v.is_object() => lay_over(x, v),
                    _ => {
                        d.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (d, p) => *d = p.clone(),
    }
}

/// `topic` (or another text) with its channel and role mentions and its custom emojis moved to this
/// server's ids; `None` when nothing changed.
pub fn topic_mapped(topic: &str, map: &std::collections::HashMap<u64, u64>) -> Option<String> {
    let mut out = String::with_capacity(topic.len());
    let mut rest = topic;
    let mut changed = false;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let swapped = rest.find('>').and_then(|end| {
            let tag = &rest[..end];
            let id = match tag.strip_prefix("<#").or(tag.strip_prefix("<@&")) {
                Some(id) => id,
                None if tag.starts_with("<:") || tag.starts_with("<a:") => tag.rsplit_once(':')?.1,
                None => return None,
            };
            let new = map.get(&id.parse().ok()?)?;
            Some((format!("{}{new}>", &tag[..end - id.len()]), end + 1))
        });
        match swapped {
            Some((s, len)) => {
                out.push_str(&s);
                rest = &rest[len..];
                changed = true;
            }
            None => {
                out.push('<');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    changed.then_some(out)
}

/// A channel follows its category: it has a category and the same overwrites as it.
pub fn synced(img: &Image, c: &brim_antinuke::ChannelImg) -> bool {
    c.parent
        .and_then(|p| img.channels.iter().find(|x| x.id == p))
        .is_some_and(|p| brim_antinuke::same_overwrites(&p.overwrites, &c.overwrites))
}

/// The check after a load: what still differs between the file and the server, by the same
/// compare a backup load uses. Empty means the server matches the file exactly. With `add_only`
/// what the server has beyond the file is no difference. Also names every channel whose "follows
/// its category" differs from the file, and says when the shared roles stand in another order.
pub fn proof(file: &Image, live: &Image, keep: &HashSet<u64>, add_only: bool) -> Vec<String> {
    let mut p = brim_antinuke::plan(file, live, keep, false);
    if add_only {
        p.roles
            .retain(|c| !matches!(c, brim_antinuke::Change::Delete(_)));
        p.channels
            .retain(|c| !matches!(c, brim_antinuke::Change::Delete(_)));
    }
    let mut out = brim_antinuke::describe(&p, live);
    // @everyone always exists, so a load only sets its permissions; `plan` leaves it out.
    let everyone = |i: &Image| {
        i.roles
            .iter()
            .find(|r| r.id == i.guild)
            .map(|r| r.permissions)
    };
    if let (Some(want), Some(now)) = (everyone(file), everyone(live)) {
        if want != now {
            out.push("~ role @everyone".into());
        }
    }
    let ranks =
        |i: &Image| crate::roles::ranks(i.roles.iter().map(|r| (r.id, r.position)), i.guild);
    let (want, now) = (ranks(file), ranks(live));
    let mut order: Vec<(i64, i64)> = file
        .roles
        .iter()
        .filter(|r| r.id != file.guild)
        .filter_map(|r| Some((want[&r.id], *now.get(p.id_map.get(&r.id)?)?)))
        .collect();
    order.sort_unstable();
    if !order.is_sorted_by_key(|o| o.1) {
        out.push("~ the order of the roles".into());
    }
    for c in &file.channels {
        let Some(l) = p
            .id_map
            .get(&c.id)
            .and_then(|id| live.channels.iter().find(|l| l.id == *id))
        else {
            continue;
        };
        let (want, now) = (synced(file, c), synced(live, l));
        if want != now {
            out.push(format!(
                "~ channel {}: {} its category",
                c.name,
                if want {
                    "should follow"
                } else {
                    "should not follow"
                }
            ));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use brim_antinuke::{ChannelImg, OverwriteImg, RoleImg};
    use serde_json::json;

    const G: u64 = 100_000_000_000_000_000;
    const MOD: u64 = G + 1;
    const BOT: u64 = G + 2;
    const PERSON: u64 = G + 3;
    const GENERAL: u64 = G + 10;
    const TICKET: u64 = G + 11;

    fn role(id: u64, managed: bool) -> RoleImg {
        RoleImg {
            id,
            name: format!("r{id}"),
            color: 0,
            permissions: 0,
            position: 1,
            hoist: false,
            mentionable: false,
            managed,
            bot: managed,
            more: Default::default(),
        }
    }
    fn ow(target: u64, is_role: bool) -> OverwriteImg {
        OverwriteImg {
            target,
            is_role,
            allow: 1024,
            deny: 2048,
        }
    }
    fn chan(id: u64, overwrites: Vec<OverwriteImg>) -> ChannelImg {
        ChannelImg {
            id,
            name: format!("c{id}"),
            kind: 0,
            parent: None,
            position: 0,
            topic: None,
            nsfw: false,
            overwrites,
            more: Default::default(),
        }
    }

    #[test]
    fn the_file_leaves_out_people_managed_roles_and_short_lived_channels() {
        let live = Image {
            guild: G,
            name: "S".into(),
            roles: vec![role(G, false), role(MOD, false), role(BOT, true)],
            channels: vec![
                chan(
                    GENERAL,
                    vec![ow(G, true), ow(MOD, true), ow(BOT, true), ow(PERSON, false)],
                ),
                chan(TICKET, vec![ow(PERSON, false)]),
            ],
            settings: None,
            webhooks: Some(vec![]),
        };
        let f = shape(live, &HashSet::from([TICKET]), true);
        assert_eq!(f.kind, KIND);
        assert_eq!(
            f.image.roles.iter().map(|r| r.id).collect::<Vec<_>>(),
            [G, MOD]
        );
        assert_eq!(f.image.channels.len(), 1);
        // The role permissions stay exactly as they were.
        assert_eq!(
            f.image.channels[0].overwrites,
            vec![ow(G, true), ow(MOD, true)]
        );
        assert_eq!(
            f.left_out,
            LeftOut {
                managed_roles: 1,
                managed_role_permissions: 1,
                member_permissions: 1,
                short_lived_channels: 1,
                may_miss_hidden: true,
            }
        );
        assert!(f.image.webhooks.is_none());
        // No member id is anywhere in the file.
        let text = serde_json::to_string(&f).unwrap();
        assert!(!text.contains(&PERSON.to_string()));
    }

    #[test]
    fn the_settings_part_keeps_only_layout_ids() {
        let layout = HashSet::from([G, MOD, GENERAL]);
        let config = json!({
            "permits": {"x": {"members": [PERSON.to_string()]}},
            "logging": {"fallback": GENERAL.to_string(), "mod": TICKET.to_string()},
            "automod": {"exempt_users": [PERSON.to_string()], "exempt_roles": [MOD.to_string()], "limit": 5},
            "tickets": {"per_channel": {GENERAL.to_string(): 3, PERSON.to_string(): 4}},
            "misc": {"message": PERSON}
        });
        let s = settings_part(config, &layout);
        assert_eq!(
            s,
            json!({
                "logging": {"fallback": GENERAL.to_string()},
                "automod": {"exempt_users": [], "exempt_roles": [MOD.to_string()], "limit": 5},
                "tickets": {"per_channel": {GENERAL.to_string(): 3}},
                "misc": {}
            })
        );
    }

    #[test]
    fn settings_move_to_this_servers_ids_and_lie_over_its_own() {
        use std::collections::HashMap;
        let map = HashMap::from([(GENERAL, 7 * G), (MOD, 8 * G)]);
        let part = json!({
            "logging": {"fallback": GENERAL.to_string(), "mod": TICKET.to_string()},
            "automod": {"exempt_roles": [MOD.to_string()], "limit": 9}
        });
        let greeting =
            json!({"tickets": {"greeting": format!("Read <#{GENERAL}> or ask <@&{MOD}>")}});
        assert_eq!(
            mapped_settings(&greeting, &map)["tickets"]["greeting"],
            format!("Read <#{}> or ask <@&{}>", 7 * G, 8 * G)
        );
        let mapped = mapped_settings(&part, &map);
        // The ticket channel did not load: its setting goes, it never points at nothing.
        assert_eq!(
            mapped,
            json!({"logging": {"fallback": (7 * G).to_string()},
                   "automod": {"exempt_roles": [(8 * G).to_string()], "limit": 9}})
        );
        let mut doc = json!({"automod": {"limit": 3, "words": ["x"]}, "tickets": {"on": true}});
        lay_over(&mut doc, &mapped);
        assert_eq!(
            doc["automod"],
            json!({"limit": 9, "words": ["x"], "exempt_roles": [(8 * G).to_string()]})
        );
        assert_eq!(doc["tickets"], json!({"on": true}));
        // A brand-new server: only the file's values, the rest is Brim's default.
        let mut empty = json!({});
        lay_over(&mut empty, &mapped);
        assert_eq!(empty, mapped);
    }

    #[test]
    fn topic_mentions_move_to_the_new_ids() {
        use std::collections::HashMap;
        let map = HashMap::from([(GENERAL, 7), (MOD, 8)]);
        assert_eq!(
            topic_mapped(
                &format!("See <#{GENERAL}> or ask <@&{MOD}> <@{PERSON}> <#x> <"),
                &map
            )
            .as_deref(),
            Some(format!("See <#7> or ask <@&8> <@{PERSON}> <#x> <").as_str())
        );
        assert_eq!(topic_mapped("no mentions", &map), None);
        assert_eq!(
            topic_mapped(
                &format!("<:gift:{GENERAL}><a:hi:{MOD}> <t:{GENERAL}:R>"),
                &map
            ),
            Some(format!("<:gift:7><a:hi:8> <t:{GENERAL}:R>"))
        );
    }

    #[test]
    fn the_proof_is_empty_only_when_the_server_matches_the_file() {
        let cat = |id, ow| ChannelImg {
            kind: 4,
            ..chan(id, ow)
        };
        let child = |id, parent, ow| ChannelImg {
            parent: Some(parent),
            ..chan(id, ow)
        };
        let file = Image {
            guild: G,
            name: "S".into(),
            roles: vec![role(G, false), role(MOD, false)],
            channels: vec![
                cat(GENERAL, vec![ow(MOD, true)]),
                child(TICKET, GENERAL, vec![ow(MOD, true)]),
            ],
            ..Default::default()
        };
        // The same layout under new ids, and one more channel of the server's own.
        let n = |id: u64| id + 1000;
        let live = Image {
            guild: n(G),
            name: "T".into(),
            roles: vec![
                RoleImg {
                    id: n(G),
                    ..role(G, false)
                },
                RoleImg {
                    id: n(MOD),
                    ..role(MOD, false)
                },
            ],
            channels: vec![
                ChannelImg {
                    id: n(GENERAL),
                    ..cat(GENERAL, vec![ow(n(MOD), true)])
                },
                ChannelImg {
                    id: n(TICKET),
                    parent: Some(n(GENERAL)),
                    ..chan(TICKET, vec![ow(n(MOD), true)])
                },
                chan(5 * G, vec![]),
            ],
            ..Default::default()
        };
        let keep = HashSet::new();
        assert!(proof(&file, &live, &keep, true).is_empty());
        // Match mode names the extra channel.
        assert_eq!(
            proof(&file, &live, &keep, false),
            vec![format!("- channel c{}", 5 * G)]
        );
        // The same roles in another order.
        let two = |a: i64, b: i64| Image {
            guild: G,
            roles: [(MOD, a), (MOD + 1, b)]
                .map(|(id, position)| RoleImg {
                    name: format!("r{id}"),
                    position,
                    ..role(id, false)
                })
                .into(),
            ..Default::default()
        };
        assert!(proof(&two(1, 2), &two(3, 5), &keep, true).is_empty());
        assert!(proof(&two(1, 2), &two(2, 1), &keep, true)
            .contains(&"~ the order of the roles".to_string()));
        // A channel that stopped following its category, and @everyone's permissions.
        let mut off = live.clone();
        off.channels[1].overwrites[0].allow = 1;
        off.roles[0].permissions = 8;
        let p = proof(&file, &off, &keep, true);
        assert!(
            p.contains(&format!("~ channel c{TICKET}: should follow its category")),
            "{p:?}"
        );
        assert!(p.contains(&"~ role @everyone".to_string()), "{p:?}");
    }

    #[test]
    fn a_bad_file_is_refused_before_anything_runs() {
        let mut f = shape(
            Image {
                guild: G,
                roles: vec![role(G, false)],
                ..Default::default()
            },
            &HashSet::new(),
            false,
        );
        assert_eq!(check(&f), Ok(()));
        f.pictures.icon = Some("javascript:x".into());
        assert!(check(&f).is_err());
        f.pictures.icon = None;
        f.image.roles = (0..=MAX_ROLES as u64).map(|i| role(G + i, false)).collect();
        assert!(check(&f).is_err());
        f.kind = "other".into();
        assert_eq!(check(&f), Err("This is not a Brim layout file".into()));
    }

    #[test]
    fn forum_emojis_move_to_the_new_ids_or_go() {
        let (old, new, here, gone) = (G + 50, G + 60, G + 70, G + 80);
        let mut c = chan(GENERAL, vec![]);
        c.kind = 15;
        c.more.insert(
            "available_tags".into(),
            json!([
                {"name": "a", "emoji_id": old.to_string(), "emoji_name": null},
                {"name": "b", "emoji_id": here.to_string(), "emoji_name": null},
                {"name": "c", "emoji_id": gone.to_string(), "emoji_name": null},
                {"name": "d", "emoji_id": null, "emoji_name": "🔥"}
            ]),
        );
        c.more.insert(
            "default_reaction_emoji".into(),
            json!({"emoji_id": gone.to_string(), "emoji_name": null}),
        );
        let mut img = Image {
            channels: vec![c],
            ..Default::default()
        };
        let map = std::collections::HashMap::from([(old, new)]);
        emojis_mapped(&mut img, &map, &HashSet::from([here]));
        let tags = &img.channels[0].more["available_tags"];
        let ids: Vec<&Value> = tags
            .as_array()
            .unwrap()
            .iter()
            .map(|t| &t["emoji_id"])
            .collect();
        assert_eq!(
            ids,
            [
                &json!(new.to_string()),
                &json!(here.to_string()),
                &Value::Null,
                &Value::Null
            ]
        );
        assert_eq!(tags[3]["emoji_name"], "🔥", "a plain emoji stays");
        assert_eq!(img.channels[0].more["default_reaction_emoji"], Value::Null);
    }

    #[test]
    fn emojis_stickers_and_sounds_are_checked() {
        let base = || LayoutFile {
            kind: KIND.into(),
            format: FORMAT,
            ..Default::default()
        };
        let png = "data:image/png;base64,AAAA".to_string();
        let mut f = base();
        f.extras.emojis.push(EmojiItem {
            id: "1".into(),
            name: "party_time".into(),
            roles: vec![],
            data: png.clone(),
        });
        f.extras.sounds.push(SoundItem {
            name: "horn".into(),
            volume: 0.5,
            data: "data:audio/ogg;base64,AAAA".into(),
            ..Default::default()
        });
        f.extras.stickers.push(StickerItem {
            name: "wave".into(),
            tags: "wave".into(),
            data: png.clone(),
            ..Default::default()
        });
        assert_eq!(check(&f), Ok(()));
        let mut bad = f.clone();
        bad.extras.emojis[0].name = "has space".into();
        assert!(check(&bad).is_err());
        let mut bad = f.clone();
        bad.extras.sounds[0].data = png.clone();
        assert!(check(&bad).is_err(), "a sound must be audio");
        let mut bad = f.clone();
        bad.extras.emojis[0].data = format!("data:image/png;base64,{}", "A".repeat(EMOJI_MAX * 2));
        assert!(check(&bad).is_err(), "Discord's emoji size");
        // A file with none of them has no extras part at all.
        assert!(serde_json::to_value(base())
            .unwrap()
            .get("extras")
            .is_none());
        assert!(animated("data:image/gif;base64,AA") && !animated(&png));
    }

    #[test]
    fn extras_skip_names_the_server_has_and_stop_when_it_is_full() {
        let emoji = |n: &str, gif: bool| EmojiItem {
            id: "1".into(),
            name: n.into(),
            data: if gif {
                "data:image/gif;base64,AA"
            } else {
                "data:image/png;base64,AA"
            }
            .into(),
            ..Default::default()
        };
        let x = Extras {
            emojis: vec![
                emoji("old", false),
                emoji("new1", false),
                emoji("new2", false),
                emoji("spin", true),
            ],
            stickers: (0..6)
                .map(|i| StickerItem {
                    name: format!("s{i}"),
                    ..Default::default()
                })
                .collect(),
            sounds: vec![],
        };
        // 48 still emojis, one named "old" (id 9): room for one more still emoji at level 0.
        let mut have = Have {
            emojis: (0..48).map(|i| (i, format!("e{i}"), false)).collect(),
            ..Default::default()
        };
        have.emojis.push((9, "old".into(), false));
        let p = extras_plan(&x, &have, 0);
        assert_eq!(
            p.emojis,
            vec![1, 3],
            "one still place left, and animated ones count apart"
        );
        assert_eq!(p.same_emojis, vec![(0, 9)]);
        assert_eq!(p.stickers, vec![0, 1, 2, 3, 4], "5 stickers at level 0");
        assert_eq!((p.same_name, p.no_room), (1, 2));
        let have = Have::of(
            &json!({"emojis": [{"id": "9", "name": "old", "animated": false}], "stickers": [{"name": "s1"}]}),
            &json!({"items": [{"name": "horn"}]}),
        );
        assert_eq!(have.emojis, vec![(9, "old".to_string(), false)]);
        assert_eq!(
            (have.stickers, have.sounds),
            (vec!["s1".to_string()], vec!["horn".to_string()])
        );
    }
}
