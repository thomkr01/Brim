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
/// Makes the #reports log channel, so members can report messages.
pub(crate) const REPORT_LOG: &str = "report_log_channel";

pub(crate) use brim_core::sections::MEMBERS_SHUT;

/// Added to a row whose Fix would turn on verification with no role that Brim may give.
pub(crate) const NO_PASS_ROLE: &str =
    " It has no role yet that Brim may give to members who pass. Setup makes one.";

/// Verification is off and nothing gives new members the role that opens the channels
/// (`channel_access::shut_out`). It stands in place of the row of the part that is off, whose Keep
/// says only that the part may be off. Another bot may give the role at the join, which Brim cannot
/// see, so it has a Keep of its own that a setup never stores.
pub(crate) fn members_shut(role: &str) -> Value {
    let on = brim_antinuke::security::MODULES
        .iter()
        .find(|m| m.1 == "verification")
        .map(|m| ("Turn on Verification", m.2));
    check(
        MEMBERS_SHUT,
        Severity::Bad,
        "New members see no channels",
        format!("Verification is off, but your channels are open only to members with the role {role}. Nothing gives new members that role."),
        on,
        vec![],
        Some(("verification", "Verification")),
    )
}

/// Turns the Logging module on.
pub(crate) const LOGGING_ON: &str = "logging_on";

/// Turns the test mode of a part off: (section, Fix setting, row id, title).
pub(crate) const TEST_MODE_OFF: [(&str, &str, &str, &str); 4] = [
    (
        "automod",
        "test_mode_off_automod",
        "test_mode_automod",
        "Auto Mod is in test mode",
    ),
    (
        "joingate",
        "test_mode_off_joingate",
        "test_mode_joingate",
        "Join Gate is in test mode",
    ),
    (
        "catch",
        "test_mode_off_catch",
        "test_mode_catch",
        "Golden channel is in test mode",
    ),
    (
        "joinraid",
        "test_mode_off_joinraid",
        "test_mode_joinraid",
        "Join Raid is in test mode",
    ),
];

/// The setting that puts a section in test mode, that value, and the value that ends it. The
/// test mode of the golden channel and Join Raid is their action Log; it goes back to the default.
pub(crate) fn test_mode(section: &str) -> (&'static str, Value, Value) {
    match section {
        "catch" => ("action", json!("Log"), json!("Softban")),
        "joinraid" => ("action", json!("Log"), json!("Ban")),
        _ => ("test_mode", json!(true), json!(false)),
    }
}

use crate::schema::RESTORE;

