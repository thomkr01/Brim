//! Who reaches a channel, by Discord's own permission rule. The Overview uses it to find an allow
//! that beats what Brim sets on a log channel, and a channel Brim itself cannot use.
use crate::{ChannelImg, OverwriteImg, RoleImg, CATEGORY};

const ADMINISTRATOR: u64 = 1 << 3;
pub const VIEW: u64 = 1 << 10;
pub const SEND: u64 = 1 << 11;
pub const EMBED: u64 = 1 << 14;
pub const MANAGE_CHANNELS: u64 = 1 << 4;
pub const CONNECT: u64 = 1 << 20;
pub const MOVE_MEMBERS: u64 = 1 << 24;

/// The permissions in `c` of a member who holds `held` (with @everyone always), and `member`'s own
/// overwrite when given, as Discord adds them up: @everyone's role and overwrite, then the deny
/// and allow of all held roles together, then the member's own. Administrator holds all.
pub fn perms_in(
    c: &ChannelImg,
    roles: &[RoleImg],
    guild: u64,
    held: &[u64],
    member: Option<u64>,
) -> u64 {
    let base = roles
        .iter()
        .filter(|r| r.id == guild || held.contains(&r.id))
        .fold(0, |p, r| p | r.permissions);
    if base & ADMINISTRATOR != 0 {
        return u64::MAX;
    }
    let mut p = base;
    if let Some(o) = c.overwrites.iter().find(|o| o.is_role && o.target == guild) {
        p = (p & !o.deny) | o.allow;
    }
    let (allow, deny) = c
        .overwrites
        .iter()
        .filter(|o| o.is_role && o.target != guild && held.contains(&o.target))
        .fold((0, 0), |(a, d), o| (a | o.allow, d | o.deny));
    p = (p & !deny) | allow;
    if let Some(o) = member.and_then(|m| c.overwrites.iter().find(|o| !o.is_role && o.target == m))
    {
        p = (p & !o.deny) | o.allow;
    }
    p
}

/// Whether a member with no staff role can see a channel: @everyone alone, with one main role, or
/// with all main roles, by Discord's rule as [`perms_in`]. `perms` gives a role's server
/// permissions, `ow` a role's (allow, deny) overwrite in the channel. The one rule of "Log channel
/// is public" for the bot, the dashboard and the Overview.
pub fn public(
    perms: impl Fn(u64) -> u64,
    ow: impl Fn(u64) -> (u64, u64),
    guild: u64,
    main_roles: &[u64],
) -> bool {
    let sees = |held: &[u64]| {
        let base = held.iter().fold(perms(guild), |p, r| p | perms(*r));
        if base & ADMINISTRATOR != 0 {
            return true;
        }
        let (ea, ed) = ow(guild);
        let p = (base & !ed) | ea;
        let (a, d) = held
            .iter()
            .map(|r| ow(*r))
            .fold((0, 0), |(a, d), (x, y)| (a | x, d | y));
        ((p & !d) | a) & VIEW != 0
    };
    sees(&[])
        || main_roles.iter().any(|r| sees(std::slice::from_ref(r)))
        || (main_roles.len() > 1 && sees(main_roles))
}

/// "#name", or "Category name".
pub fn place(c: &ChannelImg) -> String {
    match c.kind {
        CATEGORY => format!("Category {}", c.name),
        _ => format!("#{}", c.name),
    }
}

/// The overwrites on log channel `c` that let a role or member without a staff permit read it, each
/// with View Channel taken out of its allow. `staff` are the staff roles by permits and the bot
/// roles; `members_ok` the owner, the Extra Owners, Brim and the members of the staff permits.
/// @everyone and the main roles are the "Log channel is public" row.
pub fn log_readers(
    c: &ChannelImg,
    guild: u64,
    main_roles: &[u64],
    staff: &[u64],
    members_ok: &[u64],
) -> Vec<OverwriteImg> {
    c.overwrites
        .iter()
        .filter(|o| o.allow & VIEW != 0)
        .filter(|o| match o.is_role {
            true => {
                o.target != guild && !main_roles.contains(&o.target) && !staff.contains(&o.target)
            }
            false => !members_ok.contains(&o.target),
        })
        .map(|o| OverwriteImg {
            allow: o.allow & !VIEW,
            ..o.clone()
        })
        .collect()
}

