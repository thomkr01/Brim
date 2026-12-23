//! The recommended security setup: one file of values (`ui/src/profile.json`) that the setup
//! wizard fills in for a new server and that the Overview row and its Fix compare a saved server
//! with. The bot's own defaults stay as they are (PITFALLS: an on default that acts on members is
//! never a changed default); a server gets these values only when its owner saves the wizard or
//! presses the Fix.

use crate::{access::Level, ApiError};
use brim_antinuke::security::{Check, Fix, Severity};
use serde_json::{json, Value};
use std::{collections::HashMap, sync::OnceLock};

/// The wizard's own file: the values and how they fill a section.
#[path = "../ui/src/wizard.rs"]
mod wizard;
pub(crate) use wizard::{fill, profile as wanted, website};

/// The [`Fix::setting`] of the profile row.
pub(crate) const FIX: &str = "security_profile";
/// The [`Fix::setting`] of the "Backups are off" row.
pub(crate) const BACKUPS_FIX: &str = "backups_on";

/// A schema field: its default, the older field that held the value in other units, its title.
struct Field {
    default: Value,
    fallback: Option<(String, f64)>,
    title: String,
    /// The card the field sits in, which names what a plain title like "Trigger action" is about.
    group: String,
}

fn fields() -> &'static HashMap<String, Field> {
    static F: OnceLock<HashMap<String, Field>> = OnceLock::new();
    F.get_or_init(|| {
        let mut out = HashMap::new();
        for sec in crate::schema::schema() {
            for fd in sec["fields"].as_array().into_iter().flatten() {
                let (Some(section), Some(path)) = (
                    fd["section"].as_str().or(sec["name"].as_str()),
                    fd["path"].as_str(),
                ) else {
                    continue;
                };
                out.insert(
                    format!("{section}.{path}"),
                    Field {
                        default: fd["default"].clone(),
                        fallback: fd["fallback"]["path"]
                            .as_str()
                            .zip(fd["fallback"]["scale"].as_f64())
                            .map(|(p, s)| (p.to_string(), s)),
                        title: fd["title"].as_str().unwrap_or(path).to_string(),
                        group: fd["group"].as_str().unwrap_or_default().to_string(),
                    },
                );
            }
        }
        out
    })
}

fn at<'a>(config: &'a Value, key: &str) -> &'a Value {
    key.split('.').fold(config, |v, k| &v[k])
}

/// What the bot uses for `key`: the saved value, else the older field in its units, else the default.
fn current(config: &Value, key: &str) -> Value {
    // An old Join Gate filter is one text, its action: on, with that action.
    if let Some((parent, leaf)) = key.rsplit_once('.') {
        if let (Some(old), "enabled" | "action") = (at(config, parent).as_str(), leaf) {
            return if leaf == "enabled" {
                json!(true)
            } else {
                json!(old)
            };
        }
    }
    let saved = at(config, key);
    if !saved.is_null() {
        return saved.clone();
    }
    let f = fields().get(key);
    if let Some((old, scale)) = f.and_then(|f| f.fallback.as_ref()) {
        let parent = key.rsplit_once('.').map_or("", |(p, _)| p);
        if let Some(n) = at(config, &format!("{parent}.{old}")).as_f64() {
            return json!((n * scale) as i64);
        }
    }
    match f.map(|f| &f.default) {
        Some(d) if !d.is_null() => d.clone(),
        // A switch with no saved value and no default is off.
        _ if wanted().get(key).is_some_and(Value::is_boolean) => json!(false),
        _ => Value::Null,
    }
}

fn same(a: &Value, b: &Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => x == y,
        _ => a == b,
    }
}

/// One saved value that differs from the recommended one.
pub(crate) struct Change {
    pub key: &'static str,
    pub now: Value,
    pub wanted: &'static Value,
}

/// The differences for one server. Backups and Remove dangerous roles have their own rows, so they are left out here.
#[cfg(test)]
pub(crate) fn changes(config: &Value) -> Vec<Change> {
    changes_kept(config, &[])
}

