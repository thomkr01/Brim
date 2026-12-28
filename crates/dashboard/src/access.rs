//! Who may see and edit a guild's dashboard. Discord's Manage Server is deliberately ignored (spec 3.1).

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    None,
    Viewer,
    Editor,
    Admin, // trusted admin
    Owner, // Discord owner or extra owner
}

/// Sections that need Admin + TOTP step-up (spec 2.5.5).
pub use brim_core::sections::SENSITIVE;

/// A core bar as the dashboard's level and step-up.
pub fn level_of_bar(b: brim_core::bars::Bar) -> (Level, bool) {
    use brim_core::bars::Need;
    let l = match b.need {
        Need::Editor => Level::Editor,
        Need::TrustedAdmin => Level::Admin,
        Need::Owner => Level::Owner,
    };
    (l, b.step_up)
}

/// Level and step-up any write to `section` needs (the one bar table, `brim_core::bars`).
pub fn write_bar(section: &str) -> (Level, bool) {
    level_of_bar(brim_core::bars::section(section))
}

/// Level and step-up changing `section` from `before` to `after` needs: turning a protection off
/// or making it weaker is Trusted Admin with 2FA (`brim_core::bars::change_in`).
pub fn change_bar(
    section: &str,
    before: &serde_json::Value,
    after: &serde_json::Value,
    config: &serde_json::Value,
) -> (Level, bool) {
    // A value that goes from empty to its default is no change: a page saves its defaults filled in.
    let before = crate::schema::defaults_kept(section, before, after);
    level_of_bar(brim_core::bars::change_in(section, &before, after, config))
}

/// `before` with each value filled in that is empty there and set to its default in `after`: a page
/// saves its defaults filled in, so that is no change (`schema::defaults_kept`, for every section).
pub fn with_defaults(before: &serde_json::Value, after: &serde_json::Value) -> serde_json::Value {
    let mut kept = before.clone();
    if let (Some(k), Some(a)) = (kept.as_object_mut(), after.as_object()) {
        for (name, v) in a {
            let b = k.get(name).cloned().unwrap_or_default();
            let filled = crate::schema::defaults_kept(name, &b, v);
            if filled != b {
                k.insert(name.clone(), filled);
            }
        }
    }
    kept
}

/// Level and step-up changing a whole config needs (the permits apart); Editor when nothing changes.
/// Every writer of a whole config (Overview Fix, rollback, import) asks this, so the same rule as
/// [`change_bar`] holds: a value that goes from empty to its default is no change.
pub fn config_bar(before: &serde_json::Value, after: &serde_json::Value) -> (Level, bool) {
    brim_core::bars::config(&with_defaults(before, after), after)
        .map_or((Level::Editor, false), level_of_bar)
}

pub const SECTIONS: &[&str] = &[
    "wizard",
    "whitelist",
    "antinuke",
    "panic",
    "backups",
    "automod",
    "filters",
    "discord_automod",
    "joingate",
    "joinraid",
    "verification",
    "tickets",
    "lockdown",
    "catch",
    "appeals",
    "misc",
    "logging",
    "raider_list",
    "giveaways",
    "reaction_roles",
    "retention",
    "commands",
    "modules",
    "voice",
    "sticky_roles",
    "greetings",
];

/// What a dashboard page shows the user: everything, a greyed-out read-only view, or nothing.
/// Only a hint for the UI; every API route still checks on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PageAccess {
    Full,
    Read,
    Hidden,
}

/// Page names as the UI routes them (`#/<guild>/<page>`).
pub const PAGES: &[&str] = &[
    "wizard",
    "overview",
    "misc",
    "permits",
    "logging",
    "backups",
    "channel_setup",
    "lockdown",
    "lockdown_settings",
    "appeal_list",
    "appeals",
    "appeal_blacklist",
    "automod",
    "filters",
    "discord_automod",
    "whitelist",
    "panic",
    "antinuke",
    "antinuke_filters",
    "quarantine",
    "joingate",
    "joingate_log",
    "verification_log",
    "not_alt",
    "joinraid",
    "raid_log",
    "verification",
    "cases",
    "mod_stats",
    "mod_settings",
    "stats",
    "raider_list",
    "raider_matches",
    "notes",
    "report_list",
    "report_blacklist",
    "tickets",
    "catch",
    "revert",
    "history",
    "embeds",
    "automation",
    "bot_messages",
    "feeds",
    "bot_profile",
    "rescue",
    "giveaways",
    "forms",
    "reaction_roles",
    "voice",
    "sticky_roles",
    "greetings",
];

