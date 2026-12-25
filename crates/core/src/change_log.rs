//! The change lines ("who changed what"): every one shows on the History page, and only the ones
//! that warn are also posted in Discord. [`warns`] is the one rule for the dashboard and the bot,
//! and [`channel`] the one place that picks the channel.
use crate::bars;
use serde_json::Value;

/// Put in the line of a form or a giveaway whose role for members was set or changed, so it warns.
pub const GIVES_ROLE: &str = ", with a role it gives to members";

/// How an ordinary action starts that saves no settings version. Every other action warns, so a
/// new one warns until it is listed here.
const ORDINARY: &[&str] = &[
    // Feeds. A new secret warns: it stops the old one.
    "added the feed ",
    "changed the feed ",
    "resumed the feed ",
    "paused the feed ",
    "deleted the feed ",
    "set the feed ",
    "changed the message of the feed ",
    "reverted the message of the feed ",
    "asked for a check of the feed ",
    "asked for the latest item of the feed ",
    // Forms. A channel Brim makes for a form warns.
    "made the form #",
    "changed the form #",
    "opened the form #",
    "closed the form #",
    "deleted the form #",
    "accepted response #",
    "denied response #",
    "opened a ticket for response #",
    "asked for a ticket for response #",
    "saved the form template ",
    "deleted the form template ",
    "saved the form panel ",
    "posted the form panel ",
    "deleted the form panel ",
    "made the forms' deleted channels again",
    // Giveaways.
    "started the giveaway ",
    "changed the giveaway ",
    "ended the giveaway ",
    "cancelled the giveaway ",
    "rerolled the giveaway ",
    "moved the giveaway ",
    "moved the end of the giveaway ",
    "set the claim time of the giveaway ",
    "saved the giveaway ",
    "deleted the giveaway plan or template ",
    // Messages. A security text warns.
    "sent message ",
    "deleted message ",
    "edited a sent copy of message ",
    "deleted a sent copy of message ",
    "deleted a DM copy of message ",
    "made the channel <#",
    "made the message category ",
    "renamed the message category ",
    "deleted the message category ",
    "sorted the message categories ",
    "changed the order of the custom messages",
    "added the schedule ",
    "changed the schedule ",
    "deleted a schedule ",
    "added the trigger ",
    "changed the trigger ",
    "deleted a trigger ",
    "made message #",
    "changed message #",
    "removed message #",
    "set the tag ",
    "removed the tag ",
    "changed the bot message ",
    "reverted the bot message ",
    "undid the revert of the bot message ",
    "imported the bot message ",
    "reverted all ",
    // Tickets, the bot's look, the Raider List.
    "published the ticket panels ",
    "deleted a ticket panel message ",
    "changed the bot's ",
    "reset the bot's ",
    "reported <@",
    // Reaction roles. A saved post or a new role warns: it gives roles to members.
    "posted the reaction roles post ",
    "deleted the reaction roles post ",
    "posted a reaction role post again",
    "took a role off the reaction role menus",
    "queued taking a left-over reaction role ",
    "kept the members' left-over reaction role",
    "kept a role Brim made for a reaction role menu",
    "stopped giving a role to members",
    // Channel Setup. The line of a push that starts names the changes, and it warns.
    "queued a channel setup push",
    "cancelled the waiting channel setup push",
    "stopped the channel setup push",
    "pushed the channel setup",
    "channel setup push",
    "queued channel setup push dropped",
    "ended Edit in Discord",
    "discarded Edit in Discord",
    // Backups, and Overview Fixes that only tidy up or close something.
    "took a backup",
    "activated a Discord AutoMod rule",
    "showed again the Overview check ",
    "denied the quarantine role in every channel ",
    "renamed the golden channel ",
    "moved log channels back into their category ",
    "moved the channels outside a category ",
    "showed Brim separately ",
    "showed the staff roles separately ",
    "let Brim into ",
    "turned off Discord's own join line",
];

/// How an ordinary save starts. What it changed decides ([`weakens`]).
const SAVES: &[&str] = &[
    "changed `",
    "turned on ",
    "set up tickets",
    "set up the golden channel",
];