/// What a kept line holds: the value it had when it was kept.
fn kept_as(now: &Value) -> String {
    crate::rowmodel::digest(&now.to_string())
}

/// A stricter value counts as fine (owner decision 2026-12-09, question 9): a protection switch
/// that is on where the setup leaves it off, or a harder action.
fn stricter(key: &str, now: &Value, wanted: &Value) -> bool {
    const ACTIONS: [&str; 5] = ["delete", "warn", "timeout", "kick", "ban"];
    let rank = |v: &Value| {
        let v = v.as_str()?.to_ascii_lowercase();
        ACTIONS.iter().position(|a| *a == v)
    };
    match (now, wanted) {
        (Value::Bool(true), Value::Bool(false)) => key.ends_with(".enabled"),
        _ if key.ends_with(".action") || key.ends_with(".on_fail") => {
            rank(now).zip(rank(wanted)).is_some_and(|(n, w)| n > w)
        }
        _ => false,
    }
}

/// [`changes`] without the parts that are off, the stricter values and the lines kept as they are.
pub(crate) fn changes_kept(config: &Value, kept: &[(String, String)]) -> Vec<Change> {
    let (key, log, _) = crate::overview_on::test_mode("joinraid");
    let raid_logs = crate::overview::on(config, "joinraid") && config["joinraid"][key] == log;
    let mut out: Vec<Change> = wanted()
        .iter()
        // An off part is the owner's choice (it has its own row or none), so none of its values is a
        // difference, and the Fix never turns a part on.
        // These switches have their own rows, so the score counts them once (D5). Remove dangerous
        // roles lists who loses roles first.
        .filter(|(k, _)| {
            !OWN_ROWS.contains(&k.as_str()) && crate::overview::on(config, section_of(k))
        })
        // So has a Join Raid that only logs (`TEST_MODE_OFF`).
        .filter(|(k, _)| *k != "joinraid.action" || !raid_logs)
        .filter_map(|(k, w)| {
            let now = current(config, k);
            let line = format!("{}{k}", crate::rowmodel::PROFILE_LINE);
            let keep = kept.iter().any(|(i, s)| *i == line && *s == kept_as(&now));
            (!same(&now, w) && !stricter(k, &now, w) && !keep).then_some(Change {
                key: k.as_str(),
                now,
                wanted: w,
            })
        })
        .collect();
    // Website stays, so its Action stays Nothing ([`website`]): with another one no save is taken.
    let web = config["verification"]["mode"] == "Web";
    if web && !out.iter().any(|c| c.key == "verification.mode") {
        out.retain(|c| c.key != "verification.on_fail");
    }
    out
}

/// The kept lines (row id, what it said) of the `chosen` settings that are saved with that value,
/// for a person of `level`: each line needs the level its Keep on the Overview needs.
pub(crate) fn keep_lines(
    config: &Value,
    chosen: &serde_json::Map<String, Value>,
    level: Level,
) -> Vec<(String, String)> {
    changes_kept(config, &[])
        .into_iter()
        .filter(|c| chosen.get(c.key).is_some_and(|v| same(v, &c.now)))
        .map(|c| {
            (
                format!("{}{}", crate::rowmodel::PROFILE_LINE, c.key),
                kept_as(&c.now),
            )
        })
        .filter(|(id, _)| {
            level >= crate::rowmodel::need(Some(crate::rowmodel::KEEP), Some(id.as_str()))
        })
        .collect()
}

/// Profile keys with their own Overview row (`module_*`, `suspicion_off`, `backups_off`,
/// `enforce_permits`): the profile row leaves them out.
const OWN_ROWS: &[&str] = &[
    "backups.enabled",
    "misc.enforce_permits",
    "antinuke.enabled",
    "joingate.enabled",
    "joinraid.enabled",
    "verification.enabled",
    "automod.filters.suspicion.enabled",
];

/// The level the Fix of the profile row needs: the highest write bar of the sections it changes.
pub(crate) fn need(list: &[Change]) -> Level {
    list.iter()
        .map(|c| crate::access::write_bar(section_of(c.key)).0)
        .fold(Level::Admin, Level::max)
}

