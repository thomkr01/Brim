//! Overview rows for parts that are on but cannot work, from the config, a few small queries and
//! the bot's notes (W3-W5). Each row uses the part's own rule and has a Fix where Brim can do it.
use crate::{ops::Live, ApiError, AppState};
use brim_antinuke::security::{Check, Fix, Severity};
use serde_json::{json, Value};

/// Turns on Restore after a nuke and its switches.
pub(crate) const RESTORE_ON: &str = "restore_on";
/// Takes a backup now.
pub(crate) const BACKUP_NOW: &str = "backup_now";
/// Queues the permit sync, which moves the permit role holders to user ids first.
pub(crate) const PERMITS_MOVE: &str = "permits_move";

/// The switches of "Restore after a nuke", with their names.
const RESTORE: &[(&str, &str)] = &[
    ("restore", "Restore after a nuke"),
    ("restore_roles", "Restore deleted roles"),
    ("restore_channels", "Restore deleted channels"),
    ("delete_roles", "Delete created roles"),
    ("delete_channels", "Delete created channels"),
    ("delete_webhooks", "Delete created webhooks"),
];

fn check(
    id: &str,
    severity: Severity,
    title: &'static str,
    detail: String,
    fix: Option<(&'static str, &'static str)>,
    steps: Vec<String>,
    page: Option<(&str, &str)>,
) -> Value {
    let mut v = json!(Check {
        id: id.into(),
        severity,
        title,
        detail,
        fix: fix.map(|(label, setting)| Fix {
            label,
            role_id: None,
            channel_id: None,
            setting: Some(setting),
            move_under_bot: false,
        }),
        steps,
    });
    if let Some((p, name)) = page {
        v["page"] = json!(p);
        v["page_label"] = json!(format!("Open {name}"));
    }
    v
}

/// The restore switches that are off while Anti Nuke or a panic backup load counts on them.
pub(crate) fn restore_off(config: &Value) -> Vec<&'static str> {
    let b = &config["backups"];
    let panic_loads =
        crate::overview::on(config, "panic") && config["panic"]["load_backup"] != false;
    if b["enabled"] != true || !(crate::overview::on(config, "antinuke") || panic_loads) {
        return vec![];
    }
    // A missing switch is on (the schema default).
    RESTORE
        .iter()
        .filter(|(k, _)| b[*k] == false)
        .map(|(_, n)| *n)
        .collect()
}

/// The rows that read only the config and what the caller passes in.
fn config_rows(config: &Value, has_backup: bool, has_key: bool, vpn_lists: bool) -> Vec<Value> {
    let mut out = vec![];
    let off = restore_off(config);
    if !off.is_empty() {
        out.push(check(
            "restore_off",
            Severity::Warn,
            "Brim does not undo all of an attack",
            format!(
                "Anti Nuke is on, but {} {} off. After an attack, Brim leaves that part as the attacker made it.",
                crate::overview::and_list(&off.iter().map(|s| s.to_string()).collect::<Vec<_>>()),
                if off.len() == 1 { "is" } else { "are" }
            ),
            Some(("Turn on", RESTORE_ON)),
            vec![],
            Some(("backups", "Backups")),
        ));
    }
    let b = &config["backups"];
    if b["enabled"] == true && b["auto"] == false && !has_backup {
        out.push(check(
            "backup_none",
            Severity::Bad,
            "There is no backup",
            "Backups are on, but automatic backups are off and no backup was taken. After an attack, Brim has nothing to put the server back from.".into(),
            Some(("Take one", BACKUP_NOW)),
            vec![],
            Some(("backups", "Backups")),
        ));
    }
    if !has_key {
        out.push(check(
            "rescue_none",
            Severity::Warn,
            "There is no rescue key",
            "If the owner's Discord account is lost or stolen, a rescue key is the way back into Brim. Only the owner can make one.".into(),
            None,
            vec![],
            Some(("rescue", "Rescue Key")),
        ));
    }
    let v = &config["verification"];
    if crate::overview::on(config, "verification") && v["mode"] == "Web" {
        if crate::verify::keys().is_none() {
            out.push(check(
                "verify_no_captcha",
                Severity::Bad,
                "Web verification cannot work",
                "Web verification is on, but this Brim has no captcha keys, so nobody can verify.".into(),
                None,
                vec!["Set TURNSTILE_SITE_KEY and TURNSTILE_SECRET_KEY in the server's .env (see .env.example, Web verification) and restart Brim.".into()],
                Some(("verification", "Verification")),
            ));
        }
        if v["block_vpn"] == true && !vpn_lists {
            out.push(check(
                "verify_no_vpn_list",
                Severity::Warn,
                "The VPN block does not work",
                "Block VPNs is on, but Brim could not load the VPN and Tor lists, so it lets every address in. Brim tries again by itself.".into(),
                None,
                vec![],
                Some(("verification", "Verification")),
            ));
        }
    }
    let unset = |v: &Value| v.is_null() || v == "";
    if crate::overview::on(config, "appeals") && unset(&config["appeals"]["channel"]) {
        out.push(check(
            "appeals_no_channel",
            Severity::Warn,
            "Appeals have no channel",
            "Appeals are on, but no appeals channel is set, so staff see new appeals only on the Appeals page.".into(),
            Some(("Make one", crate::overview::GONE_AGAIN)),
            vec![],
            Some(("appeals", "Appeals")),
        ));
    }
    out
}

