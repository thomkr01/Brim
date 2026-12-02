//! Allowed ranges of number settings, shared by the prefix panels, the dashboard form and the API.
use serde_json::Value;

/// Anti-nuke card: minute cap, hour cap and heat % per action.
pub const NUKE_MINUTE: (i64, i64) = (2, 50);
pub const NUKE_HOUR: (i64, i64) = (2, 500);
pub const NUKE_HEAT: (i64, i64) = (1, 100);
pub use brim_automod::heat::{
    HEAT_DECAY, HEAT_MAX, SIMILARITY, SLOW_CALM, SLOW_ON, SLOW_PCT, SLOW_SECS, WEBHOOK_MULTIPLIER,
    WEIGHTS,
};
pub use brim_automod::join::{MIN_AGE_MS, VERIFY_TIME_LIMIT_MS};
pub use brim_automod::voice::{VOICE_ACTIVE_MS, VOICE_COUNT, VOICE_SPAN_MS};

/// Join Raid's Voice Raid card: field and range.
const VOICE: [(&str, (i64, i64)); 3] = [
    ("count", VOICE_COUNT),
    ("span_ms", VOICE_SPAN_MS),
    ("active_ms", VOICE_ACTIVE_MS),
];

/// Auto slowmode card: field and range.
const SLOWMODE: [(&str, (i64, i64)); 4] = [
    ("channel_pct", SLOW_PCT),
    ("slowmode_secs", SLOW_SECS),
    ("min_on_secs", SLOW_ON),
    ("calm_secs", SLOW_CALM),
];
/// NSFW image scan: score in percent from which an image counts as NSFW.
pub const NSFW_THRESHOLD: (i64, i64) = (50, 99);
/// Raider List: different server owners whose strong detections list a user by themselves.
pub const RAIDER_AUTO_OWNERS: i64 = 5;
/// Raider List reports: per owner per day, and what a reporting server needs.
pub const RAIDER_REPORTS_DAY: i64 = 10;
pub const RAIDER_MIN_DAYS: i64 = 7;
pub const RAIDER_MIN_MEMBERS: u64 = 100;
/// Raider List: days a scam listing lasts after its last evidence.
pub const RAIDER_SCAM_DAYS: i64 = 14;

/// A filter's own action duration in seconds (0 uses the default): up to a year (the bot splits a timeout into 28-day parts).
pub const FILTER_DURATION: (i64, i64) = (0, 365 * 86_400);
/// Discord's longest timeout, in ms.
const TIMEOUT_MAX_MS: i64 = 28 * 86_400_000;
pub const STRIKE_CAP: (i64, i64) = (1, 100);
pub const STRIKE_MULTIPLIER: (i64, i64) = (100, 1_000);
pub const PANIC_HEAT_EXECUTORS: (i64, i64) = (1, 50);
pub const MENTION_COUNT: (i64, i64) = (1, 1_000);
pub const RAID_COUNT: (i64, i64) = (2, 500);
pub const BAN_PURGE_DAYS: (i64, i64) = (0, 7);
pub const WARN_POINTS: (i64, i64) = (1, 1_000);
pub const INVITE_MAX_AGE: (i64, i64) = (0, 604_800);
pub const INVITE_MAX_USES: (i64, i64) = (0, 100);
/// Private answers of buttons and menus a server gets in a minute.
pub const ANSWERS_MINUTE: (i64, i64) = (30, 600);

