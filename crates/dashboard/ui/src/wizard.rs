//! The values the setup wizard recommends.
use serde_json::Value;

/// The recommended values, one file for the wizard and the Overview Fix (`crates/dashboard/src/security_setup.rs`
/// reads the same file): `section.path` -> value. The wizard fills the ones the server has no
/// saved value for; the owner saves once.
pub fn profile() -> &'static serde_json::Map<String, Value> {
    static P: std::sync::OnceLock<serde_json::Map<String, Value>> = std::sync::OnceLock::new();
    P.get_or_init(|| serde_json::from_str(include_str!("profile.json")).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    /// Every recommended value belongs to a protection with a switch in the setup wizard, or to
    /// Misc (the wizard fills what has no saved value).
    #[test]
    fn every_recommended_value_has_a_switch() {
        let sections: Vec<&str> = crate::security_step::ROWS.iter().map(|r| r.0).collect();
        for k in super::profile().keys() {
            let sec = k.split('.').next().unwrap();
            assert!(
                sec == "misc" || sections.contains(&sec),
                "{k} has no switch in the setup wizard"
            );
        }
        // The switch of a section is itself a recommended value.
        for (sec, ..) in crate::security_step::ROWS {
            let key = if *sec == "panic" {
                "executors"
            } else {
                "enabled"
            };
            assert!(
                super::profile().contains_key(&format!("{sec}.{key}")),
                "{sec}"
            );
        }
    }
}
