//! Overview rows of Greetings (Community): no channel to post in, and Discord's own join line in
//! the channel Brim greets in. The bot side is `crates/bot/src/greetings.rs`; a deleted channel or
//! one Brim cannot post in comes from the shared channel rows (`schema::refs`).
use crate::{auth::Sess, ApiError, AppState};
use brim_antinuke::security::{Check, Fix, Severity};
use reqwest::Method;
use serde_json::{json, Value};

/// The Fix that turns off only Discord's "joined" line in the System Messages channel.
pub(crate) const JOIN_LINE: &str = "greet_join_line";
/// Discord's `system_channel_flags` bit that hides the join notes (boosts and the rest stay).
pub(crate) const SUPPRESS_JOIN_NOTIFICATIONS: u64 = 1;

/// The rows, from the config and the server as read for the Overview (`guild` is Discord's guild
/// JSON).
pub(crate) fn rows(config: &Value, guild: &Value) -> Vec<Value> {
    if !crate::overview::on(config, "greetings") || !guild.is_object() {
        return vec![];
    }
    let g = &config["greetings"];
    let system = guild["system_channel_id"].as_str();
    let picked = g["channel"].as_str().filter(|c| !c.is_empty());
    let mut out = vec![];
    if picked.is_none() && system.is_none() {
        let mut r = json!(Check {
            id: "greetings_no_channel".into(),
            severity: Severity::Warn,
            title: "Greetings is on but has no channel",
            detail: "No channel is picked, and the server has no System Messages channel in Discord, so Brim greets nobody. Pick a channel.".into(),
            fix: None,
            steps: vec![],
        });
        r["page"] = json!("greetings");
        r["page_label"] = json!("Open Greetings");
        r["pick"] = json!({"section": "greetings", "path": "channel"});
        out.push(r);
    }
    if twice(config, guild) {
        out.push(json!(Check {
            id: "greetings_join_line".into(),
            severity: Severity::Warn,
            title: "Discord also posts its own join line",
            detail: "Brim greets new members in the System Messages channel, and Discord posts its own \"joined\" line there too, so each member is greeted twice. The Fix turns off only Discord's join line. Boost and other system messages stay.".into(),
            fix: Some(Fix {
                label: "Turn off",
                role_id: None,
                channel_id: None,
                setting: Some(JOIN_LINE),
                move_under_bot: false,
            }),
            steps: vec![],
        }));
    }
    out
}

/// Brim greets in the System Messages channel, and Discord posts its own join line there too.
pub(crate) fn twice(config: &Value, guild: &Value) -> bool {
    let system = guild["system_channel_id"].as_str();
    let picked = config["greetings"]["channel"]
        .as_str()
        .filter(|c| !c.is_empty());
    let flags = guild["system_channel_flags"].as_u64().unwrap_or(0);
    crate::overview::on(config, "greetings")
        && system.is_some()
        && picked.is_none_or(|c| Some(c) == system)
        && flags & SUPPRESS_JOIN_NOTIFICATIONS == 0
}

/// Sets only the join flag of the System Messages channel, and only while Brim greets there; every
/// other flag stays. The Overview's Fix and the end of the setup wizard.
pub(crate) async fn fix(
    st: &AppState,
    s: &Sess,
    guild: i64,
    config: &Value,
) -> Result<(), ApiError> {
    let g = st
        .discord
        .call(Method::GET, &format!("/guilds/{guild}"), None)
        .await
        .map_err(|e| {
            ApiError::BadRequest(format!(
                "Brim could not read the server from Discord ({e}). Try again in a minute."
            ))
        })?;
    if !twice(config, &g) {
        return Ok(());
    }
    let flags = g["system_channel_flags"].as_u64().unwrap_or(0);
    st.discord
        .call(
            Method::PATCH,
            &format!("/guilds/{guild}"),
            Some(json!({"system_channel_flags": flags | SUPPRESS_JOIN_NOTIFICATIONS})),
        )
        .await
        .map_err(|e| {
            ApiError::BadRequest(format!(
                "Discord refused the change ({e}). Brim needs Manage Server."
            ))
        })?;
    crate::api::log_by(
        st,
        s,
        guild,
        config,
        None,
        "turned off Discord's own join line",
    )
    .await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Greetings in another channel, or off: Discord's join line stays, with nothing sent.
    #[test]
    fn the_join_line_is_doubled_only_where_brim_greets() {
        let g = json!({"system_channel_id": "5", "system_channel_flags": 2});
        assert!(twice(
            &json!({"greetings": {"enabled": true, "channel": "5"}}),
            &g
        ));
        assert!(!twice(
            &json!({"greetings": {"enabled": true, "channel": "6"}}),
            &g
        ));
        assert!(!twice(&json!({"greetings": {"enabled": false}}), &g));
    }

    #[test]
    fn the_rows_follow_the_channel_and_the_flag() {
        let on = json!({"greetings": {"enabled": true}});
        let ids = |r: Vec<Value>| {
            r.iter()
                .map(|x| x["id"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        // No pick, no System Messages channel.
        assert_eq!(
            ids(rows(&on, &json!({"system_channel_flags": 0}))),
            ["greetings_no_channel"]
        );
        // The System Messages channel with Discord's join line on.
        let g = json!({"system_channel_id": "5", "system_channel_flags": 0});
        assert_eq!(ids(rows(&on, &g)), ["greetings_join_line"]);
        // The line off (boost bits kept), another channel picked, or Greetings off: no row.
        assert!(rows(
            &on,
            &json!({"system_channel_id": "5", "system_channel_flags": 3})
        )
        .is_empty());
        assert!(rows(&json!({"greetings": {"enabled": true, "channel": "6"}}), &g).is_empty());
        assert!(rows(&json!({"greetings": {"enabled": false}}), &g).is_empty());
        let off = json!({"greetings": {"enabled": true}, "modules": {"community": false}});
        assert!(rows(&off, &g).is_empty());
    }
}