pub(crate) fn check(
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
    for (section, setting, id, title) in TEST_MODE_OFF {
        // Auto Mod's test mode also holds back Brim's actions on Discord AutoMod rules, which
        // run with Auto Mod off too.
        let rules = config["discord_automod"]["actions"]
            .as_object()
            .is_some_and(|a| {
                a.values()
                    .any(|v| v.as_array().is_some_and(|v| !v.is_empty()))
            });
        let runs = crate::overview::on(config, section) || section == "automod" && rules;
        let (key, on, _) = test_mode(section);
        if !runs || config[section][key] != on {
            continue;
        }
        let (detail, name) = match section {
            "automod" => ("Brim only logs what Auto Mod would do. It deletes no messages and punishes nobody.", "Auto Mod"),
            "catch" => (
                "Brim only logs who writes in the golden channel. It punishes nobody there.",
                "Golden Channel",
            ),
            "joinraid" => (
                "Its action is Log. Brim only logs who joins during a raid. It punishes nobody.",
                "Join Raid",
            ),
            _ => (
                "Brim only logs what the Join Gate would do. It punishes nobody who joins.",
                "Join Gate",
            ),
        };
        out.push(check(
            id,
            Severity::Warn,
            title,
            detail.into(),
            Some(("Turn off", setting)),
            vec![],
            Some((section, name)),
        ));
    }
    let l = &config["logging"];
    let set = |v: &Value| v.as_str().is_some_and(|x| !x.is_empty());
    let events = l["events"].as_object();
    if config["modules"]["logging"] == false
        && (set(&l["fallback"]) || events.is_some_and(|e| e.values().any(set)))
    {
        out.push(check(
            "logging_off",
            Severity::Warn,
            "Logging is off",
            "The log channels are set, but Brim does not log messages, members, channels and roles. Security and moderation logs still post.".into(),
            Some(("Turn on", LOGGING_ON)),
            vec![],
            Some(("logging", "Logging")),
        ));
    }
    if config["modules"]["protection"] != false && config["catch"]["enabled"] != true {
        // The saved action runs from the press on, so the row names it.
        let does = match config["catch"]["action"].as_str().unwrap_or("Softban") {
            "Ban" => "bans whoever writes there",
            "Kick" => "kicks whoever writes there",
            "Timeout" => "times out whoever writes there",
            "Log" => "only logs who writes there",
            _ => "softbans whoever writes there: a ban and unban at once, which deletes their last 7 days of messages",
        };
        out.push(check(
            "catch_off",
            Severity::Warn,
            "The golden channel is off",
            format!("The golden channel catches hacked accounts, which write in every channel. Turn on makes the channel if there is none, and Brim then {does}."),
            Some(("Turn on", brim_antinuke::security::CATCH_CHANNEL)),
            vec![],
            Some(("catch", "Golden Channel")),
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
    // The bot's own rule (`reports.rs`): a report goes to the Report route, else to the fallback.
    let l = &config["logging"];
    if config["modules"]["moderation"] != false
        && unset(&l["routes"]["report"])
        && unset(&l["fallback"])
    {
        let mut row = check(
            "reports_no_channel",
            Severity::Warn,
            "Members cannot report messages",
            "Moderation is on, but no channel is set for reports, so members who report a message are told that reports are not set up.".into(),
            Some(("Make one", REPORT_LOG)),
            vec![],
            Some(("logging", "Logging")),
        );
        row["pick"] = json!({"section": "logging", "path": "routes.report"});
        out.push(row);
    }
    if crate::overview::on(config, "appeals") && unset(&config["appeals"]["channel"]) {
        let mut row = check(
            "appeals_no_channel",
            Severity::Warn,
            "Appeals have no channel",
            "Appeals are on, but no appeals channel is set, so staff see new appeals only on the Appeals page.".into(),
            Some(("Make one", crate::overview::GONE_AGAIN)),
            vec![],
            Some(("appeals", "Appeals")),
        );
        row["pick"] = json!({"section": "appeals", "path": "channel"});
        out.push(row);
    }
    out
}

/// The off-site backup of the database is late after this many hours without a good copy. The
/// backup runs once a day from the updater (DEPLOY.md section 8), so a day that failed or never ran makes
/// the gap about 48 hours at the next run: 36 hours warns one missed day, and not a late run.
const OFFSITE_LATE_HOURS: i64 = 36;

/// The last run of `scripts/backup.sh`, as it noted itself (table `db_backup_status`).
#[derive(Debug, Clone, PartialEq, sqlx::FromRow)]
pub(crate) struct DbBackup {
    pub ran_at: chrono::DateTime<chrono::Utc>,
    pub local_at: Option<chrono::DateTime<chrono::Utc>>,
    pub off_at: Option<chrono::DateTime<chrono::Utc>>,
    pub off_on: bool,
    pub problem: String,
}

fn utc(t: chrono::DateTime<chrono::Utc>) -> String {
    t.format("%Y-%m-%d %H:%M UTC").to_string()
}

/// The one Overview row of the database backup: a calm line when the off-site copy is fresh,
/// a warning when it is late or the last run failed or it is not set up. Facts only: no file name,
/// bucket or error text is stored or shown. No row has a Fix: the script runs on the host.
pub(crate) fn offsite_row(s: Option<&DbBackup>, now: chrono::DateTime<chrono::Utc>) -> Value {
    let late = chrono::Duration::hours(OFFSITE_LATE_HOURS);
    let (sev, title, detail): (Severity, &'static str, String) = match s {
        None => (
            Severity::Warn,
            "No database backup has reported",
            "Brim has not heard from the database backup. The updater runs it once a day; the first run comes after the next update. DEPLOY.md section 8 says how it works.".into(),
        ),
        Some(s) => {
            let off = s.off_at.map_or("never".to_string(), utc);
            match s.problem.as_str() {
                "dump_failed" => (
                    Severity::Bad,
                    "The last database backup failed",
                    format!("The dump of the database failed, so nothing was saved or sent off-site. The last off-site copy was: {off}. See the updater's log on the server (docker compose logs updater), and DEPLOY.md section 8."),
                ),
                "not_encrypted" => (
                    Severity::Bad,
                    "The last database backup was not encrypted",
                    format!("The copy stayed on the server, unencrypted, and nothing was sent off-site. The last off-site copy was: {off}. Set the encryption key as DEPLOY.md section 8 says."),
                ),
                "upload_failed" => (
                    Severity::Bad,
                    "The last off-site backup failed",
                    format!("The copy was saved on the server, but it did not reach the off-site storage. The last off-site copy was: {off}. See the updater's log on the server (docker compose logs updater), and DEPLOY.md section 8."),
                ),
                "restore_test_failed" => (
                    Severity::Warn,
                    "The monthly backup restore test failed",
                    format!("The copy was saved, but the test that restores it on a spare database failed. The last off-site copy was: {off}. See DEPLOY.md section 8, Restore test."),
                ),
                _ if now - s.ran_at > late => (
                    Severity::Warn,
                    "The database backup did not run",
                    format!("The database backup has not reported for over {OFFSITE_LATE_HOURS} hours. Its last run was: {}. Check that the updater runs (Update page) and its log on the server, as DEPLOY.md section 8 says.", utc(s.ran_at)),
                ),
                _ if !s.off_on => (
                    Severity::Warn,
                    "The database has no off-site backup",
                    format!("The daily database backup stays on the server only (last copy: {}). If the server is lost, so is the backup. Set up the off-site copy as DEPLOY.md section 8 says.", s.local_at.map_or("never".to_string(), utc)),
                ),
                _ if s.off_at.is_none_or(|t| now - t > late) => (
                    Severity::Warn,
                    "The off-site backup is late",
                    format!("No copy reached the off-site storage for over {OFFSITE_LATE_HOURS} hours. The last off-site copy was: {off}. See DEPLOY.md section 8."),
                ),
                _ => (
                    Severity::Ok,
                    "Off-site database backup is current",
                    format!("Last off-site backup was: {off}. Last copy on the server: {}.", s.local_at.map_or("never".to_string(), utc)),
                ),
            }
        }
    };
    check("db_backup_offsite", sev, title, detail, None, vec![], None)
}

/// Reads the script's note. A table that is not there yet (before the migration) is no note.
async fn offsite(db: &sqlx::PgPool) -> Result<Value, ApiError> {
    let s: Option<DbBackup> =
        sqlx::query_as("SELECT ran_at, local_at, off_at, off_on, problem FROM db_backup_status")
            .fetch_optional(db)
            .await?;
    Ok(offsite_row(s.as_ref(), chrono::Utc::now()))
}

/// Nobody can verify, as the bot noted: with why, until the bot finds it right again.
async fn verify_closed(
    db: &sqlx::PgPool,
    guild: i64,
    config: &Value,
) -> Result<Option<Value>, ApiError> {
    if !crate::overview::on(config, "verification") {
        return Ok(None);
    }
    let why: Option<Option<String>> =
        sqlx::query_scalar("SELECT verify_closed FROM config_handled WHERE guild_id = $1")
            .bind(guild)
            .fetch_optional(db)
            .await?;
    Ok(why.flatten().map(|why| {
        check(
            "verify_closed",
            Severity::Bad,
            "Members cannot verify",
            format!("{why} Until then Brim removes nobody for not verifying in time."),
            None,
            vec![],
            Some(("verification", "Verification")),
        )
    }))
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
    out.push(offsite(db).await?);
    out.extend(verify_closed(db, guild, config).await?);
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
        if what == brim_core::bot_noted::EMOJIS {
            out.push(emojis_out_of_date(&detail));
            continue;
        }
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

/// Brim's emojis that did not upload after an update: Brim's messages show the old picture of a
/// changed emoji, or a plain emoji in place of a new one, until an upload works.
fn emojis_out_of_date(detail: &str) -> Value {
    let names: Vec<String> = detail.split(", ").map(|n| format!("`{n}`")).collect();
    let which = match names.len() {
        _ if detail == "all" => {
            "Brim could not bring its emojis up to date after the last update".to_string()
        }
        1..=5 => format!(
            "{} did not upload after the last update",
            crate::overview::and_list(&names)
        ),
        n => format!("{n} of Brim's emojis did not upload after the last update"),
    };
    check(
        "bot_noted_emojis",
        Severity::Warn,
        "Brim's emojis are not up to date",
        format!("{which}, so Brim's messages show an older or a plain emoji in their place. Brim tries again every hour by itself."),
        None,
        vec![],
        None,
    )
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
    if config["modules"]["community"] == false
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

    /// Runs only when DATABASE_URL points at a scratch Postgres: the row reads what the script wrote.
    /// Nobody can verify, as the bot noted: a row with why, while verification is on.
    #[tokio::test]
    async fn members_who_cannot_verify_have_a_row() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        let g = 3_400_000_000_000 + std::process::id() as i64;
        let on = json!({"verification": {"enabled": true}});
        assert!(verify_closed(&db, g, &on).await.unwrap().is_none());
        sqlx::query(
            "INSERT INTO config_handled (guild_id, verify_closed) VALUES ($1, 'No button.')",
        )
        .bind(g)
        .execute(&db)
        .await
        .unwrap();
        let r = verify_closed(&db, g, &on).await.unwrap().unwrap();
        assert_eq!(
            (&r["severity"], &r["page"]),
            (&json!("bad"), &json!("verification"))
        );
        assert!(r["detail"].as_str().unwrap().starts_with("No button. "));
        let off = json!({"verification": {"enabled": false}});
        assert!(verify_closed(&db, g, &off).await.unwrap().is_none());
        sqlx::query("DELETE FROM config_handled WHERE guild_id = $1")
            .bind(g)
            .execute(&db)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn the_database_backup_row_reads_the_note_of_the_script() {
        let Ok(url) = brim_core::db::test_url() else {
            return;
        };
        let db = brim_core::db::connect(&url).await.unwrap();
        sqlx::query("DELETE FROM db_backup_status")
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(offsite(&db).await.unwrap()["severity"], "warn");
        sqlx::query("INSERT INTO db_backup_status (ran_at, local_at, off_at, off_on, problem) VALUES (now(), now(), now(), true, 'none')")
            .execute(&db)
            .await
            .unwrap();
        let r = offsite(&db).await.unwrap();
        assert_eq!(r["severity"], "ok");
        sqlx::query("UPDATE db_backup_status SET off_at = now() - interval '2 days'")
            .execute(&db)
            .await
            .unwrap();
        assert_eq!(
            offsite(&db).await.unwrap()["title"],
            "The off-site backup is late"
        );
        sqlx::query("DELETE FROM db_backup_status")
            .execute(&db)
            .await
            .unwrap();
    }

    #[test]
    fn the_database_backup_row_says_what_is_wrong_in_plain_words() {
        use chrono::{Duration, TimeZone, Utc};
        let now = Utc.with_ymd_and_hms(2026, 12, 13, 12, 0, 0).unwrap();
        let ok = DbBackup {
            ran_at: now - Duration::hours(8),
            local_at: Some(now - Duration::hours(8)),
            off_at: Some(now - Duration::hours(8)),
            off_on: true,
            problem: "none".into(),
        };
        let r = offsite_row(Some(&ok), now);
        assert_eq!(r["severity"], "ok");
        assert!(r["detail"]
            .as_str()
            .unwrap()
            .starts_with("Last off-site backup was: 2026-12-13 04:00 UTC."));
        let sev = |s: &DbBackup| offsite_row(Some(s), now)["severity"].clone();
        // Nothing reported yet.
        assert_eq!(offsite_row(None, now)["severity"], "warn");
        // 35 hours is still on time; 37 is late; never sent is late.
        let mut s = ok.clone();
        s.off_at = Some(now - Duration::hours(35));
        assert_eq!(sev(&s), "ok");
        s.off_at = Some(now - Duration::hours(37));
        let r = offsite_row(Some(&s), now);
        assert_eq!(r["title"], "The off-site backup is late");
        s.off_at = None;
        assert_eq!(
            offsite_row(Some(&s), now)["title"],
            "The off-site backup is late"
        );
        // Not set up: a warning that names the section, with the time of the last local copy.
        let mut s = ok.clone();
        s.off_on = false;
        s.off_at = None;
        let r = offsite_row(Some(&s), now);
        assert_eq!(r["title"], "The database has no off-site backup");
        assert!(r["detail"]
            .as_str()
            .unwrap()
            .contains("DEPLOY.md section 8"));
        // The script itself stopped (the updater stopped): the last run is old.
        let mut s = ok.clone();
        s.ran_at = now - Duration::hours(40);
        assert_eq!(
            offsite_row(Some(&s), now)["title"],
            "The database backup did not run"
        );
        // Each failed run names itself, and the worst ones are red.
        for (p, title, bad) in [
            ("dump_failed", "The last database backup failed", true),
            (
                "not_encrypted",
                "The last database backup was not encrypted",
                true,
            ),
            ("upload_failed", "The last off-site backup failed", true),
            (
                "restore_test_failed",
                "The monthly backup restore test failed",
                false,
            ),
        ] {
            let mut s = ok.clone();
            s.problem = p.into();
            let r = offsite_row(Some(&s), now);
            assert_eq!(r["title"], title);
            assert_eq!(r["severity"], if bad { "bad" } else { "warn" });
            let d = r["detail"].as_str().unwrap();
            assert!(d.contains("DEPLOY.md section 8"), "{p}: {d}");
            // No shell command and no link in the text.
            assert!(
                !d.contains("```")
                    && !d.contains("http")
                    && !d.contains("sudo")
                    && !d.contains("scripts/")
            );
            assert!(r["fix"].is_null());
        }
    }

    #[test]
    fn rows_follow_each_part_rule() {
        let on = json!({
            "antinuke": {"enabled": true},
            "backups": {"enabled": true, "auto": false, "delete_webhooks": false},
            "appeals": {"enabled": true},
            "logging": {"fallback": "1"},
            "catch": {"enabled": true},
        });
        let r = config_rows(&on, false, true, true);
        let ids: Vec<&str> = r.iter().filter_map(|x| x["id"].as_str()).collect();
        assert_eq!(ids, ["restore_off", "backup_none", "appeals_no_channel"]);
        assert!(r[0]["detail"]
            .as_str()
            .unwrap()
            .contains("Delete created webhooks is off"));
        // A backup taken, a rescue key, nothing off: no rows.
        let fine = json!({"antinuke": {"enabled": true}, "backups": {"enabled": true}, "logging": {"fallback": "1"}, "catch": {"enabled": true}});
        assert!(config_rows(&fine, true, true, true).is_empty());
        // Reports need a channel: the Report route, else the fallback; none while Moderation is off.
        let ids = |mut c: Value| {
            c["catch"] = json!({"enabled": true});
            config_rows(&c, true, true, true)
                .iter()
                .map(|x| x["id"].as_str().unwrap_or("").to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            ids(json!({"logging": {"fallback": ""}})),
            ["reports_no_channel"]
        );
        assert!(ids(json!({"logging": {"routes": {"report": "2"}}})).is_empty());
        assert!(ids(json!({"modules": {"moderation": false}})).is_empty());
        // Restore off with Anti Nuke and panic off is a choice that hurts nothing.
        let quiet = json!({"antinuke": {"enabled": false}, "panic": {"load_backup": false}, "backups": {"enabled": true, "restore": false}});
        assert!(restore_off(&quiet).is_empty());
        assert_eq!(
            config_rows(&fine, true, false, true)[0]["id"],
            "rescue_none"
        );
    }

    #[test]
    fn a_golden_channel_or_logging_that_is_off_has_one_row() {
        let ids = |mut c: Value| {
            // Reports need Moderation and a channel: not what this test is about.
            c["modules"]["moderation"] = json!(false);
            config_rows(&c, true, true, true)
                .iter()
                .map(|x| x["id"].as_str().unwrap_or("").to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(json!({})), ["catch_off"]);
        assert_eq!(
            ids(json!({"catch": {"enabled": false, "action": "Log"}})),
            ["catch_off"]
        );
        assert_eq!(
            ids(json!({"catch": {"enabled": true, "action": "Log"}})),
            ["test_mode_catch"]
        );
        // The Protection module has its own row, and Logging with no channel has nothing to post in.
        let off = json!({"protection": false, "logging": false});
        assert!(ids(json!({ "modules": off })).is_empty());
        assert_eq!(
            ids(json!({"modules": off, "logging": {"fallback": "1"}})),
            ["logging_off"]
        );
    }

    #[test]
    fn test_mode_shows_while_the_part_runs() {
        let ids = |mut c: Value| {
            c["logging"] = json!({"fallback": "1"});
            config_rows(&c, true, true, true)
                .iter()
                .map(|x| x["id"].as_str().unwrap_or("").to_string())
                .collect::<Vec<_>>()
        };
        let all = json!({"automod": {"enabled": true, "test_mode": true},
            "joingate": {"enabled": true, "test_mode": true},
            "catch": {"enabled": true, "action": "Log"},
            "joinraid": {"enabled": true, "action": "Log"}});
        assert_eq!(
            ids(all),
            [
                "test_mode_automod",
                "test_mode_joingate",
                "test_mode_catch",
                "test_mode_joinraid"
            ]
        );
        // Off, the test mode holds nothing back, except Brim's actions on Discord AutoMod rules.
        let off = json!({"automod": {"test_mode": true}, "joingate": {"test_mode": true},
            "catch": {"enabled": false, "action": "Log"}, "joinraid": {"action": "Log"}});
        assert_eq!(ids(off.clone()), ["catch_off"]);
        let mut rules = off;
        rules["discord_automod"] = json!({"actions": {"77": ["timeout"]}});
        assert_eq!(ids(rules), ["test_mode_automod", "catch_off"]);
    }
}

#[cfg(test)]
mod emoji_row_tests {
    use super::emojis_out_of_date;

    #[test]
    fn the_emoji_row_names_a_few_and_counts_many() {
        let few = emojis_out_of_date("join_gate, lock");
        assert!(
            few["detail"]
                .as_str()
                .unwrap()
                .starts_with("`join_gate` and `lock` did not upload"),
            "{few}"
        );
        let many = emojis_out_of_date("a, b, c, d, e, f");
        assert!(
            many["detail"]
                .as_str()
                .unwrap()
                .starts_with("6 of Brim's emojis"),
            "{many}"
        );
        let all = emojis_out_of_date("all");
        assert!(
            all["detail"]
                .as_str()
                .unwrap()
                .starts_with("Brim could not"),
            "{all}"
        );
    }
}