/// Server-wide permissions Brim's features use, with Discord's names.
pub const BOT_NEEDS: &[(u64, &str)] = &[
    (1 << 1, "Kick Members"),
    (1 << 2, "Ban Members"),
    (MANAGE_CHANNELS, "Manage Channels"),
    (1 << 5, "Manage Server"),
    (1 << 7, "View Audit Log"),
    (VIEW, "View Channels"),
    (SEND, "Send Messages"),
    (1 << 13, "Manage Messages"),
    (EMBED, "Embed Links"),
    (1 << 15, "Attach Files"),
    (1 << 16, "Read Message History"),
    (MOVE_MEMBERS, "Move Members"),
    (1 << 27, "Manage Nicknames"),
    (1 << 28, "Manage Roles"),
    (1 << 29, "Manage Webhooks"),
    (1 << 40, "Timeout Members"),
    // X2: the rejoin invite after a kick, `/invites create` and the rescue invite; emoji and
    // sticker guard; event guard; reaction roles and giveaway reactions; @everyone pings Brim sends.
    (1 << 0, "Create Invite"),
    (1 << 30, "Manage Expressions"),
    (1 << 33, "Manage Events"),
    (1 << 6, "Add Reactions"),
    (1 << 17, "Mention Everyone"),
];

/// What only a lock needs, with Discord's names: Discord lets Brim give back only what it has, so a
/// lock leaves the rest to the members. No reason to refuse a setup.
pub const LOCK_NEEDS: &[(u64, &str)] = &[
    (1 << 38, "Send Messages in Threads"),
    (1 << 35, "Create Public Threads"),
    (1 << 36, "Create Private Threads"),
    (1 << 49, "Create Polls"),
    (1 << 50, "Use External Apps"),
    (1 << 48, "Set Voice Channel Status"),
    (CONNECT, "Connect"),
    (1 << 21, "Speak"),
    (1 << 42, "Use Soundboard"),
    (1 << 9, "Video"),
];

