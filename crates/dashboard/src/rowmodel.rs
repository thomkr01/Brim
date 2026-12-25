//! The one Overview row model. The server tells the page, for each row with a Fix: the level it
//! needs (`need`, the same rule the Fix route checks first), the confirm text (`does`), the text
//! after it ran (`done`), its line in the Fix all list (`line`) and whether Fix all runs it (`all`).
//! Fix all runs only security rows (owner decision 2026-12-09, question 8). A row that is the
//! owner's own choice gets a Keep: a kept row counts as passed while it says the same thing.
use crate::way_in::ONE_ROOM;
use crate::{access::Level, auth::Sess, ApiError, AppState};
use axum::Json;
use brim_antinuke::security::{
    AUTOMOD_WHITELIST, BOT_HOIST, CATCH_CHANNEL, CATCH_FILES, EVERYONE_TO_MAIN, EXPRESSIONS,
    GOLDEN_NAME, LOG_FALLBACK, LOOSE_CHANNELS, MEMBER_ROLE, MOD_LOG, PRIVATE, QUARANTINE_CHANNELS,
    QUARANTINE_ROLE, STAFF_HOIST, STANDARD_ACCESS, TICKET_LOG_PLACE,
};
use brim_core::push::access::STAFF_ACCESS;
use brim_core::sections::{off_rows, MEMBERS_SHUT, OFF_ROWS};
use serde_json::{json, Value};

/// The [`brim_antinuke::security::Fix::setting`] of a Keep; `role_id` names the row, `shown` what
/// it said.
pub(crate) const KEEP: &str = "keep_row";
/// Shows a kept row again; `role_id` names the row.
pub(crate) const UNKEEP: &str = "unkeep_row";
/// The row id of one kept line of the recommended setup: `security_profile:<section.path>`.
pub(crate) const PROFILE_LINE: &str = "security_profile:";

/// The [`OFF_ROWS`] row that `id` is, or stands in place of.
fn off_id(id: &str) -> &str {
    match id {
        MEMBERS_SHUT => "module_verification",
        id => id,
    }
}

/// The part of an [`OFF_ROWS`] row, or of the row in its place.
fn off_row(id: &str) -> Option<&'static str> {
    OFF_ROWS.iter().find(|r| r.0 == off_id(id)).map(|r| r.1)
}

/// The Keeps of the parts a setup turned off (`set`: what it was asked to change, as
/// `[path, value]`) and that are off in `config`, for a person of `level`.
pub(crate) fn keep_off(config: &Value, set: &[Value], level: Level) -> Vec<(String, String)> {
    let off = |e: &Value, path: &str| e[0] == path && (e[1] == false || e[1] == 0);
    let asked = |paths: &[&str]| paths.iter().any(|p| set.iter().any(|e| off(e, p)));
    let gives = off_rows(config);
    OFF_ROWS
        .iter()
        .filter(|(id, _, paths)| asked(paths) && gives.contains(id))
        .filter(|(id, ..)| level >= need(Some(KEEP), Some(id)))
        .map(|(id, ..)| (id.to_string(), shown(id, "")))
        .collect()
}

/// What a Keep of row `id` holds: the row's text, and only "off" for a part that is off, whose
/// text also names other settings. The text of [`MEMBERS_SHUT`] names the role.
fn shown(id: &str, detail: &str) -> String {
    use crate::overview_on::NO_PASS_ROLE;
    digest(match off_row(id) {
        _ if id == MEMBERS_SHUT => detail.strip_suffix(NO_PASS_ROLE).unwrap_or(detail),
        Some(_) => "off",
        None => detail,
    })
}

/// What Fix all may do with a row.
#[derive(PartialEq, Clone, Copy, Debug)]
enum Kind {
    /// A security row: Fix all runs it.
    Security,
    /// Not security: its own Fix only.
    Own,
    /// The owner's own choice: its own Fix and a Keep.
    Choice,
}