/// Numbers at a fixed path whose 0 or out-of-range value would quietly switch their feature off:
/// (section, path, range). `panic.executors` may be 0: that turns panic mode off.
const FIXED: [(&str, &str, (i64, i64)); 52] = [
    ("automod", "strike.cap", STRIKE_CAP),
    ("automod", "strike.multiplier_pct", STRIKE_MULTIPLIER),
    (
        "automod",
        "strike.strike_timeout_ms",
        (1_000, TIMEOUT_MAX_MS),
    ),
    ("automod", "strike.cap_timeout_ms", (1_000, TIMEOUT_MAX_MS)),
    // 0 makes every strike find the earlier ones expired, so escalation never happens.
    (
        "automod",
        "strike.strike_expiry_ms",
        (1_000, 365 * 86_400_000),
    ),
    (
        "automod",
        "strike.reoffend_window_ms",
        (1_000, 365 * 86_400_000),
    ),
    // 0 locks the server on anyone's first strike. Unset (null) is off.
    ("automod", "auto_lockdown.strikes", (1, STRIKE_CAP.1)),
    ("automod", "filters.nsfw_threshold", NSFW_THRESHOLD),
    ("automod", "auto_lockdown.mention_count", MENTION_COUNT),
    (
        "automod",
        "auto_lockdown.mention_window_ms",
        (1_000, 3_600_000),
    ),
    // 0 is allowed: any mention then trips the filter.
    ("automod", "filters.mention_hour_cap", (0, 1_000)),
    ("panic", "window_secs", (1, 86_400)),
    ("panic", "heat_executors", PANIC_HEAT_EXECUTORS),
    ("panic", "executors", (0, PANIC_HEAT_EXECUTORS.1)),
    // Above i64 the end time wraps negative and panic mode ends at once.
    ("panic", "duration_secs", (10, 86_400)),
    ("joinraid", "count", RAID_COUNT),
    ("joinraid", "span_ms", (1_000, 86_400_000)),
    ("joinraid", "active_ms", (60_000, 86_400_000)),
    ("joinraid", "id_flag_min", RAID_COUNT),
    ("misc", "ban_purge_days", BAN_PURGE_DAYS),
    // 0 or less: a warn adds nothing, so warn actions never fire.
    ("misc", "warn_base_points", WARN_POINTS),
    // 0 kicks every joiner before they can press Verify. The bot also clamps it on read.
    ("verification", "time_limit_ms", VERIFY_TIME_LIMIT_MS),
    // Discord's ranges for an invite; 0 is "never expires" and "no limit".
    ("misc", "invite_max_age_secs", INVITE_MAX_AGE),
    ("misc", "invite_max_uses", INVITE_MAX_USES),
    ("misc", "answers_per_minute", ANSWERS_MINUTE),
    // Automatic backups have no other cleanup; above i32 the interval would wrap negative.
    ("backups", "max_images", (1, 50)),
    ("backups", "interval_hours", (1, 168)),
    // Days kept; 0 keeps. 1-29 is refused by `RetentionCfg::check`.
    ("retention", "cases_days", (0, 3650)),
    ("retention", "proofs_days", (0, 3650)),
    ("retention", "notes_days", (0, 3650)),
    ("retention", "reports_days", (0, 3650)),
    ("retention", "appeals_days", (0, 3650)),
    ("retention", "tickets_days", (0, 3650)),
    ("retention", "config_history_days", (0, 3650)),
    ("retention", "forms_days", (0, 3650)),
    // Defaults for new giveaways; 0 turns an age rule off.
    (
        "giveaways",
        "max_running",
        (1, crate::giveaways::MAX_RUNNING),
    ),
    ("giveaways", "claim_hours", crate::giveaways::CLAIM_HOURS),
    ("giveaways", "min_account_age_days", (0, 3650)),
    ("giveaways", "min_member_hours", (0, 87_600)),
    ("voice", "max_open", crate::temp_voice::MAX_OPEN),
    // Above these the number overflows where the bot adds or multiplies it, or makes huge work.
    ("automod", "filters.inactive_messages", (1, 1_000)),
    ("automod", "filters.inactive_hours", (1, 8_760)),
    ("automod", "heat.free_chars", (0, 4_000)),
    (
        "joinraid",
        "flag_younger_than_ms",
        (60_000, 3_650 * 86_400_000),
    ),
    ("joinraid", "id_margin_ms", (0, 30 * 86_400_000)),
    ("misc", "default_timeout_secs", (0, TIMEOUT_MAX_MS / 1_000)),
    ("misc", "delete_replies_secs", (1, 86_400)),
    ("verification", "regen_ms", (5_000, 3_600_000)),
    // The captcha drawing's own limits (`captcha::new_captcha`).
    ("verification", "captcha.width", (150, 300)),
    ("verification", "captcha.height", (60, 200)),
    ("verification", "captcha.length", (3, 7)),
    ("verification", "captcha.font_size", (30, 60)),
];

