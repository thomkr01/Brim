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
fn list(parts: &[&str]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.to_string(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// What Brim does with the values `c` would save, in one short sentence.
pub fn what(sec: &str, c: &Value) -> String {
    match sec {
        "verification" => match get_path(c, "verification.mode")
            .as_str()
            .unwrap_or("Captcha")
        {
            "Web" => "New members verify on the website.",
            "Button" => "New members press a button.",
            _ => "New members solve a captcha.",
        }
        .into(),
        "joingate" => "Stops unsafe accounts and bots.".into(),
        "joinraid" => match get_path(c, "joinraid.action").as_str().unwrap_or("Ban") {
            "Ban" => "Bans a sudden wave of joins.".into(),
            "Kick" => "Kicks a sudden wave of joins.".into(),
            _ => "Stops a sudden wave of joins.".into(),
        },
        "raider_list" => "Bans known raiders.".into(),
        "antinuke" => "Stops staff who delete or ban too much.".into(),
        "panic" => "Locks the server during an attack.".into(),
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

/// Turns a part on: its module, its switch, and every recommended value with no saved value.
/// Panic's switch is its two triggers, so an off one gets the recommended triggers back.
pub fn turn_on(c: &mut Value, sec: &str) {
    if let Some(m) = off_module(c, sec) {
        c["modules"][m] = json!(true);
    }
    let off = !is_on(c, sec);
    let prefix = format!("{sec}.");
    for (p, v) in crate::wizard::profile()
        .iter()
        .filter(|(p, _)| p.starts_with(&prefix))
    {
        let trigger = matches!(p.as_str(), "panic.executors" | "panic.heat_algorithm");
        if get_path(c, p).is_null() || (off && trigger) {
            set_path(c, p, v.clone());
        }
    }
    if sec != "panic" {
        set_path(c, &format!("{sec}.enabled"), json!(true));
    }
}

pub fn turn_off(c: &mut Value, sec: &str) {
    if sec == "panic" {
        set_path(c, "panic.executors", json!(0));
        set_path(c, "panic.heat_algorithm", json!(false));
    } else {
        set_path(c, &format!("{sec}.enabled"), json!(false));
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
        assert_eq!(what("joinraid", &c), "Kicks a sudden wave of joins.");
    }
}
