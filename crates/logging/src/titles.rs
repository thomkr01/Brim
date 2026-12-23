//! The title a log is shown with: the area first, then what happened ("Voice: Member moved").
//!
//! The code builds each log with its old title, and that title is also the log's identity: it picks
//! the entry on the Bot messages page (`botmsg::log_type_key`) and the saved key. So the old title
//! stays in the code, and this table is the one place that turns it into the shown title when the
//! log is sent and in the editor. The area comes from the log's group ([`area`]); a row names only
//! the action. A title a server's own edit changed is never touched: only a title that still is
//! the built one is replaced.

use twilight_model::channel::message::Embed;

/// The area a group's logs start with.
pub fn area(group: &str) -> Option<&'static str> {
    Some(match group {
        "message" => "Message",
        "member" => "Member",
        "role" => "Role",
        "channel" => "Channel",
        "server" | "config_changes" => "Server",
        "invite" => "Invite",
        "webhook" => "Webhook",
        "emoji" => "Emoji",
        "sticker" => "Sticker",
        "scheduled_event" => "Event",
        "thread" => "Thread",
        "report" => "Report",
        "auto_mod" => "Automod",
        "auto_mod_rule" => "Discord AutoMod",
        "verification" => "Verification",
        "join_gate" => "Join Gate",
        "mod_command" => "Moderation",
        "appeal" => "Appeal",
        "voice" | "temp_voice" => "Voice",
        "giveaway" => "Giveaway",
        "poll" => "Poll",
        "user" => "User",
        "ticket" => "Ticket",
        _ => return None,
    })
}