/// The range of the number at `path` (below the section, e.g. `limits.Ban.per_hour`), if it has one.
pub fn for_path(section: &str, path: &str) -> Option<(i64, i64)> {
    match (section, path.split('.').collect::<Vec<_>>().as_slice()) {
        ("antinuke", ["limits", _, "per_minute"]) => Some(NUKE_MINUTE),
        ("antinuke", ["limits", _, "per_hour"]) => Some(NUKE_HOUR),
        ("antinuke", ["limits", _, "heat"]) => Some(NUKE_HEAT),
        ("joingate", ["min_age_override_ms"]) => Some(MIN_AGE_MS),
        ("automod", ["filters", .., "duration_secs"]) => Some(FILTER_DURATION),
        ("automod", ["auto_slowmode", k]) => SLOWMODE.iter().find(|s| s.0 == *k).map(|s| s.1),
        ("joinraid", ["voice", k]) => VOICE.iter().find(|s| s.0 == *k).map(|s| s.1),
        ("misc", ["warn_actions", _, "points"]) => Some(WARN_POINTS),
        _ => FIXED
            .iter()
            .find(|f| f.0 == section && f.1 == path)
            .map(|f| f.2),
    }
}

/// The range of a fractional number at `path`, if it has one. The bot clamps these too when it reads them.
pub fn float_for_path(section: &str, path: &str) -> Option<(f64, f64)> {
    match (section, path) {
        ("automod", "heat.max") => Some(HEAT_MAX),
        ("automod", "heat.similarity_floor") => Some(SIMILARITY),
        ("automod", "heat.decay_per_sec") | ("panic", "heat_decay") => Some(HEAT_DECAY),
        ("automod", "heat.webhook_multiplier") => Some(WEBHOOK_MULTIPLIER),
        _ => None,
    }
}

/// A float's range in `doc` (the section): the fixed ones, and heat weights from 0 to the max heat.
fn float_range(section: &str, path: &str, doc: &Value) -> Option<(f64, f64)> {
    float_for_path(section, path).or_else(|| {
        let w = path.strip_prefix("heat.")?;
        (section == "automod" && WEIGHTS.contains(&w)).then(|| {
            let max = doc["heat"]["max"].as_f64().unwrap_or(100.0);
            (0.0, max.clamp(HEAT_MAX.0, HEAT_MAX.1))
        })
    })
}

/// The paths (below the section) of every number in `doc` that has a range.
fn ranged_paths(section: &str, doc: &Value) -> Vec<String> {
    let mut found: Vec<String> = vec![];
    match section {
        "antinuke" => {
            for card in doc["limits"].as_object().into_iter().flatten().map(|c| c.0) {
                for k in ["per_minute", "per_hour", "heat"] {
                    found.push(format!("limits.{card}.{k}"));
                }
            }
        }
        "joingate" => found.push("min_age_override_ms".into()),
        "automod" => {
            found.extend(SLOWMODE.iter().map(|(k, _)| format!("auto_slowmode.{k}")));
            found.extend(
                [
                    "heat.max",
                    "heat.decay_per_sec",
                    "heat.similarity_floor",
                    "heat.webhook_multiplier",
                ]
                .map(String::from),
            );
            found.extend(WEIGHTS.iter().map(|w| format!("heat.{w}")));
            // filters.<key>.duration_secs, one level deeper for words.filter
            for (k, f) in doc["filters"].as_object().into_iter().flatten() {
                for (sub, g) in std::iter::once((None, f)).chain(
                    f.as_object()
                        .into_iter()
                        .flatten()
                        .map(|(s, g)| (Some(s), g)),
                ) {
                    if g.get("duration_secs").is_some() {
                        let mid = sub.map_or(k.clone(), |s| format!("{k}.{s}"));
                        found.push(format!("filters.{mid}.duration_secs"));
                    }
                }
            }
        }
        "panic" => found.push("heat_decay".into()),
        "joinraid" => found.extend(VOICE.iter().map(|(k, _)| format!("voice.{k}"))),
        "misc" => {
            let n = doc["warn_actions"].as_array().map_or(0, Vec::len);
            found.extend((0..n).map(|i| format!("warn_actions.{i}.points")));
        }
        _ => {}
    }
    found.extend(
        FIXED
            .iter()
            .filter(|f| f.0 == section)
            .map(|f| f.1.to_string()),
    );
    found
}

fn pointer(path: &str) -> String {
    format!("/{}", path.replace('.', "/"))
}

