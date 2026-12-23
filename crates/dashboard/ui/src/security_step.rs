//! The protections of the setup wizard: one switch for each, and one short sentence about what
//! Brim does, written from the values that are saved. The values come from `profile.json` and every
//! setting is tuned later on its own page. A protection the owner never saved starts on.
use crate::form::{get_path, set_path};
use serde_json::{json, Value};

/// (config section, name, icon, step of the wizard). The sentence of each is [`what`].
pub const ROWS: &[(&str, &str, &str, usize)] = &[
    ("verification", "Verification", "verification", 0),
    ("joingate", "Join Gate", "join_gate", 0),
    ("joinraid", "Join Raid", "join_raid", 0),
    ("raider_list", "Raider List", "ban_list", 0),
    ("antinuke", "Anti Nuke", "anti_nuke", 1),
    ("panic", "Panic mode", "alarm", 1),
    ("backups", "Backups", "backup", 1),
    ("automod", "Auto Mod", "chat_shield", 2),
];

fn num(c: &Value, path: &str, default: i64) -> i64 {
    get_path(c, path)
        .as_i64()
        .or_else(|| crate::wizard::profile().get(path).and_then(Value::as_i64))
        .unwrap_or(default)
}

pub fn on(c: &Value, path: &str) -> bool {
    get_path(c, path)
        .as_bool()
        .or_else(|| crate::wizard::profile().get(path).and_then(Value::as_bool))
        .unwrap_or(false)
}

/// "a, b and c".
pub fn list(parts: &[&str]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// Whom a join raid acts on.
enum Finds {
    Farm,
    Flags,
    Nobody,
}

/// The flags of the Join Raid section `v` that are on, as the bot reads them (`RaidCfg::id_min` and
/// `RaidCfg::flags` in `crates/automod/src/join.rs`).
fn raid_finds(v: &Value) -> Finds {
    let farm = match v["id_flag"].as_bool() {
        Some(on) => on,
        // A config from before the switch: a number saved empty is off.
        None => v.get("id_flag_min").is_none_or(|n| !n.is_null()),
    };
    let flags = v["flag_no_avatar"] == json!(true)
        || v["flag_spammer"] == json!(true)
        || !v["flag_younger_than_ms"].is_null()
        || v["string_patterns"]
            .as_array()
            .is_some_and(|l| !l.is_empty());
    match (farm, flags) {
        (true, _) => Finds::Farm,
        (_, true) => Finds::Flags,
        _ => Finds::Nobody,
    }
}

/// What Brim does with the values `c` would save, in one short sentence.
pub fn what(sec: &str, c: &Value) -> String {
    let locks = get_path(c, "panic.lock_on_trigger") != json!(false);
    match sec {
        "verification" => {
            let who = match get_path(c, "verification.target") == "SuspiciousOnly" {
                true => "Suspicious new members",
                false => "New members",
            };
            match get_path(c, "verification.mode")
                .as_str()
                .unwrap_or("Captcha")
            {
                "Web" => format!("{who} verify on the website."),
                "Button" => "New members press a button.".into(),
                _ => format!("{who} solve a captcha."),
            }
        }
        "joingate" => "Stops unsafe accounts and bots.".into(),
        "joinraid" => {
            let does = match get_path(c, "joinraid.action").as_str().unwrap_or("Ban") {
                "Kick" => "Kicks",
                "Timeout" => "Times out",
                "Warn" => "Warns",
                // A finished setup turns the action Log into Ban.
                _ => "Bans",
            };
            let voice = match on(c, "joinraid.voice.enabled") {
                true => ", and stops voice raids",
                false => "",
            };
            match raid_finds(&c["joinraid"]) {
                Finds::Farm => {
                    format!("{does} accounts made close together in a wave of joins{voice}.")
                }
                Finds::Flags => format!(
                    "{does} the accounts that your raid flags find in a wave of joins{voice}."
                ),
                Finds::Nobody => format!("Tells your staff about a wave of joins{voice}."),
            }
        }
        "raider_list" => match get_path(c, "raider_list.action").as_str().unwrap_or("ban") {
            "kick" => "Kicks known raiders.".into(),
            "quarantine" => "Quarantines known raiders.".into(),
            "alert" => "Tells your staff about known raiders.".into(),
            _ => "Bans known raiders.".into(),
        },
        "antinuke" => "Stops staff who delete or ban too much.".into(),
        "panic" => match num(c, "panic.executors", 2) {
            // Heat only: the accounts are held, and nothing is locked.
            0 => "Silences the accounts of a spam attack.".into(),
            1 if !locks => "Tells your staff when a staff account attacks.".into(),
            n if !locks => format!("Tells your staff when {n} staff accounts attack."),
            1 => "Locks the server when a staff account attacks.".into(),
            n => format!("Locks the server when {n} staff accounts attack."),
        },
        "backups" if get_path(c, "backups.auto") == json!(false) => {
            "Keeps the backups you take.".into()
        }
        "backups" => {
            let h = num(c, "backups.interval_hours", 3);
            match h {
                1 => "Saves your server every hour.".into(),
                _ => format!("Saves your server every {h} hours."),
            }
        }
        "automod" => {
            let f = |k: &str, word: &'static str| {
                on(c, &format!("automod.filters.{k}.enabled")).then_some(word)
            };
            let links: Vec<&str> = [
                f("scam_links", "scam"),
                f("bad_sites", "harmful"),
                f("nsfw_links", "NSFW"),
                f("invites", "invite"),
            ]
            .into_iter()
            .flatten()
            .collect();
            match links.is_empty() {
                true => "Checks every message.".into(),
                false => format!("Deletes {} links.", list(&links)),
            }
        }
        _ => String::new(),
    }
}

