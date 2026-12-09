//! The three-way merge of two edits of the Channel Setup draft, shared by the server (another tab
//! saved first) and the page (a refused edit, with later edits made while it was on its way). No
//! dependency but `serde_json`, because the page builds this file too.
use serde_json::{Map, Value};

/// `mine` is `base` with my edits; `current` is `base` with someone else's. What only I changed
/// comes from `mine`, what only they changed from `current`; a leaf both changed is mine. Objects
/// merge key by key, so two edits of one channel keep both when they touch different fields.
/// None means the value is gone.
pub fn merge(current: Option<&Value>, base: Option<&Value>, mine: Option<&Value>) -> Option<Value> {
    if mine == base {
        return current.cloned();
    }
    if current == base {
        return mine.cloned();
    }
    let (Some(Value::Object(c)), Some(Value::Object(m))) = (current, mine) else {
        return mine.cloned();
    };
    let empty = Map::new();
    let b = base.and_then(Value::as_object).unwrap_or(&empty);
    let keys: std::collections::BTreeSet<&String> =
        c.keys().chain(b.keys()).chain(m.keys()).collect();
    let out: Map<String, Value> = keys
        .into_iter()
        .filter_map(|k| Some((k.clone(), merge(c.get(k), b.get(k), m.get(k))?)))
        .collect();
    Some(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn run(c: Value, b: Value, m: Value) -> Value {
        merge(Some(&c), Some(&b), Some(&m)).unwrap()
    }

    #[test]
    fn edits_of_different_channels_both_stay() {
        let b = json!({"items": {"1": {"name": "a"}}});
        let c = json!({"items": {"1": {"name": "a"}, "2": {"delete": true}}});
        let m = json!({"items": {"1": {"name": "b"}}});
        assert_eq!(
            run(c, b, m),
            json!({"items": {"1": {"name": "b"}, "2": {"delete": true}}})
        );
    }

    #[test]
    fn two_edits_of_one_channel_keep_both_fields() {
        let b = json!({"items": {"1": {}}});
        let c = json!({"items": {"1": {"access": {"staff": true}}}});
        let m = json!({"items": {"1": {"name": "x"}}});
        assert_eq!(
            run(c, b, m),
            json!({"items": {"1": {"access": {"staff": true}, "name": "x"}}})
        );
    }

    #[test]
    fn a_value_both_changed_is_mine_and_what_i_removed_is_gone() {
        let b = json!({"items": {"1": {"name": "a"}, "2": {"delete": true}}});
        let c = json!({"items": {"1": {"name": "c"}, "2": {"delete": true}}});
        let m = json!({"items": {"1": {"name": "m"}}});
        assert_eq!(run(c, b, m), json!({"items": {"1": {"name": "m"}}}));
    }

    #[test]
    fn what_i_did_not_touch_follows_the_other_edit() {
        let b = json!({"items": {"1": {"name": "a"}}});
        let c = json!({"items": {}});
        assert_eq!(run(c.clone(), b.clone(), b), c);
    }
}