/// The settings of the version before a save and of the version it made.
pub enum Saved<'a> {
    /// The action saved no settings version.
    No,
    /// It saved one, and Brim could not read both versions.
    Unread,
    Versions(&'a Value, &'a Value),
}

/// Whether a change line also goes to Discord, because staff may have to act on it. `text` is the whole line, with who
/// made the change in front. An action or a setting that this rule does not know warns.
pub fn warns(text: &str, saved: Saved) -> bool {
    let what = without_people(text);
    let starts = |list: &[&str]| list.iter().any(|p| what.starts_with(p));
    match saved {
        Saved::No => !starts(ORDINARY) || what.contains(GIVES_ROLE),
        Saved::Unread => true,
        Saved::Versions(before, after) => !starts(SAVES) || weakens(before, after),
    }
}

/// `text` without the people in front of it: `<@1> (1) `, or `<@1>, <@2> `.
fn without_people(text: &str) -> &str {
    let mut rest = text;
    while let Some((id, after)) = rest.strip_prefix("<@").and_then(|r| r.split_once('>')) {
        let after = after
            .strip_prefix(&format!(" ({id})"))
            .unwrap_or(after)
            .trim_start_matches(',');
        rest = after.trim_start();
    }
    rest
}

/// Whether a save from `before` to `after` can weaken the server's protection or give somebody
/// power: the permits, a part or a module that goes off, and each change that asks for a fresh 2FA
/// code ([`bars`]), unless it only turns something on.
fn weakens(before: &Value, after: &Value) -> bool {
    let null = Value::Null;
    let keys = |v: &Value| -> Vec<String> {
        let o = v.as_object().into_iter().flat_map(|o| o.keys());
        o.cloned().collect()
    };
    keys(before).into_iter().chain(keys(after)).any(|k| {
        let (b, a) = (
            before.get(&k).unwrap_or(&null),
            after.get(&k).unwrap_or(&null),
        );
        if b == a {
            return false;
        }
        match k.as_str() {
            "permits" => true,
            // Not set is on.
            "modules" => {
                let off = |v: &Value, m: &String| v[m.as_str()] == Value::Bool(false);
                keys(b)
                    .iter()
                    .chain(&keys(a))
                    .any(|m| !off(b, m) && off(a, m))
            }
            s => {
                !bars::only_turns_on(b, a)
                    && (bars::change(s, b, a).step_up
                        || (b["enabled"] == true && a["enabled"] != true))
            }
        }
    })
}

/// The job that tells a server once, in its picked Config changes channel, that ordinary changes
/// show only on the dashboard now (migration 4365).
pub const NOTICE_JOB: &str = "change_log_notice";

/// The channel a change line that [`warns`] goes to, from the server's `logging` settings: the
/// picked Config changes channel, else the Brim logs channel. An ordinary line goes to neither.
pub fn channel(logging: &Value) -> Option<&str> {
    let set = |k: &str| logging[k].as_str().filter(|c| !c.is_empty());
    set("config_changes").or_else(|| set("fallback"))
}