/// Panic mode is on while an account count is set; the others have an `enabled` switch.
pub fn key(sec: &str) -> &'static str {
    if sec == "panic" {
        "executors"
    } else {
        "enabled"
    }
}

/// The module a part waits on while that is off: nothing of the part runs.
pub fn off_module(c: &Value, sec: &str) -> Option<&'static str> {
    crate::modules::module_key(sec).filter(|m| c["modules"][*m] == json!(false))
}

/// Whether a part runs, as the bot reads it (`brim_core::sections::part_on` and its module).
/// Panic mode also starts on heat.
pub fn is_on(c: &Value, sec: &str) -> bool {
    let v = &c[sec];
    off_module(c, sec).is_none()
        && match sec {
            "panic" => {
                v["executors"].as_u64().unwrap_or(0) > 0 || v["heat_algorithm"] == json!(true)
            }
            _ => v["enabled"] == json!(true),
        }
}

pub fn unset(c: &Value, sec: &str) -> bool {
    get_path(c, &format!("{sec}.{}", key(sec))).is_null()
}

/// The switches a card moves. Join Raid has a second one: voice raids, which run without the first.
fn switches(sec: &str) -> &'static [&'static str] {
    match sec {
        "joinraid" => &["enabled", "voice.enabled"],
        _ => &["enabled"],
    }
}

/// Turns a part on: its module, its switch, and every recommended value with no saved value.
/// Panic's switch is its two triggers, so an off one gets the recommended triggers back.
pub fn turn_on(c: &mut Value, sec: &str) {
    if let Some(m) = off_module(c, sec) {
        c["modules"][m] = json!(true);
    }
    crate::wizard::fill(c, sec);
    if sec != "panic" {
        for key in switches(sec) {
            set_path(c, &format!("{sec}.{key}"), json!(true));
        }
    } else if !is_on(c, sec) {
        for p in ["panic.executors", "panic.heat_algorithm"] {
            set_path(c, p, crate::wizard::profile()[p].clone());
        }
    }
}