/// Rows of (group, built title, action). The shown title is `<area>: <action>`, sentence case.
/// A row in `AREA_OVER` names another area for its title.
pub const ACTIONS: &[(&str, &str, &str)] = &[
    ("message", "Message Edited", "Edited"),
    ("message", "Message Deleted", "Deleted"),
    ("message", "Message Delete Bulk", "Bulk deleted"),
    ("message", "Message Pin", "Pinned"),
    ("message", "Message Unpin", "Unpinned"),
    ("message", "Poll Deleted", "Poll deleted"),
    ("message", "Message Published", "Published"),
    ("member", "Member Join", "Joined"),
    ("member", "Member Leave", "Left"),
    ("member", "Member Kick", "Kicked"),
    ("member", "Member Prune", "Pruned"),
    ("member", "Member Ban Add", "Banned"),
    ("member", "Member Ban Remove", "Unbanned"),
    ("member", "Member Update", "Updated"),
    ("member", "Member Role Update", "Roles updated"),
    ("member", "Member Move", "Member moved"),
    ("member", "Member Disconnect", "Member disconnected"),
    ("member", "Bot Add", "Bot added"),
    ("member", "Member Renamed", "Renamed"),
    ("member", "Invite Used", "Invite used"),
    ("member", "App Remove", "App removed"),
    ("member", "Timeout Ended", "Timeout ended"),
    ("role", "Role Create", "Created"),
    ("role", "Role Update", "Updated"),
    ("role", "Role Delete", "Deleted"),
    ("channel", "Channel Create", "Created"),
    ("channel", "Channel Update", "Updated"),
    ("channel", "Channel Delete", "Deleted"),
    ("channel", "Channel Overwrite Create", "Overwrite created"),
    ("channel", "Channel Overwrite Update", "Overwrite updated"),
    ("channel", "Channel Overwrite Delete", "Overwrite deleted"),
    ("channel", "Stage Start", "Stage started"),
    ("channel", "Stage Update", "Stage updated"),
    ("channel", "Stage End", "Stage ended"),
    ("server", "Guild Update", "Updated"),
    ("server", "Log Channel Deleted", "Log channel deleted"),
    ("server", "Backup Created", "Backup created"),
    ("server", "Backup Loaded", "Backup loaded"),
    ("server", "Backup Not Loaded", "Backup not loaded"),
    ("server", "Layout Loaded", "Layout loaded"),
    ("server", "Layout Not Loaded", "Layout not loaded"),
    ("server", "Actions Reverted", "Actions reverted"),
    (
        "server",
        "Actions Partly Reverted",
        "Actions partly reverted",
    ),
    (
        "server",
        "Scheduled Action Failed",
        "Scheduled action failed",
    ),
    (
        "server",
        "Scheduled Action Dropped",
        "Scheduled action dropped",
    ),
    ("server", "Lock Incomplete", "Lock incomplete"),
    ("server", "Unlock Incomplete", "Unlock incomplete"),
    (
        "server",
        "App Command Permission Update",
        "App command permissions updated",
    ),
    ("server", "Boost Level Changed", "Boost level changed"),
    (
        "config_changes",
        "Configuration Changed",
        "Configuration changed",
    ),
    ("invite", "Invite Create", "Created"),
    ("invite", "Invite Update", "Updated"),
    ("invite", "Invite Delete", "Deleted"),
    ("webhook", "Webhook Create", "Created"),
    ("webhook", "Webhook Update", "Updated"),
    ("webhook", "Webhook Delete", "Deleted"),
    (
        "webhook",
        "Message Builder Webhook Deleted",
        "Custom message webhook deleted",
    ),
    ("webhook", "Feed Webhook Deleted", "Feed webhook deleted"),
    ("webhook", "Feed Webhook Moved", "Feed webhook moved"),
    ("webhook", "Feed Broken", "Feed broken"),
    ("webhook", "Feed Items Skipped", "Feed items skipped"),
    ("webhook", "Feed Connected", "Feed connected"),
    ("emoji", "Emoji Create", "Created"),
    ("emoji", "Emoji Update", "Updated"),
    ("emoji", "Emoji Delete", "Deleted"),
    ("sticker", "Sticker Create", "Created"),
    ("sticker", "Sticker Update", "Updated"),
    ("sticker", "Sticker Delete", "Deleted"),
    ("scheduled_event", "Guild Scheduled Event Create", "Created"),
    ("scheduled_event", "Guild Scheduled Event Update", "Updated"),
    ("scheduled_event", "Guild Scheduled Event Delete", "Deleted"),
    ("scheduled_event", "Event Subscribed", "Member subscribed"),
    (
        "scheduled_event",
        "Event Unsubscribed",
        "Member unsubscribed",
    ),
    ("thread", "Thread Create", "Created"),
    ("thread", "Thread Update", "Updated"),
    ("thread", "Thread Delete", "Deleted"),
    (
        "thread",
        "Thread Archived Automatically",
        "Archived automatically",
    ),
    ("report", "Discord AutoMod Report", "Discord AutoMod report"),
    ("report", "Message reported", "Message reported"),
    (
        "auto_mod",
        "Discord AutoMod Report",
        "Discord AutoMod report",
    ),
    (
        "auto_mod",
        "Discord AutoMod Rule Approved",
        "Discord rule approved",
    ),
    (
        "auto_mod",
        "Discord AutoMod Rule Not Approved",
        "Discord rule not approved",
    ),
    (
        "auto_mod",
        "Discord AutoMod Rule Changed Without A Permit",
        "Discord rule changed without a permit",
    ),
    (
        "auto_mod",
        "Discord AutoMod Exemptions Cut",
        "Discord exemptions cut",
    ),
    (
        "auto_mod",
        "Discord AutoMod Sync Failed",
        "Discord sync failed",
    ),
    ("auto_mod", "Warn Action", "Warn action"),
    ("auto_mod", "Automod Action Failed", "Action failed"),
    ("auto_mod", "Auto Slowmode On", "Auto slowmode on"),
    ("auto_mod", "Auto Slowmode Off", "Auto slowmode off"),
    ("auto_mod", "Auto Slowmode Failed", "Auto slowmode failed"),
    (
        "auto_mod",
        "Auto Slowmode Off Failed",
        "Auto slowmode off failed",
    ),
    ("auto_mod", "NSFW Image Found", "NSFW image found"),
    ("auto_mod", "Webhooks Deleted", "Webhooks deleted"),
    ("auto_mod", "Feed Post Blocked", "Feed post blocked"),
    ("auto_mod", "Automod (test mode)", "Test mode"),
    ("join_gate", "Join Gate (test mode)", "Test mode"),
    (
        "auto_mod",
        "Golden channel (test mode)",
        "Golden channel (test mode)",
    ),
    (
        "auto_mod",
        "Golden channel action failed",
        "Golden channel action failed",
    ),
    (
        "auto_mod_rule",
        "Discord AutoMod Rule Created",
        "Rule created",
    ),
    (
        "auto_mod_rule",
        "Discord AutoMod Rule Updated",
        "Rule updated",
    ),
    (
        "auto_mod_rule",
        "Discord AutoMod Rule Deleted",
        "Rule deleted",
    ),
    (
        "verification",
        "Verification Channel Not Saved",
        "Channel not saved",
    ),
    (
        "verification",
        "Possible Alt Account",
        "Possible alt account",
    ),
    ("verification", "Verification Blocked", "Blocked"),
    ("mod_command", "Raider List match", "Raider List match"),
    (
        "mod_command",
        "Raider List removal failed",
        "Raider List removal failed",
    ),
    ("mod_command", "Case Deleted", "Case deleted"),
    ("mod_command", "Old Cases Removed", "Old cases removed"),
    ("mod_command", "Case Updated", "Case updated"),
    ("mod_command", "Case Proof Added", "Case proof added"),
    ("mod_command", "Case Proof Removed", "Case proof removed"),
    ("mod_command", "Note Added", "Note added"),
    ("mod_command", "Note Modified", "Note modified"),
    ("mod_command", "Note Removed", "Note removed"),
    ("mod_command", "Notes Swept", "Notes swept"),
    (
        "mod_command",
        "Dashboard Action Not Done",
        "Dashboard action not done",
    ),
    ("mod_command", "Server Locked", "Server locked"),
    ("mod_command", "Server Unlocked", "Server unlocked"),
    ("appeal", "Appeal Not Accepted", "Not accepted"),
    ("appeal", "Appeal sent", "Sent"),
    ("voice", "Voice Join", "Member joined"),
    ("voice", "Voice Leave", "Member left"),
    ("voice", "Voice Move", "Member switched channel"),
    (
        "temp_voice",
        "Temporary Channel Made",
        "Temporary channel made",
    ),
    (
        "temp_voice",
        "Temporary Channel Removed",
        "Temporary channel removed",
    ),
    (
        "temp_voice",
        "Temporary Channel Not Made",
        "Temporary channel not made",
    ),
    (
        "temp_voice",
        "Temporary Channel Member Removed",
        "Temporary channel member removed",
    ),
    ("giveaway", "Giveaway Started", "Started"),
    ("giveaway", "Giveaway Ended", "Ended"),
    ("giveaway", "Giveaway Cancelled", "Cancelled"),
    ("giveaway", "Giveaway Rerolled", "Rerolled"),
    ("giveaway", "Giveaway Edited", "Edited"),
    ("giveaway", "Giveaway Message Problem", "Message problem"),
    ("poll", "Poll Created", "Created"),
    ("poll", "Poll Ended", "Ended"),
    ("user", "User Avatar Changed", "Avatar changed"),
    ("user", "User Name Changed", "Name changed"),
    ("ticket", "New Ticket", "Opened"),
    ("ticket", "Ticket Closed", "Closed"),
    ("ticket", "Ticket Updated", "Updated"),
];

