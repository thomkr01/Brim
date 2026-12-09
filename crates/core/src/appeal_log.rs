//! Edits of an appeal's log post in Discord. The bot makes every edit (job [`JOB`]), so a note
//! from the member and a decision never write the post at the same time.
use anyhow::Result;
use serde_json::{json, Value};
use sqlx::PgPool;

/// Payload `{"id", "name", "value", "close", "color"}`: adds the field `name` to the log of
/// appeal `id`; `close` also takes its buttons off, `color` sets the embed colour.
pub const JOB: &str = "appeal_log";

/// Queues an edit of the appeal's log post.
pub async fn queue(
    db: &PgPool,
    guild: i64,
    id: i64,
    name: &str,
    value: &str,
    close: bool,
    color: Option<u32>,
) -> Result<()> {
    let p = json!({"id": id, "name": name, "value": value, "close": close, "color": color});
    crate::jobs::enqueue(db, guild, JOB, p, chrono::Utc::now().timestamp()).await?;
    Ok(())
}

/// Adds a field to the log's first embed. A log without an embed is left as it is (`embeds[0]`
/// would panic and kill `decide` before the verdict DM). An addition (`last` false) is cut short and
/// left out once the log is long, so the Decision field always fits.
pub fn add_field(embeds: &mut Value, name: &str, value: &str, last: bool) {
    let Some(e) = embeds.get_mut(0).and_then(Value::as_object_mut) else {
        return;
    };
    // Discord refuses the whole PATCH (buttons stay) for a value over 1024, a 26th field or an
    // embed over 6000 characters in all.
    let size = |v: &Value| v.as_str().map_or(0, |s| s.chars().count());
    let used = size(&e.get("description").cloned().unwrap_or_default())
        + e.get("fields").and_then(Value::as_array).map_or(0, |f| {
            f.iter().map(|f| size(&f["name"]) + size(&f["value"])).sum()
        });
    let (cap, room, max) = if last {
        (1024, 25, usize::MAX)
    } else {
        (300, 24, 4000)
    };
    let mut value: String = value.chars().take(cap).collect();
    if value.is_empty() {
        value = "-".into();
    }
    if let Some(fields) = e.entry("fields").or_insert(json!([])).as_array_mut() {
        if fields.len() < room && used + value.chars().count() <= max {
            fields.push(json!({"name": name, "value": value, "inline": false}));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decision_on_logs_of_any_shape() {
        let d = json!({"name": "Decision", "value": "Denied", "inline": false});
        for (mut embeds, want) in [
            (json!([]), json!([])),
            (Value::Null, Value::Null),
            (json!("x"), json!("x")),
            (json!([5]), json!([5])),
            (json!([{}]), json!([{"fields": [d]}])),
            (json!([{"fields": 1}]), json!([{"fields": 1}])),
            (json!([{"fields": [d]}]), json!([{"fields": [d, d]}])),
        ] {
            add_field(&mut embeds, "Decision", "Denied", true);
            assert_eq!(embeds, want);
        }
        let mut long = json!([{}]);
        add_field(&mut long, "Decision", &"x".repeat(1100), true);
        assert_eq!(
            long[0]["fields"][0]["value"]
                .as_str()
                .unwrap()
                .chars()
                .count(),
            1024
        );
        let mut full = json!([{"fields": vec![d.clone(); 25]}]);
        add_field(&mut full, "Decision", "Denied", true);
        assert_eq!(full[0]["fields"].as_array().unwrap().len(), 25);
        // An addition keeps the last field and room for the Decision field.
        let mut near = json!([{"fields": vec![d.clone(); 24]}]);
        add_field(&mut near, "Added by the member", "more", false);
        assert_eq!(near[0]["fields"].as_array().unwrap().len(), 24);
        let mut long = json!([{"description": "x".repeat(3900)}]);
        add_field(&mut long, "Added by the member", &"y".repeat(500), false);
        assert!(long[0]
            .get("fields")
            .is_none_or(|f| f.as_array().unwrap().is_empty()));
        let mut short = json!([{}]);
        add_field(&mut short, "Added by the member", &"y".repeat(500), false);
        assert_eq!(short[0]["fields"][0]["value"].as_str().unwrap().len(), 300);
    }
}