fn section_of(key: &str) -> &str {
    key.split('.').next().unwrap_or_default()
}

/// "1 day", "3 days".
fn count(n: i64, word: &str) -> String {
    format!("{n} {word}{}", if n == 1 { "" } else { "s" })
}

/// A number of seconds as short text.
fn span(secs: f64) -> String {
    let s = secs.round() as i64;
    match s {
        0 => "0 seconds".into(),
        s if s % 86_400 == 0 => count(s / 86_400, "day"),
        s if s % 3_600 == 0 => count(s / 3_600, "hour"),
        s if s % 60 == 0 => count(s / 60, "minute"),
        s => count(s, "second"),
    }
}

fn show(key: &str, v: &Value) -> String {
    match v {
        Value::Null => "not set".into(),
        Value::Bool(b) => if *b { "on" } else { "off" }.into(),
        Value::Number(n) => match n.as_f64() {
            Some(x) if key.ends_with("_ms") => span(x / 1000.0),
            Some(x) if key.ends_with("_secs") => span(x),
            _ => n.to_string(),
        },
        Value::String(s) if s.is_empty() => "strike system".into(),
        Value::String(s) => s.clone(),
        Value::Array(a) => count(a.len() as i64, "step"),
        Value::Object(_) => "set".into(),
    }
}

/// One line per change for the confirm: where it is, what it is now, what it becomes.
pub(crate) fn lines(list: &[Change]) -> Vec<String> {
    list.iter()
        .map(|c| {
            format!(
                "{}: {} to {}",
                name(c.key),
                show(c.key, &c.now),
                show(c.key, c.wanted)
            )
        })
        .collect()
}

/// Where a setting is, with the page name the sidebar uses: "Anti Nuke: Emoji deletions, Monitor this action".
fn name(key: &str) -> String {
    let title = match fields().get(key) {
        Some(f) if !f.group.is_empty() => format!("{}, {}", f.group, f.title),
        Some(f) => f.title.clone(),
        None => key.to_string(),
    };
    let sec = crate::schema::schema()
        .iter()
        .find(|s| s["name"] == section_of(key))
        .and_then(|s| s["title"].as_str().map(String::from))
        .unwrap_or_else(|| section_of(key).to_string());
    format!("{sec}: {title}")
}

/// What the page showed, so a press after someone else saved is refused instead of applying lines nobody saw.
pub(crate) fn digest(list: &[Change]) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for c in list {
        (c.key, c.now.to_string(), c.wanted.to_string()).hash(&mut h);
    }
    format!("{:x}", h.finish())
}

/// The profile row (None when the server already has every value) and the Backups row.
pub(crate) fn rows(config: &Value, kept: &[(String, String)]) -> Vec<Value> {
    let mut out = vec![];
    if config["backups"]["enabled"] != true {
        out.push(json!(Check {
            id: "backups_off".into(),
            severity: Severity::Warn,
            title: "Backups are off",
            detail: "Without a backup, Brim cannot put back the channels and roles an attacker deletes, and Panic mode has nothing to load. Backups stay inside Brim.".into(),
            fix: Some(Fix {
                label: "Turn on backups",
                role_id: None,
                channel_id: None,
                setting: Some(BACKUPS_FIX),
                move_under_bot: false,
            }),
            steps: vec![],
        }));
    }
    let list = changes_kept(config, kept);
    if !list.is_empty() {
        let mut row = json!(Check {
            id: "security_profile".into(),
            severity: Severity::Warn,
            title: "Security setup differs from the Setup wizard",
            detail: format!(
                "{} from the Setup wizard values. Brim changes only {}; everything else stays as you set it.",
                if list.len() == 1 { "1 setting differs".to_string() } else { format!("{} settings differ", list.len()) },
                if list.len() == 1 { "this one" } else { "these" },
            ),
            fix: Some(Fix {
                label: "Use Setup wizard values",
                role_id: None,
                channel_id: None,
                setting: Some(FIX),
                move_under_bot: false,
            }),
            steps: vec![],
        });
        // Each line has its own Keep: a kept line counts as fine while it holds that value.
        row["changes"] = json!(lines(&list)
            .into_iter()
            .zip(&list)
            .map(|(text, c)| json!({"text": text, "keep": {"label": "Keep", "setting": crate::rowmodel::KEEP,
                "role_id": format!("{}{}", crate::rowmodel::PROFILE_LINE, c.key), "shown": kept_as(&c.now),
                "what": format!("\u{201c}{}\u{201d} {}", name(c.key), show(c.key, &c.now))}}))
            .collect::<Vec<_>>());
        row["fix"]["shown"] = json!(digest(&list));
        row["fix"]["need"] = json!(match need(&list) {
            Level::Owner => 4,
            _ => 3,
        });
        out.push(row);
    }
    out
}