/// Mirrors the checks of the routes each page calls (`api::staff`, `require`, `write_bar`).
pub fn page(page: &str, l: Level, perms: &[String]) -> PageAccess {
    use PageAccess::*;
    let has = |want: &[&str]| l >= Level::Admin || perms.iter().any(|p| want.contains(&p.as_str()));
    let need = |min: Level| if l >= min { Full } else { Read };
    if l == Level::None {
        return Hidden;
    }
    match page {
        // Before `has`, which lets every trusted admin through.
        "mod_stats" if mod_stats(l, perms) => Full,
        "mod_stats" => Hidden,
        // Every staff member sees the graphs, not greyed out; the page hides the buttons that change
        // them below Trusted Admin, and the routes (`stats.rs`) check it again.
        "stats" => Full,
        // The Automation list of Custom messages only reads; its rows link to the editor.
        "automation" => Full,
        "cases" | "raid_log" | "joingate_log" | "verification_log" | "not_alt"
            if has(&["cases"]) =>
        {
            Full
        }
        "notes" if has(&["notes_manage"]) => Full,
        "notes" if has(&["notes_view"]) => Read,
        "report_list" | "report_blacklist" if has(&["reports"]) => Full,
        "appeal_list" | "appeal_blacklist" if has(&["appeals"]) => Full,
        // The list and every action need Manage Giveaways (`giveaways::staff`).
        "giveaways" if has(&["giveaways"]) => Full,
        // The list and every action need Manage Forms (`forms::staff`).
        "forms" if has(&["forms"]) => Full,
        // The list needs Quarantine; Release asks the bot, which checks the permit again.
        "quarantine" if has(&["quarantine"]) => Full,
        "cases" | "raid_log" | "joingate_log" | "verification_log" | "not_alt" | "notes"
        | "report_list" | "report_blacklist" | "appeal_list" | "appeal_blacklist" | "giveaways"
        | "forms" | "quarantine" => Hidden,
        "rescue" if l < Level::Owner => Hidden,
        // Owners and Extra Owners (`profile::guard`).
        "bot_profile" if l < Level::Owner => Hidden,
        "bot_profile" => Full,
        // Trusted admins see the settings read-only (`write_bar`) and the matches in full.
        "raider_list" | "raider_matches" if l < Level::Admin => Hidden,
        "raider_matches" => Full,
        "revert" if l < Level::Editor => Hidden,
        // Pages whose buttons are mostly for reading; the server refuses the few writes.
        "overview" | "history" | "backups" => Full,
        // Owner decision 2026-11-11: only owners change channels; trusted admins may look.
        // Below Trusted Admin, the Edit in Discord card only (`discord_edit::who`).
        "channel_setup" if l < Level::Admin && has(&[brim_core::discord_edit::PERM]) => Read,
        "channel_setup" if l < Level::Admin => Hidden,
        "channel_setup" => need(Level::Owner),
        // Lock, unlock and the member update are the page; a viewer only watches.
        "lockdown" => need(Level::Editor),
        "permits" | "revert" | "bot_messages" | "feeds" => need(Level::Admin),
        // Staff posts: the list itself is refused below Trusted Admin (`reaction_roles::staff`).
        "reaction_roles" if l < Level::Admin => Hidden,
        "antinuke" | "antinuke_filters" => need(write_bar("antinuke").0),
        "panic" => need(write_bar("panic").0),
        "mod_settings" => need(write_bar("misc").0),
        "appeals" => need(write_bar("appeals").0),
        // A protection with no on switch: every change weakens it, so below its bar it is read-only.
        "lockdown_settings" => need(protection_bar("lockdown")),
        "logging" => need(protection_bar("logging")),
        s if SECTIONS.contains(&s) => need(write_bar(s).0),
        _ => need(Level::Editor),
    }
}

