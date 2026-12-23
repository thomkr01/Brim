//! Brim's channel shapes: the overwrites of a channel Brim makes or sets. One standard set
//! ([`open`]) and one write order ([`everyone_last`]) for Channel Setup, form channels and
//! temporary voice channels. The staff list is `permits::all_staff_roles` (permits ranked at or
//! above Moderators, plus the Owner and Trusted Admin level roles), used by every shape.
use crate::make::{self, Access};
use brim_antinuke::{
    security::{standard_overwrites, Standard},
    ChannelImg, OverwriteImg, VERIFY_ALLOW, VERIFY_DENY,
};
use serde_json::{json, Value};

/// @everyone's overwrite goes last, so a refused role write before it never leaves a channel
/// hidden from members, and Brim and staff are let in before @everyone is shut out.
pub fn everyone_last(ows: &mut Vec<OverwriteImg>, guild: u64) {
    if let Some(i) = ows.iter().position(|o| o.is_role && o.target == guild) {
        let e = ows.remove(i);
        ows.push(e);
    }
}

/// Why the standard set may not run, from the settings alone: it hides open channels from
/// everyone without a main role, so new members must get one when they verify. `on` is
/// verification on with its module on; `given` the roles verification gives.
pub fn gate(on: bool, main: &[u64], given: &[u64]) -> Option<&'static str> {
    if !on {
        Some("verification is off, so new members would get no role that lets them in")
    } else if main.is_empty() {
        Some("no main role is set")
    } else if given.is_empty() || !given.iter().all(|r| main.contains(r)) {
        Some("verification does not give a main role, so verified members would not get in")
    } else {
        None
    }
}

/// The standard set of a new open channel: the main roles and the bot roles view and read
/// history (bots write), @everyone is shut out last. Empty without a main role, where the
/// channel stays as Discord makes it.
pub fn open(guild: u64, main_roles: &[u64], bot_roles: &[u64]) -> Vec<OverwriteImg> {
    let empty = ChannelImg {
        more: Default::default(),
        id: 0,
        name: String::new(),
        kind: 0,
        parent: None,
        position: 0,
        topic: None,
        nsfw: false,
        overwrites: vec![],
    };
    let mut set = standard_overwrites(
        &empty,
        &Standard {
            guild,
            main_roles,
            bot_roles,
            known: &[],
            skip: &[],
            seen: true,
            brims: &[],
            members: &[],
            onboarding: &[],
        },
    );
    everyone_last(&mut set, guild);
    set
}

/// The name and the topic of the verification channel Brim makes.
pub const VERIFY_NAME: &str = "verification";
pub const VERIFY_TOPIC: &str = "Press Verify below to get access to the server.";
/// What nobody but Brim does in the verification channel: send, react, start or write in threads.
const VERIFY_QUIET: u64 = (1 << 6) | (1 << 11) | (1 << 35) | (1 << 36) | (1 << 38);
/// What Brim needs there to post the panel: view, send, embed links, read history.
const VERIFY_BOT: u64 = (1 << 10) | (1 << 11) | (1 << 14) | (1 << 16);

/// The two entries every verification channel has, whatever else is on it: Brim's own (`bot`, its
/// user id), so it posts there without Administrator, and the quarantine role's.
pub fn verification_own(bot: u64, quarantine: Option<u64>) -> Vec<OverwriteImg> {
    let mut set = vec![OverwriteImg {
        target: bot,
        is_role: false,
        allow: VERIFY_BOT,
        deny: 0,
    }];
    set.extend(quarantine.map(|q| OverwriteImg {
        target: q,
        is_role: true,
        allow: VERIFY_ALLOW,
        deny: VERIFY_DENY,
    }));
    set
}