/// What "Turn on" of a part does besides its switch, in one sentence: the punishments among the
/// values it fills. None when it fills none.
fn also(config: &Value, section: &str) -> Option<String> {
    let mut on = config.clone();
    on[section]["enabled"] = json!(true);
    let filled = fill(&mut on, section);
    website(&mut on);
    let acts = |k: &str| filled.iter().any(|f| *f == format!("{section}.{k}"));
    let v = &on[section];
    match section {
        "antinuke" => filled
            .iter()
            .any(|k| k.starts_with("antinuke.limits."))
            .then(|| "Turn on also watches the actions the Setup wizard watches, and quarantines staff who go over a limit.".into()),
        "joingate" => {
            let list: Vec<String> = filled
                .iter()
                .filter_map(|k| k.strip_suffix(".enabled"))
                .filter(|k| at(&on, k)["enabled"] == true)
                .filter_map(|k| {
                    let f = fields().get(&format!("{k}.enabled"))?;
                    let action = at(&on, k)["action"].as_str()?.to_lowercase();
                    Some(format!("{} ({action})", f.group))
                })
                .collect();
            (!list.is_empty()).then(|| {
                format!(
                    "Turn on also starts these filters: {}.",
                    crate::overview::and_list(&list)
                )
            })
        }
        "automod" if !filled.is_empty() => Some(
            "Turn on also starts the filters the Setup wizard starts, which delete messages and punish who sends them.".into(),
        ),
        "raider_list" if acts("action") => {
            Some("Turn on also bans the accounts on the list.".into())
        }
        "joinraid" if acts("action") => {
            Some("Turn on also bans the accounts that join in a raid.".into())
        }
        "verification" if acts("on_fail") && v["on_fail"] == "Kick" => Some(format!(
            "Turn on also kicks members who do not verify in {}.",
            span(v["time_limit_ms"].as_f64().unwrap_or(0.0) / 1000.0)
        )),
        _ => None,
    }
}

/// Adds that sentence to the "is off" row of each part.
pub(crate) fn explain(rows: &mut [Value], config: &Value) {
    for r in rows {
        let Some((_, section, _)) = brim_antinuke::security::MODULES
            .iter()
            .find(|m| r["fix"]["setting"] == m.2)
        else {
            continue;
        };
        if let Some(text) = also(config, section) {
            r["detail"] = json!(format!(
                "{} {text}",
                r["detail"].as_str().unwrap_or_default()
            ));
        }
    }
}