/// The rows that are the owner's own choice (question 8), by id: how the member list looks, where
/// the ticket log and the channels without a category sit, the golden channel's files, the
/// notifications default, the standard set, staff access and Automod Immunity. Notes and parts that
/// are off are choices too. The one list for the Keep button and the Keep route.
fn choice(id: &str) -> bool {
    id.starts_with(brim_antinuke::security::NOTE)
        || off_row(id).is_some()
        || matches!(
            id,
            "staff_hoist"
                | "restore_off"
                | "bot_hoist"
                | "ticket_log_place"
                | "loose_channels"
                | "catch_files"
                | "channel_access"
                | "staff_access"
                | "whitelist"
                | "notifications"
                | "jobs_given_up"
                | "logging_off"
                | ONE_ROOM
        )
}

fn kind(setting: &str, id: &str) -> Kind {
    use Kind::*;
    if choice(id) {
        return Choice;
    }
    match setting {
        crate::overview_on::REPORT_LOG => Own,
        // Who loses access, roles or immunity is counted or listed first; the recommended setup
        // changes many sections; the rest are not security.
        EVERYONE_TO_MAIN | crate::security_setup::FIX => Own,
        crate::exempt_roles::FIX | crate::voice::FIX | crate::forms::CHANNEL_FIX => Own,
        crate::feeds::AGAIN | crate::feeds::ROUTES_FIX | crate::overview::JOBS_AGAIN => Own,
        crate::discord_edit::END_FIX | crate::discord_edit::SAVE_FIX => Own,
        crate::staff_role::FIX | KEEP | UNKEEP | "keep_previous_staff" => Own,
        s if s.starts_with("rr_") && !s.starts_with("rr_takeoff") => Own,
        // Someone turned it on to look first: Fix all does not end that.
        s if crate::overview_on::TEST_MODE_OFF.iter().any(|t| t.1 == s) => Own,
        _ => Security,
    }
}

/// The level a Fix needs: Trusted Admin (the Fix route's own bar), or the bar of the settings
/// section it writes when that is higher. The Fix route asks the same before it runs.
pub(crate) fn need(setting: Option<&str>, role_id: Option<&str>) -> Level {
    let section = |s: &str| crate::access::write_bar(s).0.max(Level::Admin);
    match setting.unwrap_or_default() {
        "enforce_permits" => section("misc"),
        crate::security_setup::BACKUPS_FIX | crate::overview_on::RESTORE_ON => section("backups"),
        crate::overview_on::LOGGING_ON => section("modules"),
        crate::way_in::WAY_IN => section("verification"),
        // The Backups page's own bar for a backup now.
        crate::overview_on::BACKUP_NOW => Level::Owner,
        // `security_setup::apply` checks the bar of each section it changes; the row sends that.
        crate::staff_role::FIX => Level::Owner,
        s if s.starts_with("enable_") => brim_antinuke::security::MODULES
            .iter()
            .find(|m| m.2 == s)
            .map_or(Level::Admin, |m| section(m.1)),
        // Keeping a line of the recommended setup needs the bar of its section.
        // A Keep needs the bar its row's Fix needs: a row is never kept below it.
        KEEP | UNKEEP => match role_id {
            Some(r) if r.starts_with(PROFILE_LINE) => section(
                r[PROFILE_LINE.len()..]
                    .split('.')
                    .next()
                    .unwrap_or_default(),
            ),
            Some("restore_off") => section("backups"),
            Some(ONE_ROOM) => section("verification"),
            Some(r) => off_row(r).map_or(Level::Admin, section),
            None => Level::Admin,
        },
        _ => Level::Admin,
    }
}