/// Who sees the verification channel: everyone reads it and nobody writes, the quarantine role
/// gets its own shape (`antinuke::verification_shape`), and the `verified` roles (those that
/// verification gives) do not see it. `bot` is Brim's own user id.
pub fn verification(
    guild: u64,
    bot: u64,
    verified: &[u64],
    quarantine: Option<u64>,
) -> Vec<OverwriteImg> {
    let ow = |target, allow, deny| OverwriteImg {
        target,
        is_role: true,
        allow,
        deny,
    };
    let mut set = verification_own(bot, quarantine);
    for &r in verified {
        // @everyone's own id would hide it from the members who must verify.
        if r != guild && !set.iter().any(|o| o.target == r) {
            set.push(ow(r, 0, 1 << 10));
        }
    }
    set.push(ow(guild, VERIFY_ALLOW, VERIFY_QUIET));
    set
}

/// The body that makes the verification channel, for the dashboard's setup and the bot. `parent`
/// is its category.
pub fn verification_body(
    guild: u64,
    bot: u64,
    verified: &[u64],
    quarantine: Option<u64>,
    parent: Option<u64>,
) -> Value {
    make::channel(
        VERIFY_NAME,
        0,
        Access::Own(make::overwrites(&verification(
            guild, bot, verified, quarantine,
        ))),
        json!({"topic": VERIFY_TOPIC, "parent_id": parent.map(|p| p.to_string())}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_verification_channel_is_made_whole() {
        let b = verification_body(G, 9, &[2, G, 2], Some(7), Some(5));
        let at = |id: u64| {
            let of = |o: &&Value| o["id"] == json!(id.to_string());
            let all = b["permission_overwrites"].as_array().unwrap();
            assert_eq!(all.iter().filter(of).count(), 1, "one entry for {id}");
            let o = all.iter().find(of).unwrap();
            let bits = |k: &str| o[k].as_str().unwrap().parse::<u64>().unwrap();
            (o["type"].as_u64().unwrap(), bits("allow"), bits("deny"))
        };
        assert_eq!(
            (&b["name"], &b["parent_id"]),
            (&json!("verification"), &json!("5"))
        );
        // Everyone reads and cannot write; Brim can post there without Administrator.
        assert_eq!(at(G), (0, VERIFY_ALLOW, VERIFY_QUIET));
        assert_eq!(at(9), (1, VERIFY_BOT, 0));
        assert_eq!(at(2), (0, 0, VIEW));
        let (_, allow, deny) = at(7);
        assert!(brim_antinuke::verification_shape(allow, deny));
    }

    const G: u64 = 1;
    const VIEW: u64 = 1 << 10;

    #[test]
    fn a_new_open_channel_lets_roles_in_before_it_shuts_everyone_out() {
        let set = open(G, &[2], &[3]);
        let targets: Vec<u64> = set.iter().map(|o| o.target).collect();
        assert_eq!(targets, [2, 3, G]);
        assert_ne!(set[0].allow & VIEW, 0);
        assert_ne!(set[1].allow & VIEW, 0);
        assert_ne!(set[2].deny & VIEW, 0);
    }

    #[test]
    fn the_set_runs_only_while_verification_gives_a_main_role() {
        assert!(gate(true, &[2], &[2]).is_none());
        assert!(gate(false, &[2], &[2]).is_some());
        assert!(gate(true, &[], &[2]).is_some());
        assert!(gate(true, &[2], &[]).is_some());
        assert!(gate(true, &[2], &[3]).is_some());
    }

    #[test]
    fn without_a_main_role_nothing_is_hidden() {
        assert!(open(G, &[], &[3]).is_empty());
    }

    #[test]
    fn everyone_moves_to_the_end_and_nothing_else_moves() {
        let o = |target| OverwriteImg {
            target,
            is_role: true,
            allow: 0,
            deny: VIEW,
        };
        let mut v = vec![o(G), o(5), o(6)];
        everyone_last(&mut v, G);
        assert_eq!(v.iter().map(|o| o.target).collect::<Vec<_>>(), [5, 6, G]);
        // A member with the same id is not @everyone.
        let mut m = vec![
            OverwriteImg {
                is_role: false,
                ..o(G)
            },
            o(5),
        ];
        everyone_last(&mut m, G);
        assert_eq!(m[0].target, G);
    }
}