/// Writes every recommended value of the parts that are on into `config`. Each changed section needs
/// its own write bar. Returns the changed keys; the caller validates the sections and saves.
pub(crate) fn apply(
    config: &mut Value,
    level: Level,
    shown: Option<&str>,
    kept: &[(String, String)],
) -> Result<Vec<&'static str>, ApiError> {
    let list = changes_kept(config, kept);
    if shown.is_some_and(|d| d != digest(&list)) {
        return Err(ApiError::BadRequest(
            "The settings changed since this page loaded. Reload the page and look at the list again.".into(),
        ));
    }
    let mut sections: Vec<&str> = list.iter().map(|c| section_of(c.key)).collect();
    sections.dedup();
    sections.sort_unstable();
    sections.dedup();
    for s in &sections {
        if level < crate::access::write_bar(s).0 {
            return Err(ApiError::Forbidden(
                "only the owner or an Extra Owner can use the Setup wizard values",
            ));
        }
    }
    let mut done = vec![];
    for c in &list {
        let mut cur = &mut *config;
        for k in c.key.split('.') {
            if !cur.is_object() {
                // An old Join Gate filter text keeps its action.
                *cur = match cur.as_str() {
                    Some(old) => json!({"enabled": true, "action": old}),
                    None => json!({}),
                };
            }
            cur = &mut cur[k];
        }
        *cur = c.wanted.clone();
        done.push(c.key);
    }
    Ok(done)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every part on, with no other value saved.
    fn all_on() -> Value {
        let mut c = json!({"panic": {"executors": 1}, "raider_list": {"enabled": true}});
        for sec in [
            "antinuke",
            "backups",
            "automod",
            "joingate",
            "joinraid",
            "verification",
        ] {
            c[sec]["enabled"] = json!(true);
        }
        c
    }

    /// Off on purpose: none of its values is a difference, and the Fix leaves it off.
    #[test]
    fn a_part_that_is_off_has_no_line_and_stays_off() {
        assert!(changes(&json!({}))
            .iter()
            .all(|c| section_of(c.key) == "misc"));
        let mut c = all_on();
        c["panic"] = json!({"executors": 0, "heat_algorithm": false});
        c["raider_list"] = json!({"enabled": false, "action": "kick"});
        c["automod"] = json!({"enabled": false});
        c["modules"] = json!({"server_joins": false});
        let l = changes(&c);
        let on = |c: &Change| ["antinuke", "misc"].contains(&section_of(c.key));
        assert!(l.iter().all(on), "{:?}", lines(&l));
        let before = c.clone();
        assert!(!apply(&mut c, Level::Owner, None, &[]).unwrap().is_empty());
        for sec in ["panic", "raider_list", "automod", "modules", "joingate"] {
            assert_eq!(c[sec], before[sec], "{sec}");
        }
    }

    /// Website is kept and its Action must be Nothing: the Fix leaves that, or its save is refused.
    #[test]
    fn a_kept_website_keeps_its_action() {
        let mut c = all_on();
        c["lockdown"] = json!({"main_roles": ["5"]});
        c["verification"] = json!({"enabled": true, "mode": "Web", "on_fail": "Nothing"});
        let mode = format!("{}verification.mode", crate::rowmodel::PROFILE_LINE);
        let kept = [(mode, kept_as(&json!("Web")))];
        let mut to = c.clone();
        let done = apply(&mut to, Level::Owner, None, &kept).unwrap();
        assert!(!done.is_empty() && !done.contains(&"verification.on_fail"));
        assert_eq!(brim_automod::join::web_mode_error(&to), None);
        // Without the Keep both change together.
        let done = apply(&mut c, Level::Owner, None, &[]).unwrap();
        assert!(done.contains(&"verification.mode") && done.contains(&"verification.on_fail"));
    }

    #[test]
    fn a_join_raid_that_only_logs_has_one_row() {
        let line = |c: Value| changes(&c).iter().any(|x| x.key == "joinraid.action");
        assert!(!line(
            json!({"joinraid": {"enabled": true, "action": "Log"}})
        ));
        assert!(line(
            json!({"joinraid": {"enabled": true, "action": "Kick"}})
        ));
        assert!(!line(
            json!({"joinraid": {"enabled": false, "action": "Log"}})
        ));
    }

    /// Every join counts by default, so ten friends in three hours are a raid. The row says it, the
    /// Fix sets it, and the owner may keep a value of their own.
    #[test]
    fn a_raid_that_counts_every_join_is_a_line_of_the_row() {
        const KEY: &str = "joinraid.suspicious_only";
        let line = |c: &Value| changes(c).into_iter().find(|x| x.key == KEY);
        for own in [
            json!({"enabled": true}),
            json!({"enabled": true, "suspicious_only": false}),
        ] {
            let mut c = json!({ "joinraid": own });
            let l = lines(&[line(&c).unwrap()]);
            assert_eq!(l, ["Join Raid: Suspicious accounts only: off to on"]);
            let kept = [(
                format!("{}{KEY}", crate::rowmodel::PROFILE_LINE),
                kept_as(&json!(false)),
            )];
            assert!(changes_kept(&c, &kept).iter().all(|x| x.key != KEY));
            apply(&mut c, Level::Owner, None, &[]).unwrap();
            assert_eq!(c["joinraid"]["suspicious_only"], json!(true));
            assert!(line(&c).is_none());
        }
    }

    #[test]
    fn every_recommended_value_names_a_real_setting() {
        for (k, w) in wanted() {
            let f = fields()
                .get(k)
                .unwrap_or_else(|| panic!("{k} is no setting"));
            // A saved value must read back: the type of the default is the type of the value.
            if !f.default.is_null() && !w.is_array() {
                assert_eq!(
                    f.default.is_string(),
                    w.is_string(),
                    "{k} has another type than its default"
                );
            }
            let (sec, path) = k.split_once('.').unwrap();
            let mut doc = json!({});
            let mut cur = &mut doc;
            let parts: Vec<_> = path.split('.').collect();
            for p in &parts[..parts.len() - 1] {
                cur = &mut cur[*p];
            }
            cur[parts[parts.len() - 1]] = w.clone();
            crate::api::validate(sec, &doc, &Value::Null)
                .unwrap_or_else(|e| panic!("{k} = {w} is refused: {e:?}"));
        }
    }

    #[test]
    fn the_profile_row_lists_only_what_differs() {
        let mut c = all_on();
        let all = apply(&mut c, Level::Owner, None, &[]).unwrap();
        assert!(all.len() > 40, "{}", all.len());
        assert!(changes(&c).is_empty(), "applied once, nothing is left");
        assert!(rows(&c, &[]).is_empty());
        // One value changed back shows once, with what it is and what it becomes.
        c["verification"]["time_limit_ms"] = json!(120_000);
        c["joinraid"].as_object_mut().unwrap().remove("count");
        let l = lines(&changes(&c));
        assert_eq!(l.len(), 1, "{l:?}");
        assert!(l[0].contains("2 minutes to 5 minutes"), "{}", l[0]);
        // A value saved in the older unit counts as saved: 7 days is not the 5 days wanted.
        let mut old = json!({"joingate": {"min_age_days": 7}});
        assert_eq!(
            current(&old, "joingate.min_age_override_ms"),
            json!(7 * 86_400_000)
        );
        old["joingate"]["min_age_override_ms"] = json!(432_000_000);
        assert_eq!(
            current(&old, "joingate.min_age_override_ms"),
            json!(432_000_000)
        );
    }

    #[test]
    fn a_missing_switch_is_off_and_a_lower_level_is_refused() {
        assert_eq!(current(&json!({}), "antinuke.enabled"), json!(false));
        assert!(apply(&mut all_on(), Level::Admin, None, &[]).is_err());
        let mut c = all_on();
        apply(&mut c, Level::Owner, None, &[]).unwrap();
        // A value equal to the bot's default is not written: it is not a difference.
        assert_eq!(c["joingate"]["unverified_bot"]["enabled"], json!(true));
        assert!(c["joingate"]["unverified_bot"]["action"].is_null());
    }

    /// An old Join Gate filter (one text) is on with that action, and the Fix keeps the action.
    /// Ban is stricter than the recommended Kick, so it is no difference (question 9).
    #[test]
    fn an_old_join_gate_filter_keeps_its_action() {
        let mut c = json!({"joingate": {"enabled": true, "spammer": "Ban"}});
        assert_eq!(current(&c, "joingate.spammer.enabled"), json!(true));
        let l = lines(&changes(&c));
        assert!(!l.iter().any(|x| x.contains("Suspected spammer")), "{l:?}");
        apply(&mut c, Level::Owner, None, &[]).unwrap();
        assert_eq!(c["joingate"]["spammer"], json!("Ban"));
        let mut t = json!({"joingate": {"enabled": true, "spammer": "Timeout"}});
        assert!(lines(&changes(&t))
            .iter()
            .any(|x| x.contains("Timeout to Kick")));
        apply(&mut t, Level::Owner, None, &[]).unwrap();
        assert_eq!(t["joingate"]["spammer"]["action"], json!("Kick"));
    }

    #[test]
    fn an_off_row_says_which_punishments_turn_on_adds() {
        let row = |c: &Value, setting: &str| {
            let mut r = [json!({"detail": "Off.", "fix": {"setting": setting}})];
            explain(&mut r, c);
            r[0]["detail"].as_str().unwrap().to_string()
        };
        let none = json!({});
        let gate = row(&none, "enable_joingate");
        assert!(gate.contains("Account age (kick)"), "{gate}");
        assert!(!gate.contains("(log)"), "{gate}");
        assert!(row(&none, "enable_antinuke").contains("quarantines staff"));
        assert!(row(&none, "enable_joinraid").contains("bans the accounts"));
        assert!(row(&none, "enable_verification").ends_with("do not verify in 5 minutes."));
        // Saved values are kept, so there is nothing to say about them.
        let saved = json!({"joinraid": {"action": "Kick"}, "verification": {"on_fail": "Kick"}});
        assert_eq!(row(&saved, "enable_joinraid"), "Off.");
        assert_eq!(row(&saved, "enable_verification"), "Off.");
        assert_eq!(row(&none, "backups_on"), "Off.");
    }

    #[test]
    fn a_press_after_another_save_is_refused() {
        let c = all_on();
        let d = digest(&changes(&c));
        assert!(apply(&mut c.clone(), Level::Owner, Some(&d), &[]).is_ok());
        assert!(apply(&mut c.clone(), Level::Owner, Some("0"), &[]).is_err());
        assert!(!changes(&c).iter().any(|c| c.key == "misc.enforce_permits"));
    }

    /// Stricter values are fine; a kept line counts as fine while it holds the kept value.
    #[test]
    fn stricter_and_kept_lines_are_fine() {
        let mut c = all_on();
        apply(&mut c, Level::Owner, None, &[]).unwrap();
        c["automod"]["auto_lockdown"]["enabled"] = json!(true);
        c["joinraid"]["action"] = json!("Ban");
        c["raider_list"]["action"] = json!("kick");
        let l = changes(&c);
        assert_eq!(l.len(), 1, "only the weaker raider list action differs");
        let key = format!("{}raider_list.action", crate::rowmodel::PROFILE_LINE);
        let kept = vec![(key.clone(), kept_as(&json!("kick")))];
        assert!(changes_kept(&c, &kept).is_empty());
        assert!(rows(&c, &kept)
            .iter()
            .all(|r| r["id"] != "security_profile"));
        // Changed after the keep: a difference again.
        c["raider_list"]["action"] = json!("delete");
        assert_eq!(changes_kept(&c, &kept).len(), 1);
        let r = rows(&c, &kept);
        let p = r.iter().find(|r| r["id"] == "security_profile").unwrap();
        assert_eq!(p["changes"][0]["keep"]["role_id"], key);
        assert_eq!(p["fix"]["need"], 4, "Raider List is an owner section");
    }

    #[test]
    fn a_picked_value_is_kept_only_at_the_level_of_its_keep() {
        let c = json!({"antinuke": {"enabled": true, "prune": false}, "joinraid": {"enabled": true, "count": 40}});
        let chosen = json!({"antinuke.prune": false, "joinraid.count": 40});
        let n = |l| keep_lines(&c, chosen.as_object().unwrap(), l).len();
        assert_eq!(n(Level::Owner), 2);
        assert_eq!(n(Level::Admin), 1, "Anti Nuke is an owner section");
    }

    #[test]
    fn backups_have_their_own_row() {
        let r = rows(&json!({"backups": {"enabled": false}}), &[]);
        assert!(r.iter().any(|r| r["id"] == "backups_off"));
        assert!(!changes(&json!({}))
            .iter()
            .any(|c| c.key == "backups.enabled"));
    }
}