pub fn turn_off(c: &mut Value, sec: &str) {
    if sec == "panic" {
        set_path(c, "panic.executors", json!(0));
        set_path(c, "panic.heat_algorithm", json!(false));
    } else {
        for key in switches(sec) {
            set_path(c, &format!("{sec}.{key}"), json!(false));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Panic's switch is its account count: off sets 0, and on again gives the count back (B25).
    #[test]
    fn panic_can_be_turned_on_again() {
        let mut c = json!({});
        turn_on(&mut c, "panic");
        assert!(is_on(&c, "panic"));
        turn_off(&mut c, "panic");
        assert!(!is_on(&c, "panic"));
        turn_on(&mut c, "panic");
        assert!(is_on(&c, "panic"));
    }

    /// Every recommended value belongs to a protection with a switch in the setup wizard, or to
    /// Misc (the wizard fills what has no saved value).
    #[test]
    fn every_recommended_value_has_a_switch() {
        let sections: Vec<&str> = ROWS.iter().map(|r| r.0).collect();
        for k in crate::wizard::profile().keys() {
            let sec = k.split('.').next().unwrap();
            assert!(
                sec == "misc" || sections.contains(&sec),
                "{k} has no switch in the setup wizard"
            );
        }
        // The switch of a section is itself a recommended value.
        for (sec, ..) in ROWS {
            let key = if *sec == "panic" {
                "executors"
            } else {
                "enabled"
            };
            assert!(
                crate::wizard::profile().contains_key(&format!("{sec}.{key}")),
                "{sec}"
            );
        }
    }
    /// Off stops both triggers: with only the count at 0, heat still started Panic mode.
    #[test]
    fn panic_off_stops_both_triggers() {
        let mut c = json!({"panic": {"executors": 0, "heat_algorithm": true}});
        assert!(is_on(&c, "panic"), "heat alone starts it");
        turn_off(&mut c, "panic");
        assert!(!is_on(&c, "panic"));
        assert_eq!(c["panic"]["heat_algorithm"], json!(false));
        turn_on(&mut c, "panic");
        assert_eq!(c["panic"]["executors"], json!(2));
        assert_eq!(c["panic"]["heat_algorithm"], json!(true));
    }

    /// A part of an off module does not run; turning it on brings its module on.
    #[test]
    fn a_part_of_an_off_module_is_off() {
        let mut c = json!({"modules": {"server_joins": false, "community": false},
            "joingate": {"enabled": true}, "greetings": {"enabled": true}});
        assert!(!is_on(&c, "joingate") && !is_on(&c, "greetings"));
        turn_on(&mut c, "joingate");
        assert!(is_on(&c, "joingate"));
        assert_eq!(c["modules"]["community"], json!(false));
    }

    /// Voice raids run without the switch of Join Raid, so its card moves both.
    #[test]
    fn join_raid_off_stops_voice_raids_too() {
        let mut c = json!({"joinraid": {"enabled": true, "voice": {"enabled": true, "count": 9}}});
        turn_off(&mut c, "joinraid");
        assert_eq!(
            c["joinraid"],
            json!({"enabled": false, "voice": {"enabled": false, "count": 9}})
        );
        turn_on(&mut c, "joinraid");
        assert_eq!(c["joinraid"]["voice"]["enabled"], json!(true));
    }

    /// The sentences read the values that are saved (W12).
    #[test]
    fn the_texts_say_the_saved_values() {
        let mut c = json!({});
        for (sec, ..) in ROWS {
            turn_on(&mut c, sec);
        }
        assert_eq!(what("verification", &c), "New members solve a captcha.");
        assert_eq!(what("backups", &c), "Saves your server every 3 hours.");
        assert_eq!(
            what("automod", &c),
            "Deletes scam, harmful, NSFW and invite links."
        );
        set_path(&mut c, "verification.mode", json!("Button"));
        assert_eq!(what("verification", &c), "New members press a button.");
        set_path(&mut c, "joinraid.action", json!("Kick"));
        let wave = "accounts made close together in a wave of joins";
        assert_eq!(
            what("joinraid", &c),
            format!("Kicks {wave}, and stops voice raids.")
        );
        set_path(&mut c, "joinraid.action", json!("Timeout"));
        set_path(&mut c, "joinraid.voice.enabled", json!(false));
        assert_eq!(what("joinraid", &c), format!("Times out {wave}."));
        assert_eq!(
            what("panic", &c),
            "Locks the server when 2 staff accounts attack."
        );
        set_path(&mut c, "panic.executors", json!(0));
        assert_eq!(what("panic", &c), "Silences the accounts of a spam attack.");
        assert_eq!(what("raider_list", &c), "Bans known raiders.");
        set_path(&mut c, "raider_list.action", json!("alert"));
        assert_eq!(
            what("raider_list", &c),
            "Tells your staff about known raiders."
        );
        set_path(&mut c, "backups.auto", json!(false));
        assert_eq!(what("backups", &c), "Keeps the backups you take.");
    }

    /// A switch saved off takes its part out of the sentence.
    #[test]
    fn the_texts_leave_out_what_is_switched_off() {
        let v = |c: Value, sec: &str| what(sec, &json!({ sec: c }));
        assert_eq!(
            v(json!({"executors": 2, "lock_on_trigger": false}), "panic"),
            "Tells your staff when 2 staff accounts attack."
        );
        assert_eq!(
            v(json!({"executors": 1, "lock_on_trigger": false}), "panic"),
            "Tells your staff when a staff account attacks."
        );
        let raid = |c: Value| v(c, "joinraid");
        let calm = json!({"id_flag": false, "voice": {"enabled": false}});
        let staff = "Tells your staff about a wave of joins.";
        assert_eq!(raid(calm.clone()), staff);
        // A config from before the switch: a number saved empty is off.
        assert_eq!(
            raid(json!({"id_flag_min": null, "voice": {"enabled": false}})),
            staff
        );
        for (key, on) in [
            ("flag_no_avatar", json!(true)),
            ("flag_spammer", json!(true)),
            ("flag_younger_than_ms", json!(86_400_000)),
            ("string_patterns", json!(["raid"])),
        ] {
            let mut c = calm.clone();
            c[key] = on;
            c["action"] = json!("Kick");
            assert_eq!(
                raid(c),
                "Kicks the accounts that your raid flags find in a wave of joins.",
                "{key}"
            );
        }
        let some = |mode: &str| {
            v(
                json!({"mode": mode, "target": "SuspiciousOnly"}),
                "verification",
            )
        };
        assert_eq!(some("Captcha"), "Suspicious new members solve a captcha.");
        assert_eq!(some("Web"), "Suspicious new members verify on the website.");
        // The button lets everyone in the same way.
        assert_eq!(some("Button"), "New members press a button.");
    }
}
