//! The graph cards of the statistics pages: what a card is, the topics it can show, which graph
//! fits which choice, and the premade cards. Code only: nothing here is stored or drawn.

/// How the counts of a topic are shown.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Shown {
    /// One series: everything of the topic added up.
    Sum,
    /// One series per cause (`feature`) or, when the card has a cause, per kind.
    Split,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Graph {
    #[default]
    Bars,
    Line,
    Pie,
}

/// The ranges the API knows, in the order a picker shows them.
pub const RANGES: [&str; 6] = ["24h", "7d", "30d", "90d", "365d", "all"];

/// A topic: one kind or a group of kinds. `levels` kinds are values at a moment (members now),
/// not sums, so they cannot be split and only draw as a line.
pub struct Topic {
    pub id: &'static str,
    pub name: &'static str,
    pub kinds: &'static [&'static str],
    pub levels: bool,
    pub owner_only: bool,
}

const fn t(id: &'static str, name: &'static str, kinds: &'static [&'static str]) -> Topic {
    Topic {
        id,
        name,
        kinds,
        levels: false,
        owner_only: false,
    }
}

const fn level(id: &'static str, name: &'static str, kinds: &'static [&'static str]) -> Topic {
    Topic {
        id,
        name,
        kinds,
        levels: true,
        owner_only: false,
    }
}

const MODERATION: &[&str] = &["ban", "kick", "timeout", "warn"];
const RAIDS: &[&str] = &["raid", "raid_caught", "raid_stopped", "lockdown", "unlock"];
const NUKE: &[&str] = &["nuke", "nuke_blocked", "revert", "containment"];
const VERIFY: &[&str] = &[
    "verify_started",
    "verify_passed",
    "verify_failed",
    "verify_timed_out",
];
const GIVEAWAYS: &[&str] = &[
    "giveaway_started",
    "giveaway_ended",
    "giveaway_cancelled",
    "giveaway_claimed",
    "giveaway_unclaimed",
    "giveaway_reroll",
    "giveaway_redraw_winners",
    "giveaway_entrants",
    "giveaway_winners",
    "giveaway_option",
];
const FORMS: &[&str] = &[
    "form_created",
    "form_response",
    "form_edited",
    "form_accepted",
    "form_denied",
    "form_withdrawn",
];
const MEMBERS: &[&str] = &["member_join", "member_leave"];

impl Topic {
    /// The kinds a card of this topic keeps. Two parts of Brim count moderation under kinds of
    /// their own: an accepted appeal undoes, and the Raider List also quarantines.
    pub fn kinds_for(&self, cause: Option<&str>) -> &'static [&'static str] {
        match cause {
            Some("appeal") if self.id == "moderation" => &["unban", "untimeout"],
            Some("raider_list") if self.id == "moderation" => {
                &["ban", "kick", "timeout", "warn", "quarantine"]
            }
            _ => self.kinds,
        }
    }
}

/// The topic list. The groups come first (an empty `kinds` is "All actions": every kind that
/// is not a level), then every single kind.
pub const TOPICS: &[Topic] = &[
    t("all", "All actions", &[]),
    t("moderation", "Moderation", MODERATION),
    t("raids", "Raids and lockdowns", RAIDS),
    t("nuke", "Anti Nuke", NUKE),
    t("verification", "Verification", VERIFY),
    t("giveaways", "Giveaways", GIVEAWAYS),
    t("forms", "Forms", FORMS),
    t("role_picks", "Roles picked", &["role_picked"]),
    t("members", "Members joined and left", MEMBERS),
    t("ban", "Bans", &["ban"]),
    t("kick", "Kicks", &["kick"]),
    t("timeout", "Timeouts", &["timeout"]),
    t("warn", "Warns", &["warn"]),
    t("purged_messages", "Purged messages", &["purged_messages"]),
    t("catch", "Golden channel catches", &["catch"]),
    t("raid", "Raids", &["raid"]),
    t("raid_caught", "Accounts caught in raids", &["raid_caught"]),
    t("raid_stopped", "Raids stopped", &["raid_stopped"]),
    t("lockdown", "Lockdowns", &["lockdown"]),
    t("unlock", "Unlocks", &["unlock"]),
    t("panic_start", "Panic mode starts", &["panic_start"]),
    t("panic_end", "Panic mode ends", &["panic_end"]),
    t("nuke_one", "Nukes", &["nuke"]),
    t("containment", "Containments", &["containment"]),
    t("verify_failed", "Verification failed", &["verify_failed"]),
    t(
        "giveaway_option",
        "Giveaway options used",
        &["giveaway_option"],
    ),
    t("form_response", "Form responses", &["form_response"]),
    t("button_press", "Button presses", &["button_press"]),
    t(
        "temp_voice_made",
        "Temporary voice channels made",
        &["temp_voice_made"],
    ),
    level("members_total", "Members now", &["members_total"]),
    Topic {
        id: "servers",
        name: "Servers",
        kinds: &["servers_total", "servers_ever", "servers_active_30d"],
        levels: true,
        owner_only: true,
    },
    Topic {
        id: "server_moves",
        name: "Servers joined and left",
        kinds: &["server_join", "server_leave"],
        levels: false,
        owner_only: true,
    },
];