/// Built titles whose shown title starts with another area than their group's: moving or
/// disconnecting a member happens in voice, so it leads with "Voice".
const AREA_OVER: &[(&str, &str)] = &[("Member Move", "Voice"), ("Member Disconnect", "Voice")];

/// Built titles that stay as they are, each with the reason. Security logs already start with
/// their area, and a title with a name in it is no fixed title.
pub const KEPT: &[&str] = &[
    // The area is the whole title.
    "Verification",
    "Join Gate",
];

/// The title `built` is shown with when a log of `group` (`log.<group>` or `<group>`) is sent, or
/// `None` when it stays.
pub fn shown(group: &str, built: &str) -> Option<String> {
    let group = group.strip_prefix("log.").unwrap_or(group);
    let (_, _, action) = ACTIONS
        .iter()
        .find(|(g, t, _)| *g == group && *t == built)?;
    let over = AREA_OVER.iter().find(|(t, _)| *t == built).map(|o| o.1);
    Some(format!("{}: {action}", over.or_else(|| area(group))?))
}

/// Sets the shown title on `out`, the log as it is about to be sent, when its title still is the one
/// the code built (`built`): the built log itself, or a saved copy whose `{title}` was filled with
/// it. A title the server's own edit wrote is left alone.
pub fn retitle(group: &str, built: &Embed, out: &mut Embed) {
    if out.title.is_some() && out.title == built.title {
        if let Some(t) = shown(group, built.title.as_deref().unwrap_or_default()) {
            out.title = Some(t);
        }
    }
}

/// For tests: whether an entry's default title `got` reads as the log the code built: the built
/// title itself (the entry's `{title}`) or the title it is shown with (a title written out).
pub fn reads_as_built(key: &str, got: Option<&str>, built: Option<&str>) -> bool {
    let group = key.strip_prefix("log.").and_then(|r| r.split('.').next());
    got == built || got.map(String::from) == group.zip(built).and_then(|(g, b)| shown(g, b))
}

/// Whether a title of a log type has a shown title or is kept as it is (the test below keeps every
/// type decided).
pub fn decided(group: &str, built: &str) -> bool {
    shown(group, built).is_some() || KEPT.contains(&built)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::botmsg::LOG_TYPES;

    #[test]
    fn every_log_type_has_a_decided_title() {
        let missing: Vec<String> = LOG_TYPES
            .iter()
            .flat_map(|(g, titles)| titles.iter().map(move |t| (g, t)))
            .filter(|(g, t)| !decided(g, t))
            .map(|(g, t)| format!("{g}: {t}"))
            .collect();
        assert!(missing.is_empty(), "no shown title: {missing:?}");
    }

    #[test]
    fn every_row_belongs_to_a_known_area_and_reads_in_sentence_case() {
        let mut seen = std::collections::HashSet::new();
        for (g, built, action) in ACTIONS {
            assert!(area(g).is_some(), "{g} has no area");
            assert!(seen.insert((g, built)), "{g}: {built} twice");
            assert!(action.chars().next().unwrap().is_uppercase(), "{action}");
            let shown = shown(g, built).unwrap();
            assert_eq!(shown.matches(": ").count(), 1, "{shown}");
        }
    }

    #[test]
    fn shown_titles_are_unique_per_group() {
        let mut seen = std::collections::HashMap::new();
        for (g, built, _) in ACTIONS {
            let s = shown(g, built).unwrap();
            if let Some(other) = seen.insert((g, s.clone()), built) {
                panic!("{g}: {other} and {built} both show {s}");
            }
        }
    }

    #[test]
    fn the_owners_example_reads_as_asked() {
        assert_eq!(
            shown("log.member", "Member Move").unwrap(),
            "Voice: Member moved"
        );
        assert_eq!(shown("log.role", "Role Create").unwrap(), "Role: Created");
        assert_eq!(shown("log.role", "Role Created!"), None);
    }
}
