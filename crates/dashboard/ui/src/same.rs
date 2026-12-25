//! The one answer to "is anything changed?": a save bar, the leave guard and an editor compare what
//! the page holds with what is saved through [`same`] or [`same_draft`], and a settings field that
//! is set back gets its saved value again through [`write`]. A plain `==` on two JSON values
//! counts a list in another order, a missing value and 5.0 beside 5 as changes.
use crate::form::{get_path, set_path};
use serde_json::Value;

/// The lists with no order of their own, by their key: people switch their entries on and off and
/// never sort them. A list that is not here keeps its order: a new order is a change.
const NO_ORDER: [&str; 35] = [
    // Permits.
    "eo",
    "ta",
    "members",
    "perms",
    "whitelist",
    // Members, roles and channels picked for a setting.
    "users",
    "roles",
    "ids",
    "channels",
    "categories",
    "ignored_users",
    "ignored_roles",
    "ignored_channels",
    "quarantine_whitelist",
    "ticket_categories",
    "partner_channels",
    "whitelisted_categories",
    "webhooks",
    "main_roles",
    "warned_roles",
    "ping_roles",
    "roles_on_submit",
    "never",
    // Forms, appeals and giveaways.
    "blocked",
    "blocked_roles",
    "required",
    "bypass",
    // Discord AutoMod rules.
    "exempt_roles",
    "exempt_channels",
    "presets",
    "bot_actions",
    // Chips and ticks.
    "events",
    "info_kinds",
    "aliases",
    "extra",
];
/// Switches that are off while nothing is stored.
const OFF_WHEN_MISSING: [&str; 2] = ["long", "multi"];

/// True when two saved values mean the same: a missing key is null, a number is its value, and a
/// list with no order may stand in any order.
pub fn same(a: &Value, b: &Value) -> bool {
    eq("", a, b, false)
}

/// [`same`] for an editor's draft, where an emptied box or list is the same as one never filled.
pub fn same_draft(a: &Value, b: &Value) -> bool {
    eq("", a, b, true)
}

fn blank(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::String(s) => s.is_empty(),
        Value::Array(a) => a.is_empty(),
        _ => false,
    }
}

fn eq(key: &str, a: &Value, b: &Value, draft: bool) -> bool {
    let off = |v: &Value| v.is_null() || *v == false;
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            x.iter()
                .all(|(k, v)| eq(k, v, y.get(k).unwrap_or(&Value::Null), draft))
                && y.iter()
                    .all(|(k, v)| x.contains_key(k) || eq(k, &Value::Null, v, draft))
        }
        (Value::Object(x), Value::Null) | (Value::Null, Value::Object(x)) => {
            x.iter().all(|(k, v)| eq(k, v, &Value::Null, draft))
        }
        (Value::Array(x), Value::Array(y)) => {
            x.len() == y.len()
                && if NO_ORDER.contains(&key) {
                    any_order(x, y, draft)
                } else {
                    x.iter().zip(y).all(|(v, w)| eq("", v, w, draft))
                }
        }
        (Value::Number(x), Value::Number(y)) => {
            x == y
                || (x.is_f64() || y.is_f64())
                    && x.as_f64().zip(y.as_f64()).is_some_and(|(x, y)| {
                        // A percent typed and divided by 100 can miss the stored number by a hair.
                        (x - y).abs() <= 1e-12 * x.abs().max(y.abs())
                    })
        }
        _ => {
            a == b
                || draft && blank(a) && blank(b)
                || OFF_WHEN_MISSING.contains(&key) && off(a) && off(b)
        }
    }
}

/// The same entries, each as often, in any order.
fn any_order(x: &[Value], y: &[Value], draft: bool) -> bool {
    let mut left: Vec<&Value> = y.iter().collect();
    x.len() == y.len()
        && x.iter().all(|v| {
            left.iter()
                .position(|w| eq("", v, w, draft))
                .map(|i| left.swap_remove(i))
                .is_some()
        })
}

/// True when the field `key` of `kind` shows `a` and `b` alike; null shows `default`.
fn shows_alike(key: &str, kind: &str, default: &Value, a: &Value, b: &Value) -> bool {
    let of = |v: &'_ Value| {
        if v.is_null() {
            default.clone()
        } else {
            v.clone()
        }
    };
    let (a, b) = (of(a), of(b));
    match kind {
        "bool" => a.as_bool().unwrap_or(false) == b.as_bool().unwrap_or(false),
        "color" => {
            let c = |v: &Value| crate::colorpick::parse(v.as_str().unwrap_or(""));
            c(&a) == c(&b) && (c(&a).is_some() || a == b)
        }
        _ => eq(key, &a, &b, true),
    }
}

