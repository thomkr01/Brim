//! The one bar table: who may change a part of the settings, and when a fresh 2FA step-up is
//! needed. The dashboard save, the import, the rollback, the Overview Fix and the bot's settings
//! panel all ask [`change`] (or [`config`] for a whole config), so the checks never disagree.
use serde_json::Value;

/// The lowest level a change needs. The dashboard maps it to its own levels; the bot to permits
/// ([`Need::met_by`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Need {
    /// The Dashboard Edit permit.
    Editor,
    TrustedAdmin,
    /// Owner or Extra Owner.
    Owner,
}

impl Need {
    /// Whether a bot permit level reaches this bar.
    pub fn met_by(self, l: &crate::permits::Level) -> bool {
        use crate::permits::Level as L;
        match self {
            Need::Editor => l.has("dashboard_edit"),
            Need::TrustedAdmin => l.immune(),
            Need::Owner => matches!(l, L::Owner | L::ExtraOwner),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bar {
    pub need: Need,
    /// A fresh 2FA step-up for this server.
    pub step_up: bool,
}

impl Bar {
    pub const EDITOR: Bar = Bar {
        need: Need::Editor,
        step_up: false,
    };
    pub const ADMIN_2FA: Bar = Bar {
        need: Need::TrustedAdmin,
        step_up: true,
    };
    pub const OWNER_2FA: Bar = Bar {
        need: Need::Owner,
        step_up: true,
    };

    /// The higher bar of the two: the higher level, and the step-up when one of them asks it.
    pub fn max(self, o: Bar) -> Bar {
        Bar {
            need: self.need.max(o.need),
            step_up: self.step_up || o.step_up,
        }
    }
}

/// The protections: turning one off or making it weaker is Trusted Admin with 2FA (owner decision
/// 2026-12-09, question 1). Turning one on stays at the section's own bar.
pub const PROTECTIONS: &[&str] = &[
    "automod",
    "filters",
    "discord_automod",
    "joingate",
    "joinraid",
    "verification",
    "lockdown",
    "logging",
];

/// A setting that makes Brim give a role to members (a form's roles, a giveaway's winner role, a
/// reaction role menu, a role given to everyone): Trusted Admin with 2FA (owner decision
/// 2026-12-09, question 1).
pub const GIVES_ROLE: Bar = Bar::ADMIN_2FA;

/// The bar of any change to `section`.
pub fn section(section: &str) -> Bar {
    match section {
        // Misc holds "Remove dangerous roles", the quarantine permission rules and the command
        // switches (owner decision 2026-12-09).
        // Backups steer anti-nuke's revert and panic's restore, so they get its bar.
        // Retention limits delete records, so the same bar (security review).
        // The per-command settings can turn a moderation command off for every permit, so a
        // stolen login must not be enough (owner decision 2026-11-19).
        // Sticky roles moved out of Misc with its bar: a move never lowers a bar.
        "misc" | "sticky_roles" | "antinuke" | "panic" | "backups" | "raider_list"
        | "retention" | "commands" => Bar::OWNER_2FA,
        // A module switch turns off verification, join checks or event logs at once.
        "modules" => Bar::ADMIN_2FA,
        s if crate::sections::SENSITIVE.contains(&s) => Bar::ADMIN_2FA,
        // Settings of a whole feature (owner decision 2026-12-09).
        "tickets" | "giveaways" | "greetings" => Bar {
            need: Need::TrustedAdmin,
            step_up: false,
        },
        _ => Bar::EDITOR,
    }
}

/// The lowest bar of any change to `section`: the gate before the change is known. `change`
/// then gives the bar of the change itself.
pub fn lowest(section_name: &str) -> Bar {
    match section_name {
        // The quarantine role alone (see `change`).
        "antinuke" => Bar::ADMIN_2FA,
        // The block list and the snippets (see `change`).
        "tickets" => Bar::EDITOR,
        s => section(s),
    }
}

/// The bar of changing `section` from `before` to `after`.
pub fn change(section_name: &str, before: &Value, after: &Value) -> Bar {
    // A section never saved is null: writing it as an empty one changes nothing.
    if before == after || (before.is_null() && after.as_object().is_some_and(|o| o.is_empty())) {
        return section(section_name);
    }
    // Auto Setup sets the quarantine role and the main roles at Trusted Admin level (owner rule: "if
    // Auto Setup may do it, a Trusted Admin may"), so every writer of the two asks the same. The
    // quarantine channel is a new feature: Trusted Admin, with 2FA as it opens a channel to
    // quarantined members.
    if section_name == "antinuke"
        && only_keys_changed(before, after, &["quarantine_role", "quarantine_channel"])
    {
        return Bar::ADMIN_2FA;
    }
    // The block list and the snippets are staff tools: the bot's ticket commands change them with
    // the tickets permit, so the dashboard asks the same.
    if section_name == "tickets" && only_keys_changed(before, after, &["blocked", "snippets"]) {
        return Bar::EDITOR;
    }
    let base = section(section_name);
    if PROTECTIONS.contains(&section_name) && !only_turns_on(before, after) {
        return base.max(Bar::ADMIN_2FA);
    }
    base
}

/// The bar of a change to `section` in a server whose config is `cfg`: [`change`], and, when a
/// module switch moves while a part with a higher bar is on, that part's bar too. Community off
/// stops sticky roles and Protection off stops Panic Mode; a move into a module never lowers a bar.
pub fn change_in(section_name: &str, before: &Value, after: &Value, cfg: &Value) -> Bar {
    let mut bar = change(section_name, before, after);
    if section_name != "modules" {
        return bar;
    }
    for (module, part) in [("community", "sticky_roles"), ("protection", "panic")] {
        let on = |v: &Value| v[module] != false;
        if on(before) != on(after) && crate::sections::part_on(part, &cfg[part]) {
            bar = bar.max(section(part));
        }
    }
    bar
}

/// The bar of changing a whole config from `before` to `after`: the highest bar of each section
/// that changes. The permits are checked apart (their own route and rules).
pub fn config(before: &Value, after: &Value) -> Option<Bar> {
    let keys = |v: &Value| {
        v.as_object()
            .into_iter()
            .flat_map(|o| o.keys().cloned())
            .collect::<Vec<_>>()
    };
    let null = Value::Null;
    keys(before)
        .into_iter()
        .chain(keys(after))
        .filter(|k| k != "permits")
        .filter(|k| before.get(k) != after.get(k))
        .map(|k| {
            let (b, a) = (
                before.get(&k).unwrap_or(&null),
                after.get(&k).unwrap_or(&null),
            );
            change_in(&k, b, a, before).max(change_in(&k, b, a, after))
        })
        .reduce(Bar::max)
}

/// Whether the only change from `before` to `after` is protections that go on: each changed value
/// is an `enabled` switch that goes from off (false or not set) to `true`. Anything else can make a
/// protection weaker or turn it against members: a switch off, a number, a list, an action, a
/// channel, and also other switches, since some of them weaken a protection when they go on
/// (`joinraid.suspicious_only`, `joingate.require_all`, `logging.ignore_embeds`).
pub fn only_turns_on(before: &Value, after: &Value) -> bool {
    turns_on(before, after, "")
}

fn turns_on(before: &Value, after: &Value, key: &str) -> bool {
    if before == after {
        return true;
    }
    match (before, after) {
        (Value::Null | Value::Bool(false), Value::Bool(true)) => key == "enabled",
        (Value::Object(_) | Value::Null, Value::Object(_)) | (Value::Object(_), Value::Null) => {
            let null = Value::Null;
            let keys = before
                .as_object()
                .into_iter()
                .chain(after.as_object())
                .flat_map(|o| o.keys());
            keys.into_iter().all(|k| {
                turns_on(
                    before.get(k).unwrap_or(&null),
                    after.get(k).unwrap_or(&null),
                    k,
                )
            })
        }
        _ => false,
    }
}

/// Whether the values that differ are all under `keys`.
fn only_keys_changed(before: &Value, after: &Value, keys: &[&str]) -> bool {
    let strip = |v: &Value| {
        // A section never saved is null: it counts as an empty one, as a Fix of a new server sees it.
        let mut v = if v.is_null() {
            Value::Object(Default::default())
        } else {
            v.clone()
        };
        if let Some(o) = v.as_object_mut() {
            for k in keys {
                o.remove(*k);
            }
        }
        v
    };
    (before.is_object() || before.is_null()) && after.is_object() && strip(before) == strip(after)
}

/// What turns a protection off, in words for the owner's DM and the security log: anti-nuke,
/// panic mode and backups (owner decision 2026-12-09, "Do all these"). Empty when nothing did.
pub fn turned_off(before: &Value, after: &Value) -> Vec<&'static str> {
    let was = |v: &Value, path: &[&str]| path.iter().fold(v, |v, k| &v[*k]).clone();
    let on = |v: &Value| v == &Value::Bool(true);
    let mut out = vec![];
    // Not set is on: the default of `ModulesCfg::protection` is true.
    let protecting = |v: &Value| was(v, &["modules", "protection"]) != Value::Bool(false);
    if protecting(before) && !protecting(after) {
        out.push("Protection");
    }
    if on(&was(before, &["antinuke", "enabled"])) && !on(&was(after, &["antinuke", "enabled"])) {
        out.push("Anti-nuke");
    }
    let panic = |v: &Value| crate::sections::part_on("panic", &v["panic"]);
    if panic(before) && !panic(after) {
        out.push("Panic mode");
    }
    if on(&was(before, &["backups", "enabled"])) && !on(&was(after, &["backups", "enabled"])) {
        out.push("Backups");
    } else if was(before, &["backups", "auto"]) != Value::Bool(false)
        && was(after, &["backups", "auto"]) == Value::Bool(false)
    {
        // Not set is on: the default of `BackupsCfg::auto` is true.
        out.push("Automatic backups");
    }
    // Not set is on: the default of `MiscCfg::enforce_quarantine_perms` is true.
    let enforced = |v: &Value| was(v, &["misc", "enforce_quarantine_perms"]) != Value::Bool(false);
    if enforced(before) && !enforced(after) {
        out.push("Quarantine permissions in channels");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn turning_on_keeps_the_section_bar() {
        let off = json!({"enabled": false, "filters": {"links": {"enabled": false}}});
        let on = json!({"enabled": true, "filters": {"links": {"enabled": true}}});
        assert_eq!(change("automod", &off, &on), Bar::EDITOR);
        // A new object that only holds a switch that is on.
        assert_eq!(
            change(
                "automod",
                &json!({}),
                &json!({"filters": {"x": {"enabled": true}}})
            ),
            Bar::EDITOR
        );
    }

    #[test]
    fn turning_off_or_any_other_change_of_a_protection_is_trusted_admin_with_2fa() {
        let on = json!({"enabled": true, "action": "timeout", "words": ["a"], "n": 3});
        for after in [
            json!({"enabled": false, "action": "timeout", "words": ["a"], "n": 3}),
            json!({"enabled": true, "action": "ban", "words": ["a"], "n": 3}),
            json!({"enabled": true, "action": "timeout", "words": [], "n": 3}),
            json!({"enabled": true, "action": "timeout", "words": ["a"], "n": 9}),
            json!({"action": "timeout", "words": ["a"], "n": 3}),
        ] {
            for s in PROTECTIONS {
                assert_eq!(change(s, &on, &after), Bar::ADMIN_2FA, "{s} {after}");
            }
        }
        // Not a protection: the section's own bar.
        assert_eq!(change("appeals", &on, &json!({})), Bar::EDITOR);
    }

    #[test]
    fn a_switch_that_weakens_when_on_is_not_turning_on() {
        for (s, k) in [
            ("joinraid", "suspicious_only"),
            ("joingate", "require_all"),
            ("joingate", "test_mode"),
            ("automod", "test_mode"),
            ("joingate", "exclude_trusted_bots"),
            ("logging", "ignore_embeds"),
        ] {
            let after = json!({ k: true });
            assert_eq!(change(s, &json!({}), &after), Bar::ADMIN_2FA, "{s}.{k}");
        }
    }

    #[test]
    fn ticket_staff_lists_keep_the_staff_bar() {
        let a = json!({"enabled": true, "blocked": ["1"]});
        let b = json!({"enabled": true, "blocked": [], "snippets": {"x": "y"}});
        assert_eq!(change("tickets", &a, &b), Bar::EDITOR);
        let c = json!({"enabled": false, "blocked": []});
        assert_eq!(change("tickets", &a, &c).need, Need::TrustedAdmin);
    }

    #[test]
    fn turning_off_automatic_backups_is_seen_when_it_was_not_set() {
        let before = json!({"backups": {"enabled": true}});
        let after = json!({"backups": {"enabled": true, "auto": false}});
        assert_eq!(turned_off(&before, &after), vec!["Automatic backups"]);
    }

    #[test]
    fn the_bar_table() {
        for s in [
            "misc",
            "sticky_roles",
            "antinuke",
            "panic",
            "backups",
            "raider_list",
            "retention",
            "commands",
        ] {
            assert_eq!(section(s), Bar::OWNER_2FA, "{s}");
        }
        for s in crate::sections::SENSITIVE {
            assert!(section(s).step_up, "{s}");
            assert!(section(s).need >= Need::TrustedAdmin, "{s}");
        }
        assert_eq!(section("tickets").need, Need::TrustedAdmin);
        assert_eq!(section("giveaways").need, Need::TrustedAdmin);
        assert_eq!(section("greetings"), section("giveaways"));
        assert_eq!(section("appeals"), Bar::EDITOR);
        // The gate before the change is known is never above the bar of a change.
        for s in ["antinuke", "tickets", "misc", "automod", "appeals"] {
            assert_eq!(lowest(s).max(section(s)), section(s), "{s}");
        }
    }

    #[test]
    fn the_quarantine_role_alone_is_trusted_admin_with_2fa() {
        let a = json!({"enabled": true, "quarantine_role": "1"});
        let b = json!({"enabled": true, "quarantine_role": "2"});
        assert_eq!(change("antinuke", &a, &b), Bar::ADMIN_2FA);
        // A section nobody saved yet is null: the first quarantine role asks the same.
        assert_eq!(
            change("antinuke", &Value::Null, &json!({"quarantine_role": "2"})),
            Bar::ADMIN_2FA
        );
        // An empty write over a section nobody saved changes nothing: the section's own bar.
        assert_eq!(change("antinuke", &Value::Null, &json!({})), Bar::OWNER_2FA);
        let q = json!({"enabled": true, "quarantine_role": "1", "quarantine_channel": "3"});
        assert_eq!(change("antinuke", &a, &q), Bar::ADMIN_2FA);
        let c = json!({"enabled": false, "quarantine_role": "2"});
        assert_eq!(change("antinuke", &a, &c), Bar::OWNER_2FA);
        // The main roles are a lockdown setting: a protection change.
        let m = |r: &str| json!({"main_roles": [r]});
        assert_eq!(change("lockdown", &m("1"), &m("2")), Bar::ADMIN_2FA);
    }

    #[test]
    fn a_whole_config_takes_the_highest_bar_and_skips_permits() {
        let a = json!({"automod": {"enabled": true}, "misc": {"x": 1}, "permits": {"ta": []}});
        let b = json!({"automod": {"enabled": false}, "misc": {"x": 1}, "permits": {"ta": ["1"]}});
        assert_eq!(config(&a, &b), Some(Bar::ADMIN_2FA));
        let c = json!({"automod": {"enabled": false}, "misc": {"x": 2}});
        assert_eq!(config(&a, &c), Some(Bar::OWNER_2FA));
        assert_eq!(config(&a, &a), None);
    }

    #[test]
    fn what_turned_off() {
        let on = json!({"antinuke": {"enabled": true}, "panic": {"executors": 3}, "backups": {"enabled": true, "auto": true}});
        let off = json!({"antinuke": {"enabled": false}, "panic": {"executors": 0}, "backups": {"enabled": false, "auto": true}});
        assert_eq!(
            turned_off(&on, &off),
            vec!["Anti-nuke", "Panic mode", "Backups"]
        );
        let auto = json!({"antinuke": {"enabled": true}, "panic": {"executors": 3}, "backups": {"enabled": true, "auto": false}});
        assert_eq!(turned_off(&on, &auto), vec!["Automatic backups"]);
        assert!(turned_off(&off, &on).is_empty());
        // Panic Mode runs on heat alone too, and goes off when its last trigger does.
        let heat = json!({"panic": {"executors": 0, "heat_algorithm": true}});
        let both = json!({"panic": {"executors": 3, "heat_algorithm": true}});
        let quiet = json!({"panic": {"executors": 0, "heat_algorithm": false}});
        assert_eq!(turned_off(&heat, &quiet), vec!["Panic mode"]);
        assert!(turned_off(&both, &heat).is_empty());
        let q = |v: Value| json!({"misc": v});
        assert_eq!(
            turned_off(
                &q(json!({})),
                &q(json!({"enforce_quarantine_perms": false}))
            ),
            vec!["Quarantine permissions in channels"]
        );
        assert!(turned_off(
            &q(json!({"enforce_quarantine_perms": false})),
            &q(json!({}))
        )
        .is_empty());
    }

    /// Community off stops sticky roles: while they are on, the switch asks their bar too.
    #[test]
    fn the_community_switch_asks_the_sticky_bar() {
        let (on, off) = (json!({}), json!({"community": false}));
        let sticky = json!({"sticky_roles": {"enabled": true}});
        assert_eq!(change_in("modules", &on, &off, &sticky), Bar::OWNER_2FA);
        assert_eq!(change_in("modules", &off, &on, &sticky), Bar::OWNER_2FA);
        assert_eq!(change_in("modules", &on, &off, &json!({})), Bar::ADMIN_2FA);
        // The switch written as it was (missing is on) is no move.
        let same = json!({"community": true});
        assert_eq!(change_in("modules", &on, &same, &sticky), Bar::ADMIN_2FA);
        // A whole config: the import, the rollback and the bot's panel.
        let a = json!({"sticky_roles": {"enabled": true}, "modules": {}});
        let b = json!({"sticky_roles": {"enabled": true}, "modules": {"community": false}});
        assert_eq!(config(&a, &b), Some(Bar::OWNER_2FA));
    }

    /// Protection off stops Panic Mode: while it is on, the switch asks the panic bar too.
    #[test]
    fn the_protection_switch_asks_the_panic_bar() {
        let (on, off) = (json!({}), json!({"protection": false}));
        for panic in [json!({"executors": 3}), json!({"heat_algorithm": true})] {
            let cfg = json!({ "panic": panic });
            assert_eq!(change_in("modules", &on, &off, &cfg), Bar::OWNER_2FA);
        }
        let quiet = json!({"panic": {"executors": 0}});
        assert_eq!(change_in("modules", &on, &off, &quiet), Bar::ADMIN_2FA);
        // Missing is on: turning it off is a protection turned off, turning it on is not.
        let (a, b) = (
            json!({"modules": {}}),
            json!({"modules": {"protection": false}}),
        );
        assert_eq!(turned_off(&a, &b), vec!["Protection"]);
        assert!(turned_off(&b, &a).is_empty());
    }
}
