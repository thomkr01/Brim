//! The "Automation" tab of Custom messages: one list of everything that posts a saved message by
//! itself (schedules, triggers, sticky messages and tags), each with the message it posts. The
//! rows are made and changed on the message's own Automation tab.
use crate::{
    access::Level,
    api::{self, Res},
    auth::Sess,
    AppState,
};
use axum::{
    extract::{Path, State},
    routing::get,
    Json, Router,
};
use brim_core::msgsched;
use chrono::{DateTime, Utc};
use serde_json::{json, Value};

pub fn routes() -> Router<AppState> {
    Router::new().route("/api/guilds/{guild}/embeds/automation", get(list))
}

/// What a schedule does, one line each ("every day at 09:00").
fn schedule_what(spec: &Value, now: DateTime<Utc>) -> String {
    msgsched::parse(spec, now)
        .map(|p| {
            p.lines
                .iter()
                .map(msgsched::describe)
                .collect::<Vec<_>>()
                .join("; ")
        })
        .unwrap_or_default()
}

/// The words and patterns of a trigger that are on, as typed.
fn trigger_what(spec: &Value) -> String {
    let on = |k: &str| -> Vec<String> {
        spec[k]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|w| w["on"].as_bool().unwrap_or(true))
            .filter_map(|w| w["text"].as_str().map(str::trim))
            .filter(|t| !t.is_empty())
            .map(|t| format!("“{t}”"))
            .collect()
    };
    let mut all = on("words");
    all.extend(on("patterns"));
    let dm = spec["answer"] == "dm";
    format!(
        "{}{}",
        if all.is_empty() {
            "no words on".into()
        } else {
            all.join(", ")
        },
        if dm { ", answered by DM" } else { "" }
    )
}

/// The channel ids a trigger watches.
fn ids(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|x| {
            x.as_str()
                .map(String::from)
                .or_else(|| x.as_u64().map(|n| n.to_string()))
        })
        .collect()
}

async fn list(State(st): State<AppState>, s: Sess, Path(guild): Path<i64>) -> Res {
    api::require(&st, &s, guild, Level::Viewer, false).await?;
    let now = Utc::now();
    #[allow(clippy::type_complexity)]
    let rules: Vec<(
        i64,
        i64,
        String,
        String,
        bool,
        Option<i64>,
        Value,
        Option<DateTime<Utc>>,
        Option<String>,
    )> = sqlx::query_as(
        "select r.id, e.id, e.name, r.kind, r.enabled, r.channel_id, r.spec, r.next_at, r.issue
             from message_rules r join embeds e on e.id = r.embed_id
             where r.guild_id = $1 and e.guild_id = $1 order by lower(e.name), r.id",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    #[allow(clippy::type_complexity)]
    let stickies: Vec<(i64, i64, String, String, i16, bool, bool, Option<String>)> = sqlx::query_as(
        "select k.id, e.id, e.name, k.channel_id::text, k.position, k.bots, k.enabled, k.issue
         from sticky_msgs k join embeds e on e.id = k.embed_id
         where k.guild_id = $1 and e.guild_id = $1 order by lower(e.name), k.channel_id, k.position",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    let tags: Vec<(i64, String, String)> = sqlx::query_as(
        "select id, name, tag from embeds where guild_id = $1 and tag is not null order by tag",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    let mut out: Vec<Value> = rules
        .into_iter()
        .map(|(id, embed, name, kind, on, ch, spec, next, issue)| {
            let (what, channels) = if kind == "schedule" {
                (
                    schedule_what(&spec, now),
                    ch.map(|c| vec![c.to_string()]).unwrap_or_default(),
                )
            } else {
                (trigger_what(&spec), ids(&spec["channels"]))
            };
            json!({
                "kind": kind, "id": id, "embed": embed, "name": name, "enabled": on,
                "what": what, "channels": channels, "issue": issue,
                "next": next.filter(|_| on).map(|n| n.timestamp()),
            })
        })
        .collect();
    out.extend(stickies.into_iter().map(|(id, embed, name, ch, pos, bots, on, issue)| {
        json!({
            "kind": "sticky", "id": id, "embed": embed, "name": name, "enabled": on,
            "what": format!("order {pos}{}", if bots { ", also after other bots" } else { "" }),
            "channels": [ch], "issue": issue,
        })
    }));
    out.extend(tags.into_iter().map(|(embed, name, tag)| {
        json!({
            "kind": "tag", "id": embed, "embed": embed, "name": name, "enabled": true,
            "what": format!("/tag {tag}"), "channels": [], "issue": null,
        })
    }));
    Ok(Json(json!(out)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trigger_lists_only_the_words_that_are_on() {
        let spec = json!({"words": [{"text": "hi", "on": true}, {"text": "off", "on": false}],
                          "patterns": [{"text": "^a.c$"}], "answer": "dm"});
        assert_eq!(trigger_what(&spec), "“hi”, “^a.c$”, answered by DM");
        assert_eq!(trigger_what(&json!({"words": []})), "no words on");
    }

    #[test]
    fn channel_ids_are_text() {
        assert_eq!(
            ids(&json!(["1", 2])),
            vec!["1".to_string(), "2".to_string()]
        );
    }
}