/// The lowest level that may change `page` with no extra permit: what a read-only page names as
/// the level that may change it. From [`page`] itself, so the two never disagree.
pub fn need(page_key: &str) -> Level {
    [Level::Viewer, Level::Editor, Level::Admin]
        .into_iter()
        .find(|l| page(page_key, *l, &[]) == PageAccess::Full)
        .unwrap_or(Level::Owner)
}

/// The protections with no on switch (no `enabled` field at any depth): below their off bar a
/// user may change nothing there (`brim_core::bars::only_turns_on`), so their pages are read-only.
/// The others may still be turned on.
pub const NO_ON_SWITCH: &[&str] = &["logging", "lockdown"];

/// The level that may change a protection without an on switch at all (any change weakens it).
fn protection_bar(section: &str) -> Level {
    let (bar, _) = level_of_bar(brim_core::bars::change(
        section,
        &serde_json::json!({}),
        &serde_json::json!({"changed": true}),
    ));
    bar.max(write_bar(section).0)
}

/// For a protection section this user may change: the level that may turn it off or make it
/// weaker, when the user is below it (`brim_core::bars::change`). Such a user may only turn it on.
pub fn weaker(section: &str, l: Level) -> Option<Level> {
    if !brim_core::bars::PROTECTIONS.contains(&section)
        || NO_ON_SWITCH.contains(&section)
        || l < write_bar(section).0
    {
        return None;
    }
    let on = serde_json::json!({"enabled": true});
    let off = serde_json::json!({"enabled": false});
    let (bar, _) = level_of_bar(brim_core::bars::change(section, &on, &off));
    (l < bar).then_some(bar)
}

/// Moderator stats show what colleagues did: owners, and roles an owner gave View Staff Activity (owner decision 2026-11-11).
pub fn mod_stats(l: Level, perms: &[String]) -> bool {
    l == Level::Owner || (l > Level::None && perms.iter().any(|p| p == "mod_stats"))
}

/// Whether a bot command needing `perm` is open to the user, as the bot's `commands` list decides.
pub fn command(perm: &str, l: Level, perms: &[String]) -> bool {
    let custom = brim_core::permits::Level::Custom {
        rank: 0,
        perms: perms.to_vec(),
        whitelist: vec![],
        limits: Default::default(),
    };
    match perm {
        "" => true,
        "*" => l > Level::None,
        "owner" => l == Level::Owner,
        "immune" => l >= Level::Admin,
        p => l >= Level::Admin || custom.has(p),
    }
}

pub struct Facts<'a> {
    pub discord_owner: bool,
    pub extra_owner: bool,
    pub trusted_admin: bool,
    /// perms of the permit the user is listed in by user id
    pub permit_perms: &'a [String],
}