/// The names of `needs` ([`BOT_NEEDS`] or [`LOCK_NEEDS`]) the bot's roles (with @everyone) do not
/// have; empty with Administrator.
pub fn bot_missing(
    needs: &[(u64, &'static str)],
    roles: &[RoleImg],
    guild: u64,
    bot_roles: &[u64],
) -> Vec<&'static str> {
    let p = bot_base(roles, guild, bot_roles);
    if p & ADMINISTRATOR != 0 {
        return vec![];
    }
    needs
        .iter()
        .filter(|(bit, _)| p & bit == 0)
        .map(|(_, n)| *n)
        .collect()
}

/// What Brim must have in a channel it uses: in a category, View and Manage Channels (it makes
/// channels there); in a voice or stage channel, View, Connect and Move Members (it moves members
/// out); elsewhere View, Send Messages and Embed Links.
pub fn bot_wants(kind: u8) -> u64 {
    match kind {
        CATEGORY => VIEW | MANAGE_CHANNELS,
        2 | 13 => VIEW | CONNECT | MOVE_MEMBERS,
        _ => VIEW | SEND | EMBED,
    }
}

/// What Brim's roles (with @everyone) grant server-wide.
pub fn bot_base(roles: &[RoleImg], guild: u64, bot_roles: &[u64]) -> u64 {
    roles
        .iter()
        .filter(|r| r.id == guild || bot_roles.contains(&r.id))
        .fold(0, |p, r| p | r.permissions)
}

/// Whether an overwrite keeps Brim from `want` in `c`, while its roles grant it server-wide (what
/// they lack is [`bot_missing`]).
pub fn bot_blocked(
    c: &ChannelImg,
    roles: &[RoleImg],
    guild: u64,
    bot_roles: &[u64],
    bot: u64,
    want: u64,
) -> bool {
    let want = want & bot_base(roles, guild, bot_roles);
    perms_in(c, roles, guild, bot_roles, Some(bot)) & want != want
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn public_follows_discords_rule_for_one_and_all_main_roles() {
        let g = 1;
        let perms = |base: u64| move |id: u64| if id == g { base } else { 0 };
        let no_ow = |_| (0, 0);
        assert!(public(perms(VIEW), no_ow, g, &[]));
        assert!(!public(perms(0), no_ow, g, &[]));
        // Send Messages alone is no View Channel.
        assert!(!public(perms(SEND), no_ow, g, &[]));
        assert!(public(perms(ADMINISTRATOR), |_| (0, VIEW), g, &[]));
        // Hidden from @everyone, opened for a main role: that role's members read it.
        let ows = |id: u64| match id {
            1 => (0, VIEW),
            5 => (VIEW, 0),
            _ => (0, 0),
        };
        assert!(!public(perms(VIEW), ows, g, &[]));
        assert!(public(perms(VIEW), ows, g, &[5]));
        // One main role denies, the other allows: a member with both sees it (allow wins).
        let mixed = |id: u64| match id {
            1 => (0, VIEW),
            5 => (0, VIEW),
            6 => (VIEW, 0),
            _ => (0, 0),
        };
        assert!(public(perms(VIEW), mixed, g, &[5, 6]));
    }

    const G: u64 = 1;

    fn role(id: u64, permissions: u64, managed: bool) -> RoleImg {
        RoleImg {
            more: Default::default(),
            id,
            name: format!("r{id}"),
            color: 0,
            permissions,
            position: id as i64,
            hoist: false,
            mentionable: false,
            managed,
            bot: false,
        }
    }

    fn ow(target: u64, is_role: bool, allow: u64, deny: u64) -> OverwriteImg {
        OverwriteImg {
            target,
            is_role,
            allow,
            deny,
        }
    }

    fn chan(id: u64, kind: u8, parent: Option<u64>, overwrites: Vec<OverwriteImg>) -> ChannelImg {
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

    #[test]
    fn perms_follow_discords_order() {
        let roles = [
            role(G, VIEW | SEND, false),
            role(2, 0, false),
            role(3, 0, false),
            role(4, ADMINISTRATOR, false),
        ];
        // @everyone denied, role 2 denied, role 3 allowed: an allow of any held role wins.
        let c = chan(
            10,
            0,
            None,
            vec![
                ow(G, true, 0, VIEW),
                ow(2, true, 0, VIEW),
                ow(3, true, VIEW, 0),
                ow(9, false, 0, VIEW),
            ],
        );
        assert_eq!(perms_in(&c, &roles, G, &[], None) & VIEW, 0);
        assert_eq!(perms_in(&c, &roles, G, &[2], None) & VIEW, 0);
        assert_ne!(perms_in(&c, &roles, G, &[2, 3], None) & VIEW, 0);
        // The member's own deny beats every role allow; Administrator beats everything.
        assert_eq!(perms_in(&c, &roles, G, &[2, 3], Some(9)) & VIEW, 0);
        assert_eq!(perms_in(&c, &roles, G, &[4], Some(9)), u64::MAX);
    }

    #[test]
    fn log_readers_are_roles_and_members_without_a_permit() {
        let c = chan(
            10,
            0,
            None,
            vec![
                ow(G, true, VIEW, 0),
                ow(2, true, VIEW | SEND, 0),
                ow(3, true, VIEW, 0),
                ow(4, true, VIEW, 0),
                ow(8, false, VIEW, 0),
                ow(9, false, VIEW, 0),
                ow(11, true, SEND, 0),
            ],
        );
        // @everyone (1) and main role 4 are the public row; 3 is staff; member 9 is the owner.
        let r = log_readers(&c, G, &[4], &[3], &[9]);
        assert_eq!(r, vec![ow(2, true, SEND, 0), ow(8, false, 0, 0)]);
    }

    #[test]
    fn brim_needs_its_permissions_and_its_channels() {
        let roles = [
            role(G, VIEW | SEND | EMBED, false),
            role(2, 1 << 28, true),
            role(3, ADMINISTRATOR, true),
        ];
        assert!(bot_missing(BOT_NEEDS, &roles, G, &[3]).is_empty());
        let miss = bot_missing(BOT_NEEDS, &roles, G, &[2]);
        assert!(miss.contains(&"Ban Members") && !miss.contains(&"Manage Roles"));
        let shut = chan(10, 0, None, vec![ow(G, true, 0, VIEW)]);
        let open = chan(
            11,
            0,
            None,
            vec![ow(G, true, 0, VIEW), ow(7, false, VIEW, 0)],
        );
        let cat = chan(12, CATEGORY, None, vec![]);
        let want = |c: &ChannelImg| bot_wants(c.kind);
        assert!(bot_blocked(&shut, &roles, G, &[2], 7, want(&shut)));
        assert!(!bot_blocked(&open, &roles, G, &[2], 7, want(&open)));
        // Manage Channels is missing server-wide: the missing permissions row says so, not this one.
        assert!(!bot_blocked(&cat, &roles, G, &[2], 7, want(&cat)));
        assert!(!bot_blocked(&shut, &roles, G, &[3], 7, want(&shut)));
    }
}