/// Set numbers in `doc` that are outside their range and differ from `old`, as (path, range text).
fn outside<'a>(section: &str, doc: &'a Value, old: &Value) -> Vec<(String, &'a Value, String)> {
    let mut out = vec![];
    for path in ranged_paths(section, doc) {
        let v = doc.pointer(&pointer(&path)).unwrap_or(&Value::Null);
        if v.is_null() || old.pointer(&pointer(&path)) == Some(v) {
            continue;
        }
        let bad = match (for_path(section, &path), float_range(section, &path, doc)) {
            (Some((lo, hi)), _) => (!v.as_i64().is_some_and(|n| (lo..=hi).contains(&n)))
                .then(|| format!("{lo} and {hi}")),
            (_, Some((lo, hi))) => (!v.as_f64().is_some_and(|n| (lo..=hi).contains(&n)))
                .then(|| format!("{lo} and {hi}")),
            _ => None,
        };
        if let Some(range) = bad {
            out.push((path, v, range));
        }
    }
    out
}

/// Rejects a section document with a set number outside its range. Unset (null) values are fine, and
/// so is a value equal to the one in `old` (saved before the limits; the bot reads it inside them),
/// so an old value never blocks saving an unrelated change.
pub fn check(section: &str, doc: &Value, old: &Value) -> Result<(), String> {
    match outside(section, doc, old).first() {
        Some((path, _, range)) => Err(format!("{path} must be between {range}")),
        None => Ok(()),
    }
}

/// The sections that have numbers with a range.
fn ranged_sections() -> Vec<&'static str> {
    let mut s: Vec<&str> = FIXED
        .iter()
        .map(|f| f.0)
        .chain(["antinuke", "joingate"])
        .collect();
    s.sort_unstable();
    s.dedup();
    s
}