/// Every on-but-not-working row of a server.
pub(crate) async fn rows(
    st: &AppState,
    guild: i64,
    config: &Value,
    l: &Live,
) -> Result<Vec<Value>, ApiError> {
    let db = &st.db;
    let (has_backup, has_key, moved, read_stuck): (bool, bool, bool, bool) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM backups WHERE guild_id = $1),
                EXISTS (SELECT 1 FROM rescue_key WHERE guild_id = $1),
                EXISTS (SELECT 1 FROM permit_members_migrated WHERE guild_id = $1),
                EXISTS (SELECT 1 FROM member_reads WHERE guild_id = $1
                        AND started_at < now() - interval '26 hours'
                        AND (done_at IS NULL OR done_at < started_at))",
    )
    .bind(guild)
    .fetch_one(db)
    .await?;
    let mut out = config_rows(config, has_backup, has_key, st.ips.loaded());
    if config["misc"]["enforce_permits"] == true && !moved {
        out.push(check(
            "permits_not_moved",
            Severity::Warn,
            "Remove dangerous roles does nothing yet",
            "It is on, but Brim has not moved the permits from roles to members yet, so it does not know who may keep a dangerous role. The fix moves them now.".into(),
            Some(("Move now", PERMITS_MOVE)),
            vec![],
            Some(("permits", "Permits")),
        ));
    }
    if read_stuck {
        out.push(check(
            "member_read_stuck",
            Severity::Warn,
            "The daily member read does not end",
            "Brim reads the member list once a day for sticky roles and the name logs. The last read has not ended for over a day, so those may miss changes. Brim goes on from where it stopped by itself; most often Discord refuses the read.".into(),
            None,
            vec![],
            None,
        ));
    }
    // The bot's notes of the whole bot, for the parts this server has on.
    let a = &config["automod"]["filters"];
    let automod = crate::overview::on(config, "automod");
    for (what, detail) in brim_core::bot_noted::all(db).await? {
        let lists: Vec<&str> = detail.split(',').collect();
        let hit = match what.as_str() {
            brim_core::bot_noted::SITE_LISTS => {
                [("bad_sites", "Bad websites"), ("nsfw_links", "NSFW links")]
                    .iter()
                    .filter(|(k, _)| automod && a[*k]["enabled"] == true && lists.contains(k))
                    .map(|(_, n)| n.to_string())
                    .collect::<Vec<_>>()
            }
            brim_core::bot_noted::NSFW_MODEL if automod && a["nsfw_images"]["enabled"] == true => {
                vec!["NSFW images".to_string()]
            }
            _ => vec![],
        };
        if !hit.is_empty() {
            out.push(check(
                &format!("bot_noted_{what}"),
                Severity::Bad,
                "A filter does not work",
                format!(
                    "{} {} on, but {} did not load, so {} nothing. Brim tries again by itself.",
                    crate::overview::and_list(&hit),
                    if hit.len() == 1 { "is" } else { "are" },
                    if what == brim_core::bot_noted::NSFW_MODEL {
                        "the image check"
                    } else {
                        "its list"
                    },
                    if hit.len() == 1 {
                        "it catches"
                    } else {
                        "they catch"
                    }
                ),
                None,
                vec![],
                Some(("automod", "Automod")),
            ));
        }
    }
    out.extend(permit_roles(st, guild, l).await?);
    out.extend(picks_gone(st, guild, config, l).await?);
    Ok(out)
}