/// The confirm text, the Fix all line and the done text of a Fix, in plain words. The done text
/// says what is true now, or that Brim does it now when the Fix only queued the work.
fn words(r: &Value) -> (String, String, String) {
    let f = &r["fix"];
    let (setting, id, title, detail) = (
        f["setting"].as_str().unwrap_or_default(),
        r["id"].as_str().unwrap_or_default(),
        r["title"].as_str().unwrap_or_default(),
        r["detail"].as_str().unwrap_or_default().to_string(),
    );
    let w = |line: &str, done: &str| (detail.clone(), line.to_string(), done.to_string());
    match (setting, id) {
        (QUARANTINE_ROLE, _) => w(
            "Make the quarantine role and deny it in every channel",
            "Brim made the quarantine role and denied it in every channel.",
        ),
        (MEMBER_ROLE, _) if f["label"] == "Use main roles" => w(
            "Give members who verify your main roles",
            "Members who verify get your main roles now.",
        ),
        (MEMBER_ROLE, _) if f["label"] == "Take them out" => w(
            "Take the deleted main roles out of the settings",
            "The settings name no deleted main role now.",
        ),
        (MEMBER_ROLE, _) => w(
            "Make a Member role and use it as the main role",
            "Lockdown and verification use the Member role now.",
        ),
        (crate::way_in::WAY_IN, _) => w(
            "Let new members in: repair the role, the channel and the Verify button",
            "New members see the verification channel and its Verify button now, and the role lets them in.",
        ),
        (EVERYONE_TO_MAIN, _) => w(
            "Move @everyone's permissions to the main roles",
            "The main roles hold @everyone's permissions now, and @everyone holds none.",
        ),
        (AUTOMOD_WHITELIST, _) => (
            format!("{detail} The Fix gives each permit named here Automod Immunity, as Auto Setup does."),
            "Give the staff permits Automod Immunity".into(),
            "The staff permits have Automod Immunity now.".into(),
        ),
        (MOD_LOG, _) => w("Make a private #mod-logs channel", "Brim made the #mod-logs channel."),
        (LOG_FALLBACK, _) => w("Make a private #brim-logs channel", "Brim made the #brim-logs channel."),
        (crate::overview_on::REPORT_LOG, _) => w("Make a private #reports channel for reports of members", "Brim made the #reports channel."),
        (QUARANTINE_CHANNELS, _) => w(
            "Deny the quarantine role in every channel",
            "Quarantined members cannot see the channels now.",
        ),
        (PRIVATE, i) if i.starts_with("log_channel_unlocked_") => w(
            "Lock a log channel so only Brim can purge it",
            "Only Brim can delete messages in the log channel now.",
        ),
        (PRIVATE, _) => w("Hide a public log channel from members", "The log channel is private now."),
        (STAFF_HOIST, _) => w(
            "Show each staff role as its own group in the member list",
            "Staff roles show as their own groups now.",
        ),
        (BOT_HOIST, _) => w(
            "Give Brim its own group in the member list",
            "Brim shows as its own group now.",
        ),
        (LOOSE_CHANNELS, _) => w(
            "Move the channels outside a category into Text Channels and Voice Channels",
            "The channels are in categories now.",
        ),
        (TICKET_LOG_PLACE, _) => w(
            "Move the log channels back into their category",
            "The log channels are in their category now.",
        ),
        (CATCH_CHANNEL, "catch_unset") => w(
            "Make a golden channel where Auto Setup puts it",
            "Brim made the golden channel.",
        ),
        (CATCH_CHANNEL, "catch_off") => w("Turn on the golden channel", "The golden channel is on now."),
        (crate::overview_on::LOGGING_ON, _) => w("Turn on Logging", "Logging is on now."),
        (crate::overview::GONE_AGAIN, "appeals_no_channel") => w(
            "Make a private #appeals channel",
            "Brim made the #appeals channel.",
        ),
        (crate::greetings::JOIN_LINE, _) => w(
            "Turn off Discord's own join line",
            "Discord no longer posts its join line. Boost and other system messages stay.",
        ),
        (crate::overview_on::RESTORE_ON, _) => w(
            "Turn on every part of Restore after a nuke",
            "Brim undoes all of an attack now.",
        ),
        (crate::overview_on::BACKUP_NOW, _) => w(
            "Take a backup now",
            "Brim takes a backup now. The Backups page shows it when it is done.",
        ),
        (crate::overview_on::PERMITS_MOVE, _) => w(
            "Move the permits from roles to members",
            "Brim moves the permits now. The result goes to the security log.",
        ),
        (CATCH_CHANNEL, _) => w(
            "Make a new golden channel where Auto Setup puts it",
            "Brim made the golden channel again.",
        ),
        (GOLDEN_NAME, _) => w(
            "Rename the golden channel to #golden-channel",
            "The golden channel is #golden-channel again.",
        ),
        (CATCH_FILES, _) => w(
            "Allow files in the golden channel",
            "Members can send files in the golden channel now.",
        ),
        (STANDARD_ACCESS, _) => w(
            "Give the channels the standard permissions",
            "The channels have the standard permissions now.",
        ),
        (STAFF_ACCESS, _) => w(
            "Let every staff role into the Logs and Staff categories",
            "Every staff role can use the Logs and Staff categories now.",
        ),
        (EXPRESSIONS, _) => w(
            "Take emoji, sticker, sound and event permissions from members and Moderators",
            "Members cannot make emojis, stickers, sounds or events now.",
        ),
        (crate::overview::LOG_READERS, _) => w(
            "Hide a log channel from roles and members without a staff permit",
            "Only staff with a permit can read the log channel now.",
        ),
        (crate::overview::GONE_AGAIN, _) => w(
            "Make the deleted channels again",
            "Brim made the deleted channels again.",
        ),
        (crate::feeds::ROUTES_FIX, _) => w(
            "Post the events of unusable channels in the feed's channel",
            "Those events post in the feed's channel now.",
        ),
        (crate::feeds::AGAIN, _) => w(
            "Check a stopped feed again",
            "Brim checks the feed again now. The Webhooks page shows the result.",
        ),
        (crate::discord_edit::END_FIX, "discord_edit_role") => w(
            "Take the Edit in Discord role off",
            "Brim takes the role off now.",
        ),
        (crate::discord_edit::END_FIX, _) => w(
            "End Edit in Discord now",
            "Edit in Discord is off. Brim takes the role off now. Save or discard the changes on Channel Setup.",
        ),
        (crate::discord_edit::SAVE_FIX, _) => w(
            "Save the Edit in Discord changes",
            "Brim saved the changes. It sets the permissions on the new channels now.",
        ),
        (crate::overview::JOBS_AGAIN, _) => w(
            "Run the work Brim gave up on again",
            "Brim runs that work again now.",
        ),
        (crate::overview::BOT_IN, _) => w(
            "Let Brim into the channels it uses",
            "Brim can use those channels now.",
        ),
        (crate::lockdown::FIX, _) => {
            let does = f["does"].as_str().unwrap_or(&detail).to_string();
            (does, format!("Fix: {title}"), f["done"].as_str().unwrap_or("The lock check line is right now.").to_string())
        }
        (crate::staff_role::FIX, _) => w("Make the Staff role again", "Brim made the Staff role again."),
        (crate::staff_role::LEVEL_FIX, _) => w(
            "Make the deleted level roles again",
            "Brim made the level role again and gives it to the members of that level now.",
        ),
        (crate::exempt_roles::FIX, _) => w(
            "Make the role exemptions member exemptions",
            "Brim moves the members to exemptions by user ID now. The result goes to the security log.",
        ),
        (crate::voice::FIX, _) => w(
            "Take the deleted or full picks off the Voice list",
            "The voice settings do not use them now. Pick new ones on the Temporary channels page.",
        ),
        (crate::forms::CHANNEL_FIX, _) => w(
            "Make the deleted form channels again",
            "Brim makes the form channels again now. A form's card says when it is done.",
        ),
        (_, crate::overview_on::MEMBERS_SHUT) => w(
            "Turn on Verification",
            "Verification is on now. Members who verify get the role that opens the channels.",
        ),
        ("enable_suspicion", _) => w(
            "Turn on the suspicious account filter",
            "The suspicious account filter is on now.",
        ),
        ("test_mode_off_automod", _) => (
            "Auto Mod deletes messages and punishes members again.".into(),
            "Turn off the test mode of Auto Mod".into(),
            "Auto Mod works again.".into(),
        ),
        ("test_mode_off_joingate", _) => (
            "The Join Gate punishes new members who match its filters again.".into(),
            "Turn off the test mode of the Join Gate".into(),
            "The Join Gate works again.".into(),
        ),
        ("test_mode_off_catch", _) => (
            "Anyone who writes in the golden channel is softbanned again: banned and unbanned at once, and their last 7 days of messages are deleted.".into(),
            "Turn off the test mode of the golden channel".into(),
            "The golden channel works again.".into(),
        ),
        ("test_mode_off_joinraid", _) => (
            "Brim bans the accounts that join during a raid again.".into(),
            "Set the Join Raid action to Ban".into(),
            "Join Raid works again.".into(),
        ),
        ("enforce_permits", _) => w(
            "Turn on: remove dangerous roles from members without permits",
            "Brim takes the dangerous roles from members without a permit now.",
        ),
        (crate::security_setup::BACKUPS_FIX, _) => w("Turn on backups", "Backups are on now."),
        (crate::security_setup::FIX, _) => {
            let m: Vec<String> = r["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|c| format!("- {}", c["text"].as_str().unwrap_or_default()))
                .collect();
            (
                format!("{detail}\n{}", m.join("\n")),
                "Use the Setup wizard values".into(),
                "Brim uses the Setup wizard values now.".into(),
            )
        }
        ("verification_level", _) => w(
            "Set the server verification level to Medium",
            "The server verification level is Medium now.",
        ),
        ("content_filter", _) => w(
            "Scan media from all members",
            "Discord scans media from all members now.",
        ),
        ("notifications", _) => w(
            "Notify members only for mentions",
            "Members get notified only for mentions now.",
        ),
        ("keep_previous_staff", _) => w("Keep it", "Brim keeps it."),
        (s, _) if s.starts_with("rr_takeoff") => w(
            "Take the unsafe role off the reaction role menus",
            "The role is off the menus now. Members who hold it keep it.",
        ),
        (s, _) if s.starts_with("rr_repost") => w(
            "Post the deleted reaction role post again",
            "Brim posted the reaction role post again.",
        ),
        (s, _) if s.starts_with("rr_strip") => w(
            "Take the left-over reaction role from its members",
            "Brim takes the role from its members now. The result goes to the security log.",
        ),
        (s, _) if s.starts_with("rr_delmade") => w("Delete the role Brim made", "Brim deleted the role."),
        (s, _) if s.starts_with("rr_keep") => w("Keep the role", "Brim leaves the role as it is."),
        (s, _) if s.starts_with("enable_") => (
            detail.clone(),
            format!("Turn on {title} with the Setup wizard values"),
            format!("{title} is on now."),
        ),
        (_, "roles_bulk") => w(
            "Take dangerous permissions from every role and channel below Brim",
            "No role or channel below Brim gives dangerous permissions now.",
        ),
        (_, "everyone_perms") => w(
            "Take the dangerous permissions from @everyone",
            "@everyone has no dangerous permissions now.",
        ),
        (_, "quarantine_perms") => w(
            "Take the dangerous permissions from the quarantine role",
            "The quarantine role has no dangerous permissions now.",
        ),
        (_, "quarantine_not_right_under" | "quarantine_above_bot") => w(
            "Move the quarantine role right below Brim",
            "The quarantine role is right below Brim's role now.",
        ),
        (_, i) if i.starts_with("role_") => w(
            &format!("Take the dangerous permissions from a role: {title}"),
            "The role has no dangerous permissions now.",
        ),
        (_, i) if i.starts_with("overwrite_") => w(
            "Take the dangerous permissions from a channel overwrite",
            "The channel gives no dangerous permissions now.",
        ),
        // A row that says it itself.
        _ => (
            f["does"].as_str().unwrap_or(&detail).to_string(),
            format!("{}: {title}", f["label"].as_str().unwrap_or("Fix")),
            f["done"].as_str().unwrap_or("Brim made the change.").to_string(),
        ),
    }
}

/// What a row says, as a short key: a Keep holds while it is the same.
pub(crate) fn digest(text: &str) -> String {
    use sha2::{Digest, Sha256};
    let h = Sha256::digest(text.as_bytes());
    h[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// The kept rows of a server: (row id, what it said).
pub(crate) async fn kept(st: &AppState, guild: i64) -> Result<Vec<(String, String)>, ApiError> {
    Ok(
        sqlx::query_as("SELECT row_id, shown FROM overview_kept WHERE guild_id = $1")
            .bind(guild)
            .fetch_all(&st.db)
            .await?,
    )
}

/// Fills the model of every row: `need`, `does`, `line`, `done`, `all` on its Fix and Keep, a
/// Keep on choice rows, and a kept row counts as passed.
pub(crate) fn finish(rows: &mut [Value], kept: &[(String, String)]) {
    for r in rows.iter_mut() {
        let id = r["id"].as_str().unwrap_or_default().to_string();
        // A part that Brim cannot turn on yet has no Fix, but a Keep. So has a room only a person knows.
        if !r["fix"].is_object() && off_row(&id).is_none() && id != ONE_ROOM {
            continue;
        }
        let setting = r["fix"]["setting"].as_str().unwrap_or_default().to_string();
        let k = kind(&setting, &id);
        if k == Kind::Choice && r["severity"] != "ok" {
            let shown = shown(&id, r["detail"].as_str().unwrap_or_default());
            if kept.iter().any(|(i, s)| *i == id && *s == shown) {
                r["severity"] = json!("ok");
                r["detail"] = json!(format!(
                    "{} You chose to keep it as it is.",
                    r["detail"].as_str().unwrap_or_default()
                ));
                r["fix"] = Value::Null;
                r["keep"] = unkeep(&id);
            } else if !r["keep"].is_object() {
                r["keep"] =
                    json!({"label": "Keep", "setting": KEEP, "role_id": id, "shown": shown});
            }
        }
        for key in ["fix", "keep"] {
            if !r[key].is_object() {
                continue;
            }
            let mut one = r.clone();
            one["fix"] = r[key].clone();
            let s = one["fix"]["setting"]
                .as_str()
                .unwrap_or_default()
                .to_string();
            let (does, line, done) = match s.as_str() {
                KEEP => (
                    "Brim leaves it as it is and counts this check as passed. It shows again when it changes."
                        .to_string(),
                    String::new(),
                    "Brim leaves it as it is.".to_string(),
                ),
                UNKEEP => (
                    "This check shows again as a problem.".to_string(),
                    String::new(),
                    "The check shows again.".to_string(),
                ),
                _ => words(&one),
            };
            let f = &mut r[key];
            // A row that knows a higher bar itself (the recommended setup) keeps it.
            let floor = f["need"].as_u64().unwrap_or(0) as u8;
            f["need"] = json!(rank(need(Some(&s), f["role_id"].as_str())).max(floor));
            f["does"] = json!(does);
            f["done"] = json!(done);
            f["line"] = json!(line);
            // Who loses access is counted when the button is pressed (`ops::lose`): `{n}` is the count.
            let lose = match s.as_str() {
                EVERYONE_TO_MAIN => Some("every channel @everyone opened"),
                STANDARD_ACCESS => Some("these channels"),
                _ => None,
            };
            if let Some(what) = lose {
                f["lose"] = json!(format!(
                    "{{n}} members hold no main role and lose access to {what}."
                ));
                f["lose_unknown"] = json!(format!("Brim could not count the members who hold no main role. They lose access to {what}."));
            }
            // A lock check line set on purpose maybe (another role or one member): its own Fix.
            f["all"] = json!(key == "fix" && kind(&s, &id) == Kind::Security && f["own"] != true);
        }
    }
    // The Keep of each line of the recommended setup carries its own bar.
    for r in rows.iter_mut() {
        for c in r["changes"].as_array_mut().into_iter().flatten() {
            if c["keep"].is_object() {
                let id = c["keep"]["role_id"].as_str().map(String::from);
                c["keep"]["need"] = json!(rank(need(Some(KEEP), id.as_deref())));
                c["keep"]["does"] = json!("Brim leaves this setting as it is and counts it as fine. It shows again when the setting changes.");
                c["keep"]["done"] = json!("Brim leaves this setting as it is.");
                c["keep"]["line"] = json!("");
            }
        }
    }
    // Strip all covers each role and overwrite strip.
    let bulk = rows
        .iter()
        .any(|x| x["id"] == "roles_bulk" && x["fix"].is_object());
    if bulk {
        for r in rows.iter_mut() {
            let id = r["id"].as_str().unwrap_or_default();
            if (id.starts_with("role_") || id.starts_with("overwrite_")) && r["fix"].is_object() {
                r["fix"]["all"] = json!(false);
            }
        }
    }
    for r in rows.iter_mut() {
        if r["severity"] == "ok" && r["fix"].is_object() {
            r["fix"]["all"] = json!(false);
        }
    }
}

fn unkeep(id: &str) -> Value {
    json!({"label": "Show again", "setting": UNKEEP, "role_id": id})
}

/// The page's rank of a level: 3 Trusted Admin, 4 the owner or an Extra Owner.
fn rank(l: Level) -> u8 {
    match l {
        Level::Owner => 4,
        Level::Admin => 3,
        Level::Editor => 2,
        Level::Viewer => 1,
        Level::None => 0,
    }
}

/// Whether a row id may be kept: a choice row, or a line of the recommended setup.
fn may_keep(id: &str) -> bool {
    if let Some(key) = id.strip_prefix(PROFILE_LINE) {
        return crate::security_setup::wanted().contains_key(key);
    }
    choice(id)
}

/// The Keep of the row of `n` channels outside a category, for a setup that leaves them there.
pub(crate) fn keep_loose(n: usize) -> Option<(String, String)> {
    let row = brim_antinuke::security::loose_check(n)?;
    Some((row.id.clone(), shown(&row.id, &row.detail)))
}

/// Stores that row `id` is kept while it says `shown`.
pub(crate) async fn store_keep(
    db: impl sqlx::PgExecutor<'_>,
    guild: i64,
    id: &str,
    shown: &str,
) -> Result<(), ApiError> {
    sqlx::query(
        "INSERT INTO overview_kept (guild_id, row_id, shown) VALUES ($1, $2, $3)
         ON CONFLICT (guild_id, row_id) DO UPDATE SET shown = excluded.shown, at = now()",
    )
    .bind(guild)
    .bind(id)
    .bind(shown)
    .execute(db)
    .await?;
    Ok(())
}

/// The Keep and Show again of a row: stored per server, with what the row said.
pub(crate) async fn keep(
    st: &AppState,
    s: &Sess,
    guild: i64,
    config: &Value,
    setting: &str,
    id: Option<&str>,
    shown: Option<&str>,
) -> crate::api::Res {
    let id = id.filter(|i| may_keep(i)).ok_or_else(|| {
        ApiError::BadRequest("This check cannot be kept. Reload the page.".into())
    })?;
    if setting == KEEP {
        let shown = shown
            .filter(|x| x.len() <= 64)
            .ok_or_else(|| ApiError::BadRequest("Reload the page and try again.".into()))?;
        // The row can be of an old page: a part that is on now has nothing to keep, and the note
        // would hide the next time it goes off.
        let mut tx = st.db.begin().await?;
        let (_, now) = crate::store::locked(&mut tx, guild).await?;
        if off_row(id).is_some() && !off_rows(&now).contains(&off_id(id)) {
            return Err(ApiError::BadRequest(
                "This is on now, so there is nothing to keep. Reload the page.".into(),
            ));
        }
        store_keep(&mut *tx, guild, id, shown).await?;
        tx.commit().await?;
    } else {
        sqlx::query("DELETE FROM overview_kept WHERE guild_id = $1 AND row_id = $2")
            .bind(guild)
            .bind(id)
            .execute(&st.db)
            .await?;
    }
    let what = if setting == KEEP {
        "kept"
    } else {
        "showed again"
    };
    crate::api::log_by(
        st,
        s,
        guild,
        config,
        None,
        &format!("{what} the Overview check {id}"),
    )
    .await;
    Ok(Json(json!({"ok": true})))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fix_all_runs_only_security_rows_and_choices_get_a_keep() {
        let mut rows = vec![
            json!({"id": "staff_hoist", "severity": "warn", "title": "t", "detail": "d", "fix": {"label": "Fix", "setting": STAFF_HOIST}}),
            json!({"id": "quarantine_unset", "severity": "bad", "title": "t", "detail": "d", "fix": {"label": "Create role", "setting": QUARANTINE_ROLE}}),
            json!({"id": "backups_off", "severity": "warn", "title": "t", "detail": "d", "fix": {"label": "Turn on backups", "setting": "backups_on"}}),
            json!({"id": "voice_create_gone", "severity": "warn", "title": "t", "detail": "d", "fix": {"label": "Fix", "setting": "voice_picks"}}),
        ];
        finish(&mut rows, &[]);
        assert_eq!(rows[0]["fix"]["all"], false);
        assert_eq!(rows[0]["keep"]["setting"], KEEP);
        assert_eq!(rows[1]["fix"]["all"], true);
        assert_eq!(rows[1]["fix"]["need"], 3);
        assert!(rows[1]["keep"].is_null());
        // Backups need the owner: the page leaves them out of a Trusted Admin's Fix all.
        assert_eq!(rows[2]["fix"]["need"], 4);
        // Off is the owner's choice: a Keep, and never part of Fix all.
        assert_eq!(rows[2]["fix"]["all"], false);
        assert_eq!(rows[2]["keep"]["need"], 4);
        assert_eq!(rows[3]["fix"]["all"], false);
        for r in &rows {
            assert!(!r["fix"]["done"]
                .as_str()
                .unwrap()
                .contains("has been fixed"));
            assert!(!r["fix"]["line"].as_str().unwrap().is_empty());
        }
        // Kept with the same text: passed, with Show again. Another text: a problem again.
        let shown = digest("d");
        let mut again = vec![rows[0].clone()];
        again[0]["keep"] = Value::Null;
        let mut changed = again.clone();
        finish(&mut again, &[("staff_hoist".into(), shown.clone())]);
        assert_eq!(again[0]["severity"], "ok");
        assert_eq!(again[0]["keep"]["setting"], UNKEEP);
        changed[0]["detail"] = json!("other");
        finish(&mut changed, &[("staff_hoist".into(), shown)]);
        assert_eq!(changed[0]["severity"], "warn");
    }

    /// A part that the person turned off in the setup is no fault, whatever its other settings say
    /// later. Only a person who may keep the row stores it, and turning the part on ends it.
    #[test]
    fn a_part_turned_off_in_the_setup_is_kept() {
        let set = [
            json!(["joingate.enabled", false]),
            json!(["backups.enabled", false]),
            json!(["joinraid.enabled", true]),
        ];
        let off = json!({"joingate": {"enabled": false}, "backups": {"enabled": false},
            "joinraid": {"enabled": false}, "modules": {"protection": true}});
        let kept = keep_off(&off, &set, Level::Owner);
        let ids: Vec<&str> = kept.iter().map(|k| k.0.as_str()).collect();
        assert_eq!(ids, ["module_join_gate", "backups_off"]);
        assert_eq!(keep_off(&off, &set, Level::Admin).len(), 1);
        let row = |detail: &str, fix: Value| json!({"id": "module_join_gate", "severity": "warn", "title": "t", "detail": detail, "fix": fix});
        for r in [
            row(
                "one",
                json!({"label": "Turn on", "setting": "enable_joingate"}),
            ),
            row("two", Value::Null),
        ] {
            let mut open = [r.clone()];
            finish(&mut open, &[]);
            assert_eq!(open[0]["keep"]["setting"], KEEP);
            let mut one = [r];
            finish(&mut one, &kept);
            assert_eq!(one[0]["severity"], "ok");
        }
        let mut on = off.clone();
        on["joingate"]["enabled"] = json!(true);
        assert!(off_rows(&off).contains(&"module_join_gate"));
        assert!(!off_rows(&on).contains(&"module_join_gate"));
        for (id, ..) in OFF_ROWS {
            assert!(may_keep(id), "{id}");
        }
    }

    #[test]
    fn only_choice_rows_and_profile_lines_can_be_kept() {
        assert!(may_keep("staff_hoist") && may_keep("loose_channels"));
        assert!(may_keep("note_golden_name"));
        assert!(may_keep("security_profile:automod.auto_lockdown.enabled"));
        assert!(!may_keep("security_profile:nothing.here"));
        assert!(!may_keep("quarantine_unset"));
        assert!(!may_keep("log_readers_5"));
    }
}
