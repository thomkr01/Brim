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
}