/// Permit roles Brim cannot give or take (deleted, above Brim, managed): the permit sync skips
/// them, so their holders keep or miss the permit by hand only (W4).
async fn permit_roles(st: &AppState, guild: i64, l: &Live) -> Result<Vec<Value>, ApiError> {
    if l.image.roles.is_empty() {
        return Ok(vec![]);
    }
    let held: Vec<(String, i64)> = sqlx::query_as(
        "SELECT p.name, r.role_id FROM permit_roles r JOIN permits p ON p.id = r.permit_id
         WHERE p.guild_id = $1 ORDER BY p.name, r.role_id",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    let lines: Vec<String> = held
        .iter()
        .filter_map(|(permit, id)| {
            let Some(r) = l.image.roles.iter().find(|r| r.id == *id as u64) else {
                return Some(format!("{permit}: a deleted role"));
            };
            let why =
                brim_core::roles::unfit(guild as u64, r.id, r.managed, r.position, l.bot_pos)?;
            Some(format!("{permit}: {} ({why})", r.name))
        })
        .collect();
    Ok((!lines.is_empty())
        .then(|| {
            check(
                "permit_roles_unfit",
                Severity::Warn,
                "Brim cannot give some permit roles",
                format!(
                    "{}. Brim skips them, so members do not get or lose them with their permit. Pick another role on the Permits page, or move the role below Brim's role.",
                    crate::overview::and_list(&lines)
                ),
                None,
                vec![],
                Some(("permits", "Permits")),
            )
        })
        .into_iter()
        .collect())
}

/// Forms and giveaways that point at a deleted channel or role: nobody can answer or enter, or
/// staff never see the answers.
async fn picks_gone(
    st: &AppState,
    guild: i64,
    config: &Value,
    l: &Live,
) -> Result<Vec<Value>, ApiError> {
    // An empty list is a failed Discord read, never a server without channels or roles.
    if config["modules"]["messages"] == false
        || l.image.channels.is_empty()
        || l.image.roles.is_empty()
    {
        return Ok(vec![]);
    }
    let role = |id: &str| {
        id.parse::<u64>()
            .is_ok_and(|id| l.image.roles.iter().any(|r| r.id == id))
    };
    let channel = |id: &str| {
        id.parse::<u64>()
            .is_ok_and(|id| l.image.channels.iter().any(|c| c.id == id))
    };
    let ids = |v: &Value| -> Vec<String> {
        v.as_array()
            .into_iter()
            .flatten()
            .filter_map(|x| {
                x.as_str()
                    .map(String::from)
                    .or_else(|| x.as_u64().map(|n| n.to_string()))
            })
            .collect()
    };
    let mut out = vec![];
    let forms: Vec<(String, Value)> =
        sqlx::query_as("SELECT name, body FROM forms WHERE guild_id = $1 AND open ORDER BY id")
            .bind(guild)
            .fetch_all(&st.db)
            .await?;
    let mut lines = vec![];
    for (name, body) in &forms {
        if body["review_channel"].as_str().is_some_and(|c| !channel(c)) {
            lines.push(format!("“{name}” posts answers to a deleted channel"));
        }
        if ids(&body["who"]["required"]).iter().any(|r| !role(r)) {
            lines.push(format!("“{name}” needs a deleted role"));
        }
    }
    if !lines.is_empty() {
        out.push(check(
            "forms_gone",
            Severity::Warn,
            "Some forms point at deleted things",
            format!(
                "{}. Pick a new channel or role on the form.",
                crate::overview::and_list(&lines)
            ),
            None,
            vec![],
            Some(("forms", "Forms")),
        ));
    }
    let gws: Vec<(String, Value)> = sqlx::query_as(
        "SELECT prize, req FROM giveaways WHERE guild_id = $1 AND status = 'running'
         UNION ALL SELECT name, req FROM giveaway_plans WHERE guild_id = $1 AND enabled",
    )
    .bind(guild)
    .fetch_all(&st.db)
    .await?;
    let names: Vec<String> = gws
        .iter()
        .filter(|(_, req)| ids(&req["required"]).iter().any(|r| !role(r)))
        .map(|(n, _)| format!("“{n}”"))
        .collect();
    if !names.is_empty() {
        out.push(check(
            "giveaways_gone",
            Severity::Warn,
            "Some giveaways need a deleted role",
            format!(
                "{} {} a role that was deleted, so members who lack it cannot enter. Pick another role on the giveaway.",
                crate::overview::and_list(&names),
                if names.len() == 1 { "needs" } else { "need" }
            ),
            None,
            vec![],
            Some(("giveaways", "Giveaways")),
        ));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_follow_each_part_rule() {
        let on = json!({
            "antinuke": {"enabled": true},
            "backups": {"enabled": true, "auto": false, "delete_webhooks": false},
            "appeals": {"enabled": true},
        });
        let r = config_rows(&on, false, true, true);
        let ids: Vec<&str> = r.iter().filter_map(|x| x["id"].as_str()).collect();
        assert_eq!(ids, ["restore_off", "backup_none", "appeals_no_channel"]);
        assert!(r[0]["detail"]
            .as_str()
            .unwrap()
            .contains("Delete created webhooks is off"));
        // A backup taken, a rescue key, nothing off: no rows.
        let fine = json!({"antinuke": {"enabled": true}, "backups": {"enabled": true}});
        assert!(config_rows(&fine, true, true, true).is_empty());
        // Restore off with Anti Nuke and panic off is a choice that hurts nothing.
        let quiet = json!({"antinuke": {"enabled": false}, "panic": {"load_backup": false}, "backups": {"enabled": true, "restore": false}});
        assert!(restore_off(&quiet).is_empty());
        assert_eq!(
            config_rows(&fine, true, false, true)[0]["id"],
            "rescue_none"
        );
    }
}
