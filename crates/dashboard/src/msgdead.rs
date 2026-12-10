//! Buttons of saved messages whose target does not exist: a form, giveaway, repeating giveaway or
//! ticket type that is gone (`brim_core::msgsend::dead`). The Overview names the message; the bot
//! greys the button out on recent copies (`crates/bot/src/msgrun/dead.rs`).
use crate::{ApiError, AppState};
use brim_antinuke::security::{Check, Severity};
use brim_core::msgsend::dead::{dead, KINDS};
use serde_json::Value;
use sqlx::PgPool;
use std::collections::HashMap;

/// Whether the Overview counts the button as dead. An ended giveaway is not (owner decision
/// 2026-12-09, question 44): its button gets greyed and a press gets a private answer, but
/// nothing is wrong with the message. A deleted giveaway still counts.
async fn counts(db: &PgPool, guild: i64, action: &str, config: &Value) -> sqlx::Result<bool> {
    match action.strip_prefix("giveaway:").map(str::parse::<i64>) {
        Some(Ok(id)) => {
            sqlx::query_scalar(
                "select not exists(select 1 from giveaways where id = $1 and guild_id = $2)",
            )
            .bind(id)
            .bind(guild)
            .fetch_one(db)
            .await
        }
        _ => dead(db, guild, action, config).await,
    }
}

/// What the dead target is, for a sentence.
fn what(action: &str) -> &'static str {
    match action.split_once(':').map_or("", |k| k.0) {
        "form" => "a form",
        "giveaway" => "a deleted giveaway",
        "giveaway_plan" => "a repeating giveaway",
        _ => "a ticket type",
    }
}

/// Overview: saved messages with a button for something that does not exist. Fix opens the
/// message (the row links to it); nothing changes by itself.
pub(crate) async fn overview_check(
    st: &AppState,
    guild: i64,
    config: &Value,
) -> Result<Vec<Check>, ApiError> {
    let rows: Vec<(i64, String, String)> = sqlx::query_as(sqlx::AssertSqlSafe(format!(
        "select e.id, e.name, a #>> '{{}}' from embeds e,
           jsonb_path_query(e.message, '$.components[*].components[*].action ? (@ like_regex \"{KINDS}\")') a
         where e.guild_id = $1 order by e.name, e.id limit 500"
    )))
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    let mut known: HashMap<String, bool> = HashMap::new();
    let mut out: Vec<(i64, String, Vec<&'static str>)> = vec![];
    for (id, name, action) in rows {
        let gone = match known.get(&action) {
            Some(g) => *g,
            None => {
                let g = counts(&st.db, guild, &action, config).await?;
                known.insert(action.clone(), g);
                g
            }
        };
        if !gone {
            continue;
        }
        match out.last_mut().filter(|o| o.0 == id) {
            Some(o) => o.2.push(what(&action)),
            None => out.push((id, name, vec![what(&action)])),
        }
    }
    Ok(out
        .into_iter()
        .take(10)
        .map(|(id, name, mut gone)| {
            gone.dedup();
            Check {
                id: format!("message_dead_button_{id}"),
                severity: Severity::Warn,
                title: "A message has a button for something that does not exist",
                detail: format!(
                    "“{name}” has a button for {}. Brim greys the button out on copies sent in the last 30 days, and a press on an older copy gets a short answer.",
                    gone.join(" and ")
                ),
                fix: None,
                steps: brim_antinuke::security::steps("message_dead_button"),
            }
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn says_what_is_missing() {
        assert_eq!(what("form:1"), "a form");
        assert_eq!(what("ticket:help"), "a ticket type");
    }

    /// A button for a form that is gone shows in Overview; a form that exists, a closed form and
    /// a ticket type that is off do not.
    #[tokio::test]
    async fn the_overview_names_a_message_with_a_dead_button() {
        let Some((st, _, g)) = crate::api::g3_handler_tests::setup(9_410_000).await else {
            return;
        };
        let body = json!({"components": [{"type": 1, "components": [
            {"type": 2, "style": 1, "label": "A", "action": "form:9000001"},
            {"type": 2, "style": 1, "label": "B", "action": "giveaway:9000002"},
            {"type": 2, "style": 1, "label": "C", "action": "answer"}]}]});
        let e: i64 = sqlx::query_scalar(
            "insert into embeds (guild_id, name, message, updated_by) values ($1, 'Join', $2, 7) returning id",
        )
        .bind(g)
        .bind(&body)
        .fetch_one(&st.db)
        .await
        .unwrap();
        let config = json!({"tickets": {"panels": [{"id": "help"}]}});
        let rows = overview_check(&st, g, &config).await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, format!("message_dead_button_{e}"));
        assert!(rows[0].detail.contains("“Join”") && rows[0].detail.contains("a form"));
        assert!(dead(&st.db, g, "ticket:gone", &config).await.unwrap());
        assert!(!dead(&st.db, g, "ticket:help", &config).await.unwrap());
        assert!(!dead(&st.db, g, "rules", &config).await.unwrap());
        sqlx::query("delete from embeds where guild_id = $1")
            .bind(g)
            .execute(&st.db)
            .await
            .unwrap();
    }
}