pub fn level(f: &Facts) -> Level {
    if f.discord_owner || f.extra_owner {
        Level::Owner
    } else if f.trusted_admin {
        Level::Admin
    } else if f.permit_perms.iter().any(|p| p == "dashboard_edit") {
        Level::Editor
    } else if f.permit_perms.iter().any(|p| p == "dashboard_view") {
        Level::Viewer
    } else {
        Level::None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_follow_permits() {
        let p = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(page("cases", Level::Viewer, &[]), PageAccess::Hidden);
        assert_eq!(
            page("cases", Level::Viewer, &p(&["cases"])),
            PageAccess::Full
        );
        assert_eq!(
            page("notes", Level::Viewer, &p(&["notes_view"])),
            PageAccess::Read
        );
        assert_eq!(page("automod", Level::Viewer, &[]), PageAccess::Read);
        assert_eq!(page("lockdown", Level::Viewer, &[]), PageAccess::Read);
        // Edit in Discord: the permit shows Channel Setup (its card) below Trusted Admin.
        assert_eq!(
            page("channel_setup", Level::Editor, &[]),
            PageAccess::Hidden
        );
        assert_eq!(
            page("channel_setup", Level::Editor, &p(&["edit_in_discord"])),
            PageAccess::Read
        );
        assert_eq!(page("channel_setup", Level::Admin, &[]), PageAccess::Read);
        assert_eq!(page("lockdown", Level::Editor, &[]), PageAccess::Full);
        assert_eq!(page("automod", Level::Editor, &[]), PageAccess::Full);
        assert_eq!(page("antinuke", Level::Admin, &[]), PageAccess::Read);
        assert_eq!(page("misc", Level::Admin, &[]), PageAccess::Read);
        assert_eq!(page("permits", Level::Editor, &[]), PageAccess::Read);
        assert_eq!(
            page("reaction_roles", Level::Editor, &[]),
            PageAccess::Hidden
        );
        assert_eq!(page("reaction_roles", Level::Admin, &[]), PageAccess::Full);
        assert_eq!(page("rescue", Level::Admin, &[]), PageAccess::Hidden);
        assert_eq!(page("cases", Level::Admin, &[]), PageAccess::Full);
        assert_eq!(page("giveaways", Level::Editor, &[]), PageAccess::Hidden);
        assert_eq!(
            page("giveaways", Level::Viewer, &p(&["giveaways"])),
            PageAccess::Full
        );
        assert_eq!(page("giveaways", Level::Admin, &[]), PageAccess::Full);
        assert_eq!(page("forms", Level::Editor, &[]), PageAccess::Hidden);
        assert_eq!(
            page("forms", Level::Viewer, &p(&["forms"])),
            PageAccess::Full
        );
        assert_eq!(page("forms", Level::Admin, &[]), PageAccess::Full);
        for l in [Level::Viewer, Level::Editor, Level::Admin] {
            assert_eq!(page("mod_stats", l, &p(&["cases"])), PageAccess::Hidden);
            assert_eq!(page("mod_stats", l, &p(&["mod_stats"])), PageAccess::Full);
        }
        assert_eq!(
            page("mod_stats", Level::None, &p(&["mod_stats"])),
            PageAccess::Hidden
        );
        assert_eq!(page("mod_stats", Level::Owner, &[]), PageAccess::Full);
        assert_eq!(page("stats", Level::Viewer, &[]), PageAccess::Full);
        assert_eq!(page("stats", Level::None, &[]), PageAccess::Hidden);
        assert_eq!(
            page("channel_setup", Level::Editor, &[]),
            PageAccess::Hidden
        );
        assert_eq!(page("channel_setup", Level::Admin, &[]), PageAccess::Read);
        assert_eq!(page("raider_list", Level::Editor, &[]), PageAccess::Hidden);
        assert_eq!(write_bar("modules"), (Level::Admin, true));
        assert_eq!(page("raider_list", Level::Admin, &[]), PageAccess::Read);
        assert_eq!(page("raider_matches", Level::Admin, &[]), PageAccess::Full);
        assert!(PAGES
            .iter()
            .all(|s| page(s, Level::Owner, &[]) == PageAccess::Full));
        assert!(PAGES
            .iter()
            .all(|s| page(s, Level::None, &[]) == PageAccess::Hidden));
    }

    #[test]
    fn need_names_the_level_that_may_change_a_page() {
        assert_eq!(need("automod"), Level::Editor);
        assert_eq!(need("permits"), Level::Admin);
        assert_eq!(need("antinuke"), Level::Owner);
        assert_eq!(need("channel_setup"), Level::Owner);
        assert_eq!(need("stats"), Level::Viewer);
        // The level it names really changes the page, and the one below it does not.
        for p in PAGES {
            let l = need(p);
            assert_eq!(page(p, l, &[]), PageAccess::Full, "{p}");
        }
    }

    /// The Overview Fix, a rollback and an import write a whole config: a value that goes from
    /// empty to its default is no change there either, and every real change keeps its bar.
    #[test]
    fn a_whole_config_write_keeps_the_editor_bar_for_defaults() {
        use serde_json::json;
        let now = json!({"automod": {"enabled": false}});
        let on = json!({"automod": {"enabled": true, "heat": {"max": 100.0}}});
        assert_eq!(config_bar(&now, &on), (Level::Editor, false));
        assert_eq!(
            change_bar("automod", &now["automod"], &on["automod"], &now),
            (Level::Editor, false)
        );
        let weaker = json!({"automod": {"enabled": true, "heat": {"max": 1000.0}}});
        assert_eq!(config_bar(&now, &weaker), (Level::Admin, true));
        let off = json!({"automod": {"enabled": false, "heat": {"max": 100.0}}});
        assert_eq!(config_bar(&on, &off), (Level::Admin, true));
        // A section that is not there before or after stays no change.
        assert_eq!(
            config_bar(&json!({}), &json!({"automod": null})),
            (Level::Editor, false)
        );
    }

    #[test]
    fn below_the_off_bar_a_protection_only_turns_on() {
        assert_eq!(weaker("automod", Level::Editor), Some(Level::Admin));
        assert_eq!(weaker("automod", Level::Admin), None);
        assert_eq!(weaker("automod", Level::Viewer), None);
        assert_eq!(weaker("tickets", Level::Editor), None);
        // No on switch: read-only below the bar, and no "may turn it on" note.
        assert_eq!(weaker("logging", Level::Editor), None);
        assert_eq!(page("logging", Level::Editor, &[]), PageAccess::Read);
        assert_eq!(
            page("lockdown_settings", Level::Editor, &[]),
            PageAccess::Read
        );
        assert_eq!(
            page("lockdown_settings", Level::Admin, &[]),
            PageAccess::Full
        );
        // The Automation list only reads: open to every level.
        assert_eq!(page("automation", Level::Viewer, &[]), PageAccess::Full);
    }

    #[test]
    fn no_on_switch_lists_the_protections_without_an_enabled_field() {
        for s in crate::schema::schema() {
            let Some(sec) = s["name"]
                .as_str()
                .filter(|n| brim_core::bars::PROTECTIONS.contains(n))
            else {
                continue;
            };
            let fields = s["fields"].as_array().cloned().unwrap_or_default();
            if fields.is_empty() {
                continue;
            }
            let has = fields.iter().any(|f| {
                f["path"]
                    .as_str()
                    .is_some_and(|p| p == "enabled" || p.ends_with(".enabled"))
            });
            assert_eq!(has, !NO_ON_SWITCH.contains(&sec), "{sec}");
        }
    }

    #[test]
    fn every_section_has_a_write_bar() {
        for s in SECTIONS {
            let (min, step_up) = write_bar(s);
            if SENSITIVE.contains(s) {
                assert!(step_up && min >= Level::Admin, "{s}");
            }
            assert!(min >= Level::Editor, "{s}");
        }
        assert!(SENSITIVE.iter().all(|s| SECTIONS.contains(s)));
        // A viewer can never write, and an editor never touches anti-nuke.
        assert!(Level::Viewer < write_bar("misc").0 && Level::Editor < write_bar("antinuke").0);
        assert_eq!(write_bar("misc"), (Level::Owner, true));
    }

    #[test]
    fn levels() {
        let perms = |p: &[&str]| p.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let l = |o, e, t, p: &[&str]| {
            level(&Facts {
                discord_owner: o,
                extra_owner: e,
                trusted_admin: t,
                permit_perms: &perms(p),
            })
        };
        assert_eq!(l(true, false, false, &[]), Level::Owner);
        assert_eq!(l(false, true, false, &[]), Level::Owner);
        assert_eq!(l(false, false, true, &[]), Level::Admin);
        assert_eq!(
            l(
                false,
                false,
                false,
                &["ban", "dashboard_view", "dashboard_edit"]
            ),
            Level::Editor
        );
        assert_eq!(l(false, false, false, &["dashboard_view"]), Level::Viewer);
        assert_eq!(l(false, false, false, &["ban"]), Level::None);
    }
}
