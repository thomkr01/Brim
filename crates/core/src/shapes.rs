//! Brim's channel shapes: the overwrites of a channel Brim makes or sets. One standard set
//! ([`open`]) and one write order ([`everyone_last`]) for Channel Setup, form channels and
//! temporary voice channels. The staff list is `permits::all_staff_roles` (permits ranked at or
//! above Moderators, plus the Owner and Trusted Admin level roles), used by every shape.
use brim_antinuke::{
    security::{standard_overwrites, Standard},
    ChannelImg, OverwriteImg,
};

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
        },
    );
    everyone_last(&mut set, guild);
    set
}

#[cfg(test)]
mod tests {
    use super::*;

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