/// Every stored number outside its range, as `section.path = value (used as n)`: saved before
/// the limits, so the save never refused it. The bot reads it at the nearest end of its range
/// ([`clamp_stored`]), never weaker than the strictest allowed value.
pub fn stored_outside(config: &Value) -> Vec<String> {
    let mut used = config.clone();
    clamp_stored(&mut used);
    ranged_sections()
        .into_iter()
        .flat_map(|s| {
            let used = &used[s];
            outside(s, &config[s], &Value::Null)
                .into_iter()
                .map(move |(p, v, _)| match used.pointer(&pointer(&p)) {
                    Some(n) if n != v => format!("{s}.{p} = {v} (used as {n})"),
                    _ => format!("{s}.{p} = {v}"),
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

/// [`clamp`] on every section of a whole stored config, for the bot's read. A value that is not a
/// number is left for the reader, which uses its default.
pub fn clamp_stored(config: &mut Value) -> Vec<String> {
    let mut done = vec![];
    for s in ranged_sections() {
        if let Some(v) = config.get_mut(s) {
            done.extend(clamp(s, v, &Value::Null));
        }
    }
    done
}

/// [`check`] that moves an out-of-range number to the nearest end of its range instead of refusing
/// (a rollback to a version saved before the limits). Returns `path: old -> new` per change;
/// a value that is not a number is left for [`check`] to refuse.
pub fn clamp(section: &str, doc: &mut Value, old: &Value) -> Vec<String> {
    let bad: Vec<(String, Value)> = outside(section, doc, old)
        .into_iter()
        .map(|(p, v, _)| (p, v.clone()))
        .collect();
    let mut done = vec![];
    for (path, v) in bad {
        let to = match (
            for_path(section, &path),
            float_range(section, &path, doc),
            v.as_f64(),
        ) {
            (Some((lo, hi)), _, Some(n)) => Value::from((n.round() as i64).clamp(lo, hi)),
            (_, Some((lo, hi)), Some(n)) => Value::from(n.clamp(lo, hi)),
            _ => continue,
        };
        if let Some(slot) = doc.pointer_mut(&pointer(&path)) {
            done.push(format!("{section}.{path}: {v} -> {to}"));
            *slot = to;
        }
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn stored_values_outside_their_range_are_listed() {
        let c = json!({"panic": {"window_secs": 0, "executors": 0}, "joinraid": {"count": 10}});
        assert_eq!(stored_outside(&c), ["panic.window_secs = 0 (used as 1)"]);
        assert!(stored_outside(&json!({})).is_empty());
        let slow = json!({"automod": {"auto_slowmode": {"slowmode_secs": 21_600}}});
        assert_eq!(
            stored_outside(&slow),
            ["automod.auto_slowmode.slowmode_secs = 21600 (used as 120)"]
        );
    }

    #[test]
    fn stored_values_outside_their_range_are_read_at_the_nearest_end() {
        let mut c = json!({
            "panic": {"window_secs": 0, "executors": 0},
            "joinraid": {"count": 10, "id_margin_ms": i64::MAX},
            "verification": {"captcha": {"width": 100_000, "height": 100}},
            "misc": {"warn_actions": [{"points": 0, "action": "Kick"}]},
            "antinuke": {"limits": {"Ban": {"per_minute": 1, "per_hour": "x"}}},
        });
        assert_eq!(
            stored_outside(&c),
            [
                "antinuke.limits.Ban.per_minute = 1 (used as 2)",
                "antinuke.limits.Ban.per_hour = \"x\"",
                "joinraid.id_margin_ms = 9223372036854775807 (used as 2592000000)",
                "misc.warn_actions.0.points = 0 (used as 1)",
                "panic.window_secs = 0 (used as 1)",
                "verification.captcha.width = 100000 (used as 300)",
            ]
        );
        assert_eq!(clamp_stored(&mut c).len(), 5);
        assert_eq!(c["joinraid"]["id_margin_ms"], json!(30 * 86_400_000_i64));
        assert_eq!(c["misc"]["warn_actions"][0]["points"], json!(1));
        assert_eq!(c["antinuke"]["limits"]["Ban"]["per_hour"], json!("x"));
        assert!(clamp_stored(&mut json!({})).is_empty());
    }

    #[test]
    fn clamp_pulls_numbers_into_range_and_says_which() {
        let mut d = json!({"count": 800, "span_ms": 5_000, "voice": {}});
        let done = clamp("joinraid", &mut d, &Value::Null);
        assert_eq!(done, ["joinraid.count: 800 -> 500"]);
        assert_eq!(d["count"], json!(500));
        assert!(check("joinraid", &d, &Value::Null).is_ok());
        let mut d = json!({"limits": {"Ban": {"per_hour": "x", "heat": 0}}});
        assert_eq!(
            clamp("antinuke", &mut d, &Value::Null),
            ["antinuke.limits.Ban.heat: 0 -> 1"]
        );
        assert!(
            check("antinuke", &d, &Value::Null).is_err(),
            "a non-number is still refused"
        );
    }

    #[test]
    fn ranges_by_path() {
        assert_eq!(for_path("antinuke", "limits.Ban.per_hour"), Some((2, 500)));
        assert_eq!(for_path("antinuke", "limits.Ban.heat"), Some((1, 100)));
        assert_eq!(for_path("antinuke", "per_hour"), None);
        assert_eq!(
            for_path("joingate", "min_age_override_ms"),
            Some((5_000, 8_640_000_000))
        );
    }

    #[test]
    fn check_rejects_out_of_range_numbers_only() {
        let nuke = |k: &str, v: Value| json!({"limits": {"Ban": {k: v}}});
        assert!(check("antinuke", &nuke("per_hour", json!(500)), &Value::Null).is_ok());
        assert!(check("antinuke", &nuke("per_hour", json!(501)), &Value::Null).is_err());
        assert!(check("antinuke", &nuke("per_hour", json!(1)), &Value::Null).is_err());
        assert!(check("antinuke", &nuke("heat", json!(0)), &Value::Null).is_err());
        assert!(check("antinuke", &nuke("heat", json!(101)), &Value::Null).is_err());
        assert!(check("antinuke", &nuke("per_minute", json!(51)), &Value::Null).is_err());
        assert!(check("antinuke", &nuke("per_minute", json!(null)), &Value::Null).is_ok());
        assert!(check("antinuke", &nuke("per_hour", json!("9")), &Value::Null).is_err());
        let age = |v: i64| json!({"min_age_override_ms": v});
        assert!(check("joingate", &age(5_000), &Value::Null).is_ok());
        assert!(check("joingate", &age(4_999), &Value::Null).is_err());
        assert!(check("joingate", &age(8_640_000_000), &Value::Null).is_ok());
        assert!(check("joingate", &age(8_640_000_001), &Value::Null).is_err());
        let slow = |k: &str, v: i64| json!({"auto_slowmode": {k: v}});
        assert!(check("automod", &slow("slowmode_secs", 120), &Value::Null).is_ok());
        assert!(check("automod", &slow("slowmode_secs", 121), &Value::Null).is_err());
        assert!(check("automod", &slow("channel_pct", 199), &Value::Null).is_err());
        assert!(check("automod", &slow("channel_pct", 200), &Value::Null).is_ok());
        assert!(check("automod", &json!({}), &Value::Null).is_ok());
        assert_eq!(for_path("automod", "auto_slowmode.min_users"), None);
        assert!(check("joingate", &json!({}), &Value::Null).is_ok());
        let heat = |k: &str, v: f64| json!({"heat": {k: v}});
        assert!(check("automod", &heat("max", 100.0), &Value::Null).is_ok());
        let dur = |v: i64| json!({"filters": {"invites": {"duration_secs": v}, "words": {"filter": {"duration_secs": 0}}}});
        assert!(check("automod", &dur(365 * 86_400), &Value::Null).is_ok());
        assert!(check("automod", &dur(365 * 86_400 + 1), &Value::Null).is_err());
        let deep = json!({"filters": {"words": {"filter": {"duration_secs": 999_999_999}}}});
        assert!(check("automod", &deep, &Value::Null).is_err());
        // Weights: 0 up to the max heat in the same document (100 when unset).
        assert!(check("automod", &heat("per_emoji", 100.0), &Value::Null).is_ok());
        assert!(check("automod", &heat("per_emoji", 101.0), &Value::Null).is_err());
        assert!(check("automod", &heat("per_emoji", -1.0), &Value::Null).is_err());
        let both = serde_json::json!({"heat": {"max": 300.0, "per_emoji": 250.0}});
        assert!(check("automod", &both, &Value::Null).is_ok());
        let mut w = serde_json::json!({"heat": {"max": 50.0, "per_emoji": 80.0}});
        assert_eq!(
            clamp("automod", &mut w, &Value::Null),
            ["automod.heat.per_emoji: 80.0 -> 50.0"]
        );
        assert!(check("automod", &heat("max", 0.0), &Value::Null).is_err());
        assert!(check("automod", &heat("decay_per_sec", 0.08), &Value::Null).is_ok());
        assert!(check("automod", &heat("decay_per_sec", 0.0), &Value::Null).is_err());
        assert!(check("automod", &heat("decay_per_sec", 1.0), &Value::Null).is_err());
        assert!(check("automod", &json!({"heat": {"max": "9"}}), &Value::Null).is_err());
        assert!(check("panic", &json!({"heat_decay": 0}), &Value::Null).is_err());
        assert!(check("panic", &json!({"heat_decay": 0.01}), &Value::Null).is_ok());
        let voice = |k: &str, v: i64| json!({"voice": {k: v}});
        assert!(check("joinraid", &voice("count", 2), &Value::Null).is_ok());
        assert!(check("joinraid", &voice("count", 1), &Value::Null).is_err());
        assert!(check("joinraid", &voice("count", 101), &Value::Null).is_err());
        assert!(check("joinraid", &voice("span_ms", 999), &Value::Null).is_err());
        assert!(check("joinraid", &voice("span_ms", 300_000), &Value::Null).is_ok());
        assert!(check("joinraid", &voice("active_ms", 59_999), &Value::Null).is_err());
        assert!(check("joinraid", &voice("active_ms", 3_600_001), &Value::Null).is_err());
        assert!(check("joinraid", &json!({"count": 1000}), &Value::Null).is_err());
        assert_eq!(for_path("joinraid", "count"), Some(RAID_COUNT));
        let at = |s: &str, p: &str, v: i64| {
            let mut doc = json!({});
            let keys: Vec<&str> = p.split('.').collect();
            let mut cur = &mut doc;
            for k in &keys[..keys.len() - 1] {
                cur = cur.as_object_mut().unwrap().entry(*k).or_insert(json!({}));
            }
            cur[keys[keys.len() - 1]] = json!(v);
            check(s, &doc, &Value::Null)
        };
        for (s, p, (lo, hi)) in FIXED {
            assert!(at(s, p, lo).is_ok() && at(s, p, hi).is_ok(), "{s}.{p}");
            assert!(
                at(s, p, lo - 1).is_err() && at(s, p, hi + 1).is_err(),
                "{s}.{p}"
            );
        }
        assert!(at("automod", "strike.strike_timeout_ms", 0).is_err());
        assert!(
            at("panic", "executors", 0).is_ok(),
            "0 turns panic mode off"
        );
        let warn = |p: i64| json!({"warn_actions": [{"points": 3}, {"points": p}]});
        assert!(check("misc", &warn(1000), &Value::Null).is_ok());
        assert!(check("misc", &warn(0), &Value::Null).is_err());
        // A value saved before the limits may stay; changing it must fit.
        let old = nuke("heat", json!(0));
        assert!(check("antinuke", &nuke("heat", json!(0)), &old).is_ok());
        assert!(check("antinuke", &nuke("heat", json!(101)), &old).is_err());
    }
}
