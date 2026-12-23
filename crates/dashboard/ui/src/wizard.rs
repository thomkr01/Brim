//! The values the setup wizard recommends, and how they fill a section. The server includes this
//! file through `#[path]` (`crates/dashboard/src/security_setup.rs`), so the wizard and the
//! Overview's "Turn on" give a part the same values.
use serde_json::{json, Value};

/// `section.path` -> value.
pub fn profile() -> &'static serde_json::Map<String, Value> {
    static P: std::sync::OnceLock<serde_json::Map<String, Value>> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        serde_json::from_str(include_str!("profile.json")).expect("profile.json reads")
    })
}

/// Whether nobody saved a value for `key`. An old Join Gate filter is one text, its action, and an
/// old minimum account age is in days: both count as saved.
fn unsaved(c: &Value, key: &str) -> bool {
    let mut at = c;
    for k in key.split('.') {
        if !at.is_object() && !at.is_null() {
            return false;
        }
        at = &at[k];
    }
    at.is_null()
        && (key != "joingate.min_age_override_ms" || c["joingate"]["min_age_days"].is_null())
}

/// Gives every setting of section `sec` that nobody saved its recommended value. Returns the keys
/// it filled.
pub fn fill(c: &mut Value, sec: &str) -> Vec<&'static str> {
    let mut filled = vec![];
    for (key, v) in profile() {
        if key.split('.').next() == Some(sec) && unsaved(c, key) {
            let mut at = &mut *c;
            for k in key.split('.') {
                if at.is_null() {
                    *at = json!({});
                }
                at = &mut at[k];
            }
            *at = v.clone();
            filled.push(key.as_str());
        }
    }
    filled
}

/// Website kicks nobody itself: a member who does not pass only stays without the role, so its
/// Action is Nothing. The page's draft and the server's save both use this. True when it changed.
pub fn website(c: &mut Value) -> bool {
    let v = &mut c["verification"];
    let wrong = v["mode"] == "Web" && v["on_fail"] != "Nothing";
    if wrong {
        v["on_fail"] = json!("Nothing");
    }
    wrong
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The recommended Action is Kick, which the server refuses with Website.
    #[test]
    fn website_has_no_action() {
        let mut c = json!({"verification": {"mode": "Web"}});
        fill(&mut c, "verification");
        assert_eq!(c["verification"]["on_fail"], json!("Kick"));
        assert!(website(&mut c) && !website(&mut c));
        assert_eq!(c["verification"]["on_fail"], json!("Nothing"));
        let mut other = json!({"verification": {"mode": "Captcha", "on_fail": "Kick"}});
        assert!(!website(&mut other));
    }

    #[test]
    fn fill_keeps_every_saved_value() {
        let mut c = json!({"joingate": {"enabled": true, "min_age_days": 7, "spammer": "Ban",
            "account_age": {"enabled": false}}});
        let filled = fill(&mut c, "joingate");
        assert_eq!(c["joingate"]["spammer"], json!("Ban"));
        assert_eq!(c["joingate"]["account_age"]["enabled"], json!(false));
        assert!(c["joingate"]["min_age_override_ms"].is_null());
        assert_eq!(c["joingate"]["unverified_bot"]["enabled"], json!(true));
        assert!(filled.contains(&"joingate.unverified_bot.enabled"));
        assert!(c["joinraid"].is_null(), "only the section asked for");
        assert!(fill(&mut c, "joingate").is_empty(), "nothing is left");
    }
}