pub fn topic(id: &str) -> Option<&'static Topic> {
    TOPICS.iter().find(|t| t.id == id)
}

/// The graphs that make sense for a choice, first one is the default. A level only draws as a
/// line; a sum is over time (bars or a line); a split is parts of a whole (bars or a ring).
pub fn graphs_for(topic: &Topic, shown: Shown) -> &'static [Graph] {
    match (topic.levels, shown) {
        (true, _) => &[Graph::Line],
        (false, Shown::Sum) => &[Graph::Bars, Graph::Line],
        (false, Shown::Split) => &[Graph::Bars, Graph::Pie],
    }
}

/// A premade card: code, never stored. `cause` limits it to one cause (`feature`); with a cause
/// a split has one series per kind, without one a split has one series per cause.
pub struct Premade {
    pub id: &'static str,
    pub title: &'static str,
    pub topic: &'static str,
    pub cause: Option<&'static str>,
    pub shown: Shown,
    pub graph: Graph,
    pub range: &'static str,
}

const fn p(
    id: &'static str,
    title: &'static str,
    topic: &'static str,
    cause: Option<&'static str>,
    (shown, graph): (Shown, Graph),
    range: &'static str,
) -> Premade {
    Premade {
        id,
        title,
        topic,
        cause,
        shown,
        graph,
        range,
    }
}

use Graph::{Bars, Line, Pie};
use Shown::{Split, Sum};

/// Cards 1 to 27 of the plan (the server page set), in page order.
pub const PREMADE: &[Premade] = &[
    p(
        "all_actions",
        "All actions",
        "all",
        None,
        (Sum, Bars),
        "30d",
    ),
    p(
        "automod_types",
        "Auto Mod actions by type",
        "moderation",
        Some("automod"),
        (Split, Pie),
        "30d",
    ),
    p(
        "automod_time",
        "Auto Mod actions over time",
        "moderation",
        Some("automod"),
        (Split, Bars),
        "30d",
    ),
    p(
        "discord_automod",
        "Discord AutoMod actions",
        "moderation",
        Some("discord_automod"),
        (Split, Bars),
        "30d",
    ),
    p(
        "warn_points",
        "Warn points actions",
        "moderation",
        Some("warn_points"),
        (Split, Pie),
        "30d",
    ),
    p(
        "staff_types",
        "Staff actions by type",
        "moderation",
        Some("staff"),
        (Split, Pie),
        "30d",
    ),
    p(
        "bans_source",
        "Bans by source",
        "ban",
        None,
        (Split, Pie),
        "30d",
    ),
    p(
        "bans_source_time",
        "Bans over time by source",
        "ban",
        None,
        (Split, Bars),
        "30d",
    ),
    p(
        "timeouts_source",
        "Timeouts by source",
        "timeout",
        None,
        (Split, Pie),
        "30d",
    ),
    p(
        "purged_cause",
        "Purged messages by cause",
        "purged_messages",
        None,
        (Split, Bars),
        "30d",
    ),
    p(
        "appeals",
        "Appeals",
        "moderation",
        Some("appeal"),
        (Split, Bars),
        "90d",
    ),
    p(
        "joingate_types",
        "Join Gate actions by type",
        "moderation",
        Some("joingate"),
        (Split, Pie),
        "30d",
    ),
    p(
        "join_raid",
        "Join Raid",
        "raids",
        Some("join_raid"),
        (Split, Bars),
        "30d",
    ),
    p(
        "raider_list",
        "Raider List actions by type",
        "moderation",
        Some("raider_list"),
        (Split, Pie),
        "30d",
    ),
    p(
        "catch",
        "Golden channel catches",
        "catch",
        None,
        (Sum, Bars),
        "30d",
    ),
    p(
        "verify_funnel",
        "Verification funnel",
        "verification",
        None,
        (Split, Bars),
        "30d",
    ),
    p(
        "verify_reason",
        "Verification failed by reason",
        "verify_failed",
        None,
        (Split, Pie),
        "30d",
    ),
    p(
        "nuke_limit",
        "Anti Nuke containments by limit hit",
        "containment",
        None,
        (Split, Pie),
        "90d",
    ),
    p(
        "nuke_time",
        "Anti Nuke over time",
        "nuke",
        None,
        (Split, Bars),
        "90d",
    ),
    p(
        "lockdown_cause",
        "Lockdowns by cause",
        "lockdown",
        None,
        (Split, Pie),
        "90d",
    ),
    p(
        "panic_cause",
        "Panic mode starts by cause",
        "panic_start",
        None,
        (Split, Bars),
        "90d",
    ),
    p(
        "giveaways",
        "Giveaways",
        "giveaways",
        None,
        (Split, Bars),
        "30d",
    ),
    p(
        "giveaway_options",
        "Giveaway options used",
        "giveaway_option",
        None,
        (Split, Pie),
        "90d",
    ),
    p(
        "forms",
        "Forms",
        "forms",
        None,
        (Split, Bars),
        "30d",
    ),
    p(
        "form_via",
        "Form responses by way of answering",
        "form_response",
        None,
        (Split, Pie),
        "30d",
    ),
    p(
        "members_moves",
        "Members joined and left",
        "members",
        None,
        (Sum, Bars),
        "30d",
    ),
    p(
        "members_now",
        "Members now",
        "members_total",
        None,
        (Sum, Line),
        "90d",
    ),
];