/// The server's stored `logging` settings, as they are, for [`channel`]; null when they cannot be
/// read.
pub async fn logging(db: &sqlx::PgPool, guild: i64) -> Value {
    sqlx::query_scalar::<_, Option<Value>>(
        "SELECT config->'logging' FROM guild_config WHERE guild_id = $1 ORDER BY version DESC LIMIT 1",
    )
    .bind(guild)
    .fetch_optional(db)
    .await
    .unwrap_or_else(|e| {
        tracing::warn!(?e, guild, "change log: the log settings were not read");
        None
    })
    .flatten()
    .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_people_in_front_are_no_part_of_the_action() {
        assert_eq!(without_people("<@7> (7) took a backup"), "took a backup");
        assert_eq!(without_people("<@7>, <@8> pushed it"), "pushed it");
        assert_eq!(without_people("<@7> (8) x"), "(8) x");
        assert_eq!(without_people("Brim did it"), "Brim did it");
        assert_eq!(without_people("<@7"), "<@7");
        // A person the action names stays.
        assert_eq!(
            without_people("<@7> (7) reported <@9> (9)"),
            "reported <@9> (9)"
        );
    }

    #[test]
    fn an_action_warns_unless_it_is_known_as_ordinary() {
        for quiet in [
            "changed the feed “x” from the dashboard",
            "changed the form #3 “x” from the dashboard",
            "ended the giveaway #3 from the dashboard",
            "sent message **x** in <#5> from the dashboard",
            "changed the bot message “x” from the dashboard",
            "published the ticket panels 1 in <#5>",
            "took a backup",
            "queued a channel setup push: it starts when the push before it ends",
            "pushed the channel setup: 3 of 3 step(s) done",
        ] {
            assert!(!warns(&format!("<@7> (7) {quiet}"), Saved::No), "{quiet}");
        }
        for loud in [
            "used the rescue key and now holds Brim's Owner level in this server.",
            "failed a rescue claim.",
            "gave Brim's Owner level back to the server owner account <@1> (1)",
            "made a new rescue key",
            "reset their dashboard 2FA with this server's Rescue Key",
            "deleted backup #3",
            "loaded backup #3",
            "loaded a server layout file",
            "started panic mode",
            "ended panic mode",
            "asked Brim to lift every lock from the dashboard",
            "asked Brim to revert 3 action(s)",
            "deactivated a Discord AutoMod rule from the dashboard",
            "changed the security text “x”: was a, now b from the dashboard",
            "started to give role 5 to every member",
            "saved the reaction roles post #1 from the dashboard",
            "turned on Edit in Discord for 30 minutes",
            "started a channel setup push: 3 changes, backup #1",
            "kept the Overview check module_verification",
            "made the form #3 “x”, with a role it gives to members from the dashboard",
            "did something nobody listed",
            "",
        ] {
            assert!(warns(&format!("<@7> (7) {loud}"), Saved::No), "{loud}");
        }
        assert!(warns("Brim saw that the server has a new owner", Saved::No));
    }

    #[test]
    fn a_save_warns_by_what_it_changed() {
        let w = |b: Value, a: Value| warns("<@7> (7) changed `x`", Saved::Versions(&b, &a));
        let on = json!({"tickets": {"enabled": true, "max": 3}, "automod": {"enabled": true, "max": 5},
            "modules": {}, "logging": {"fallback": "1"}, "permits": {"ta": []}});
        let with = |k: &str, v: Value| {
            let mut c = on.clone();
            c[k] = v;
            c
        };
        for (k, v) in [
            ("tickets", json!({"enabled": true, "max": 9})),
            ("greetings", json!({"join": {"text": "Hello"}})),
            ("joingate", json!({"enabled": true})),
            ("modules", json!({"tickets": true})),
        ] {
            assert!(!w(on.clone(), with(k, v)), "{k} is ordinary");
        }
        for (k, v) in [
            ("tickets", json!({"enabled": false, "max": 3})),
            ("automod", json!({"enabled": false, "max": 5})),
            (
                "automod",
                json!({"enabled": true, "max": 5, "test_mode": true}),
            ),
            ("automod", json!({"enabled": true, "max": 5000})),
            ("modules", json!({"tickets": false})),
            ("logging", json!({"fallback": "2"})),
            ("logging", json!({})),
            ("whitelist", json!({"users": ["9"]})),
            ("permits", json!({"ta": ["9"]})),
            ("antinuke", json!({"quarantine_whitelist": ["9"]})),
        ] {
            assert!(w(on.clone(), with(k, v.clone())), "{k} to {v}");
        }
        assert!(!w(on.clone(), on.clone()));
        // The whole settings at once always warn, whatever they changed.
        for all in [
            "rolled config back to v1 -> v3",
            "imported settings from another server",
            "ran auto-setup",
            "turned the Staff role <@&5> on",
        ] {
            assert!(warns(&format!("<@7> (7) {all}"), Saved::Versions(&on, &on)));
        }
        assert!(warns("<@7> (7) changed `tickets`", Saved::Unread));
    }

    #[test]
    fn the_picked_channel_goes_before_the_brim_logs_channel() {
        let own = json!({"fallback": "1", "config_changes": "8"});
        let none = json!({"fallback": "1", "config_changes": ""});
        assert_eq!(channel(&own), Some("8"));
        assert_eq!(channel(&none), Some("1"));
        assert_eq!(channel(&json!({})), None);
    }
}