/// Writes `x` at `path`. A field that shows its saved value again holds what is saved: that order,
/// or nothing at all when nothing was stored.
pub fn write(v: &mut Value, saved: &Value, path: &str, kind: &str, default: &Value, x: Value) {
    let was = get_path(saved, path);
    let key = path.rsplit('.').next().unwrap_or(path);
    if !shows_alike(key, kind, default, &was, &x) {
        return set_path(v, path, x);
    }
    set_path(v, path, was.clone());
    // Null is not "nothing stored" for the bot: it refuses a switch that is null.
    if let (true, Some((at, key))) = (was.is_null(), path.rsplit_once('.')) {
        let mut parent = get_path(v, at);
        if let Some(o) = parent.as_object_mut() {
            o.remove(key);
            set_path(v, at, parent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const ID_A: &str = "300000000000000001";
    const ID_B: &str = "300000000000000002";

    #[test]
    fn a_value_set_back_is_no_change() {
        let ids = |a: &str, b: &str| json!({"roles": [a, b]});
        let (a, b) = (ID_A, ID_B);
        assert!(same(&ids(a, b), &ids(b, a)));
        assert!(same(
            &json!({"perms": ["ban", "kick"]}),
            &json!({"perms": ["kick", "ban"]})
        ));
        assert!(same(&json!({"x": {"y": null}}), &json!({})));
        assert!(same(&json!({"n": 5}), &json!({"n": 5.0})));
        assert!(same(&json!(0.123), &json!(12.3 / 100.0)));
        assert!(same_draft(&json!({"t": "", "l": []}), &json!({"t": null})));
        assert!(same(&json!([{"multi": false}]), &json!([{}])));
    }

    #[test]
    fn a_real_change_stays_a_change() {
        let (a, b) = (ID_A, ID_B);
        assert!(!same(&json!({"roles": [a]}), &json!({"roles": [a, b]})));
        assert!(!same(
            &json!({"roles": [a, a, b]}),
            &json!({"roles": [a, b, b]})
        ));
        assert!(!same(&json!({"on": false}), &json!({})));
        assert!(!same(&json!({"required": false}), &json!({})));
        assert!(!same(&json!({"l": []}), &json!({})));
        assert!(!same(&json!({"t": ""}), &json!({"t": "x"})));
        assert!(!same(
            &json!(9007199254740993_i64),
            &json!(9007199254740992_i64)
        ));
        // An order that people set and see.
        let swapped = |a: Value, b: Value| {
            for key in ["options", "custom", "fields", "embeds", "components", "items", "types"] {
                let (x, y) = (json!({key: [a, b]}), json!({key: [b, a]}));
                assert!(!same(&x, &y) && !same_draft(&x, &y), "{key}");
            }
        };
        swapped(json!("a"), json!("b"));
        swapped(json!({"name": "a", "perms": ["ban"]}), json!({"name": "b", "perms": ["ban"]}));
        swapped(json!({"role": ID_A}), json!({"role": ID_B}));
        // Ids too: only the key says that a list has no order.
        swapped(json!(ID_A), json!(ID_B));
        let priority = |a, b| json!({"priority": [a, b]});
        assert!(!same(&priority(ID_A, ID_B), &priority(ID_B, ID_A)));
        assert!(!same(&json!(2_000_000_000), &json!(2_000_000_000.5)));
    }

    #[test]
    fn a_field_set_back_holds_the_saved_value() {
        let saved = json!({"r": {"categories": ["raid", "nuke"], "steps": [ID_A, ID_B], "n": 5}});
        let back = |p: &str, kind: &str, d: Value, x: Value| {
            let mut v = saved.clone();
            set_path(&mut v, p, json!("changed"));
            write(&mut v, &saved, p, kind, &d, x);
            assert_eq!(same(&v, &saved), v == saved);
            get_path(&v, p)
        };
        assert_eq!(
            back("r.categories", "multi", Value::Null, json!(["nuke", "raid"])),
            json!(["raid", "nuke"])
        );
        // Priority order: the field keeps the new one.
        assert_eq!(
            back("r.steps", "roles", Value::Null, json!([ID_B, ID_A])),
            json!([ID_B, ID_A])
        );
        assert_eq!(
            back("r.categories", "multi", Value::Null, json!(["nuke"])),
            json!(["nuke"])
        );
        // Never saved: off, empty and the default all go back to nothing stored.
        assert_eq!(back("r.on", "bool", Value::Null, json!(false)), Value::Null);
        assert_eq!(back("r.on", "bool", json!(true), json!(true)), Value::Null);
        assert_eq!(
            back("r.on", "bool", json!(true), json!(false)),
            json!(false)
        );
        assert_eq!(back("r.list", "roles", Value::Null, json!([])), Value::Null);
        assert_eq!(back("r.text", "text", Value::Null, json!("")), Value::Null);
        assert_eq!(back("r.list", "list", json!(["a"]), json!([])), json!([]));
        assert_eq!(
            back("r.c", "color", json!("#ff0000"), json!("#FF0000")),
            Value::Null
        );
    }
}