/// The cards only the bot owner's page has (the cards above are there too, summed over all
/// servers), first on that page.
pub const OWNER_PREMADE: &[Premade] = &[
    p("servers", "Servers", "servers", None, (Sum, Line), "365d"),
    p(
        "server_moves",
        "Servers joined and left",
        "server_moves",
        None,
        (Split, Bars),
        "90d",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_owner_cards_fit_and_do_not_clash() {
        for c in OWNER_PREMADE {
            let tp = topic(c.topic).unwrap();
            assert!(tp.owner_only, "{}", c.id);
            assert!(graphs_for(tp, c.shown).contains(&c.graph), "{}", c.id);
            assert!(RANGES.contains(&c.range), "{}", c.id);
            assert!(PREMADE.iter().all(|p| p.id != c.id), "{}", c.id);
        }
    }

    #[test]
    fn ids_are_unique() {
        let mut a: Vec<_> = TOPICS.iter().map(|t| t.id).collect();
        a.sort_unstable();
        a.dedup();
        assert_eq!(a.len(), TOPICS.len());
        let mut a: Vec<_> = PREMADE.iter().map(|c| c.id).collect();
        a.sort_unstable();
        a.dedup();
        assert_eq!(a.len(), PREMADE.len());
    }

    #[test]
    fn there_are_27_premade_cards() {
        assert_eq!(PREMADE.len(), 27);
    }

    #[test]
    fn every_premade_names_a_topic_a_range_and_a_graph_that_fits() {
        for c in PREMADE {
            let tp = topic(c.topic).unwrap_or_else(|| panic!("{}: no topic {}", c.id, c.topic));
            assert!(RANGES.contains(&c.range), "{}", c.id);
            // A level has nothing to split: the card is a sum drawn as a line.
            assert!(!(tp.levels && c.shown == Shown::Split), "{}", c.id);
            assert!(graphs_for(tp, c.shown).contains(&c.graph), "{}", c.id);
            assert!(!tp.owner_only, "{}", c.id);
        }
    }

    #[test]
    fn a_cause_only_goes_with_a_split_by_kind() {
        // With a cause the series are the kinds, so a sum (one series) has no use for one, and
        // a ring needs at least two kinds to show.
        for c in PREMADE.iter().filter(|c| c.cause.is_some()) {
            assert_eq!(c.shown, Split, "{}", c.id);
            assert!(topic(c.topic).unwrap().kinds.len() > 1, "{}", c.id);
        }
    }

    #[test]
    fn kinds_are_named_once_and_in_shape() {
        for tp in TOPICS {
            for k in tp.kinds {
                assert!(
                    !k.is_empty()
                        && k.len() <= 40
                        && k.starts_with(|c: char| c.is_ascii_lowercase())
                        && k.chars()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                    "{k}"
                );
            }
            // Levels never mix with sums in one topic.
            let is_level = |k: &&str| {
                [
                    "members_total",
                    "servers_total",
                    "servers_ever",
                    "servers_active_30d",
                ]
                .contains(k)
            };
            assert!(
                tp.kinds.iter().all(|k| is_level(k) == tp.levels),
                "{}",
                tp.id
            );
        }
    }

    #[test]
    fn graphs_follow_the_choice() {
        let ban = topic("ban").unwrap();
        assert_eq!(graphs_for(ban, Sum), [Bars, Line]);
        assert_eq!(graphs_for(ban, Split), [Bars, Pie]);
        assert_eq!(graphs_for(topic("members_total").unwrap(), Sum), [Line]);
        assert_eq!(graphs_for(topic("servers").unwrap(), Split), [Line]);
    }
}
