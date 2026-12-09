//! The staff access rule of the Logs and Staff categories, shared by the Overview, Auto Setup
//! and the layout check after a push.
use brim_antinuke::{
    security::{role_overwrite, synced_children, Check, LOGS_CATEGORY},
    ChannelImg, OverwriteImg, RoleImg, CATEGORY,
};

pub const VIEW: u64 = 1 << 10;
pub const SEND: u64 = 1 << 11;
pub const HISTORY: u64 = 1 << 16;
/// What staff and the ticket's member get in a ticket channel: View Channel, Send Messages,
/// Read Message History, Attach Files, Embed Links and Add Reactions.
pub const TICKET_ACCESS: u64 = VIEW | SEND | HISTORY | (1 << 15) | (1 << 14) | (1 << 6);
/// The Tickets category, one rule for the bot and the dashboard: hidden from @everyone (its role
/// id is the server id); Brim and the roles of the ticket staff get [`TICKET_ACCESS`].
pub fn ticket_category(guild: u64, bot: u64, staff: &[u64]) -> Vec<OverwriteImg> {
    let allow = |target, is_role| OverwriteImg {
        target,
        is_role,
        allow: TICKET_ACCESS,
        deny: 0,
    };
    let mut v = vec![
        OverwriteImg {
            target: guild,
            is_role: true,
            allow: 0,
            deny: VIEW,
        },
        allow(bot, false),
    ];
    v.extend(staff.iter().map(|r| allow(*r, true)));
    v
}

/// What a temporary voice channel gives its owner and each invited member: View Channel and
/// Connect.
pub const TEMP_VOICE_IN: u64 = VIEW | (1 << 20);
/// The category Auto Setup keeps the staff-facing channels in: #staff-chat and Staff Voice for
/// all staff, and the optional admin-chat and owner-chat with their own access (owner decision 2026-11-18).
pub const STAFF_CATEGORY: &str = "Staff";
/// The old name of the staff chat and voice category (11-17 to 11-18): still recognised, and
/// renamed to [`STAFF_CATEGORY`] while a server has no Staff category.
pub const STAFF_CHAT_CATEGORY: &str = "Staff Chat";
/// Connect and Speak, for Staff Voice.
pub const VOICE_TALK: u64 = (1 << 20) | (1 << 21);

/// The staff roles that need channel access: alive, and without Administrator (those see every
/// channel already). The Overview row and every fix use this one list.
pub fn live_staff(staff: &[u64], roles: &[RoleImg]) -> Vec<u64> {
    staff
        .iter()
        .copied()
        .filter(|id| {
            roles
                .iter()
                .any(|r| r.id == *id && r.permissions & ADMINISTRATOR == 0)
        })
        .collect()
}

pub const ADMINISTRATOR: u64 = 1 << 3;

/// The overwrite of `target` on `c` with the `allow` bits added that it neither allows nor
/// denies yet; None when nothing is missing.
pub fn with_allow(c: &ChannelImg, target: u64, allow: u64) -> Option<OverwriteImg> {
    let o = role_overwrite(c, target);
    let add = allow & !(o.allow | o.deny);
    (add != 0).then_some(OverwriteImg {
        allow: o.allow | add,
        ..o
    })
}

/// Each change [`staff_access`] makes, as (channel, overwrite): every staff role gets `allow`
/// on the bot's Logs (View, History) and Staff (also Send) categories, their synced channels and
/// the log channels in them. The Admin-only and Owner-only chats keep their own access.
pub fn staff_plan(chans: &[ChannelImg], staff: &[u64], logs: &[u64]) -> Vec<(u64, OverwriteImg)> {
    let mut out = vec![];
    for (name, allow) in [
        (LOGS_CATEGORY, VIEW | HISTORY),
        (STAFF_CATEGORY, VIEW | SEND | HISTORY | VOICE_TALK),
        (STAFF_CHAT_CATEGORY, VIEW | SEND | HISTORY | VOICE_TALK),
    ] {
        for cat in chans
            .iter()
            .filter(|c| c.kind == CATEGORY && c.name == name)
        {
            let synced = synced_children(chans, cat);
            let inside = chans.iter().filter(|c| {
                synced.iter().any(|s| s.id == c.id)
                    || (c.parent == Some(cat.id) && logs.contains(&c.id))
            });
            for c in std::iter::once(cat).chain(inside) {
                out.extend(
                    staff
                        .iter()
                        .filter_map(|&r| with_allow(c, r, allow))
                        .map(|o| (c.id, o)),
                );
            }
        }
    }
    out
}

/// The Overview row when a staff role cannot use the Logs or Staff category (or an old Staff Chat one), or a
/// synced or log channel in it ([`staff_plan`]). Its Fix runs [`staff_access`].
pub fn staff_access_check(chans: &[ChannelImg], staff: &[u64], logs: &[u64]) -> Option<Check> {
    let mut ids: Vec<u64> = staff_plan(chans, staff, logs)
        .into_iter()
        .map(|(c, _)| c)
        .collect();
    ids.dedup();
    let names: Vec<String> = ids
        .iter()
        .filter_map(|id| chans.iter().find(|c| c.id == *id))
        .map(|c| match c.kind {
            CATEGORY => format!("category {}", c.name),
            _ => format!("#{}", c.name),
        })
        .collect();
    (!names.is_empty()).then(|| Check {
        id: "staff_access".into(),
        severity: brim_antinuke::security::Severity::Warn,
        title: "Staff cannot use their channels",
        detail: format!(
            "Some staff roles cannot see or use: {}. The fix only adds access for the staff roles.",
            names.join(", ")
        ),
        fix: Some(brim_antinuke::security::Fix {
            label: "Fix",
            role_id: None,
            channel_id: None,
            setting: Some(STAFF_ACCESS),
            move_under_bot: false,
        }),
        steps: vec![],
    })
}

/// Fix setting for [`staff_access_check`].
pub const STAFF_ACCESS: &str = "staff_access";
