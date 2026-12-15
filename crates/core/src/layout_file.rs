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

/// Replaces every id in `map` (string or number value, or object key); returns how many.
pub fn swap_ids(v: &mut Value, map: &std::collections::HashMap<u64, u64>) -> usize {
    let hit = |s: &str| s.parse::<u64>().ok().and_then(|i| map.get(&i)).copied();
    match v {
        Value::String(s) => hit(s).map_or(0, |n| {
            *s = n.to_string();
            1
        }),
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

/// `topic` with its channel and role mentions moved to this server's ids; `None` when nothing
/// changed.
pub fn topic_mapped(topic: &str, map: &std::collections::HashMap<u64, u64>) -> Option<String> {
    let mut out = String::with_capacity(topic.len());
    let mut rest = topic;
    let mut changed = false;
    while let Some(at) = rest.find('<') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let prefix = ["<#", "<@&"].into_iter().find(|p| rest.starts_with(p));
        let swapped = prefix.and_then(|p| {
            let end = rest.find('>')?;
            let id: u64 = rest[p.len()..end].parse().ok()?;
            Some((format!("{p}{}>", map.get(&id)?), end + 1))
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
/// its category" differs from the file.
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
}
