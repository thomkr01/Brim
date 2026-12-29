//! The jobs of `scheduled_jobs` in everyday words: one list for the post Brim makes when it gives a
//! job up and for the Overview. A new job kind gets its line here (the bot's scheduler tests check
//! that every kind it runs has one), and its place in [`DROPPED_ON_RETURN`] or [`KEPT_ON_RETURN`].
use sqlx::PgPool;

/// What people read about one kind of job.
pub struct Words {
    pub kind: &'static str,
    /// What did not happen, after "Brim could not finish".
    pub name: &'static str,
    pub then: Then,
    /// One run does the work for the whole server, so the next one that works ends what an earlier
    /// one could not do, and the same cause twice is one piece of news.
    pub whole: bool,
}

/// What to do about a job Brim gave up on.
#[derive(Clone, Copy)]
pub enum Then {
    /// The Overview has Run again for it: a Trusted Admin may run it days later, as it reads the
    /// server as it is then.
    Again,
    /// What to do, in one or two sentences.
    Do(&'static str),
}

/// The step of [`Then::Again`].
const RUN_AGAIN: &str =
    "When that is solved, open Overview on the dashboard and press Run again at “Brim gave up on some work”.";
/// Work that was only a message or a record.
const NOTHING: &str = "There is nothing you have to do.";
/// Why, when the error is Brim's own and its text says nothing to a server's staff.
pub const INSIDE: &str = "an error inside Brim";

impl Then {
    pub fn text(self) -> &'static str {
        match self {
            Then::Again => RUN_AGAIN,
            Then::Do(t) => t,
        }
    }
}

const fn one(kind: &'static str, name: &'static str, then: Then) -> Words {
    Words {
        kind,
        name,
        then,
        whole: false,
    }
}

const fn whole(kind: &'static str, name: &'static str, then: Then) -> Words {
    Words {
        kind,
        name,
        then,
        whole: true,
    }
}

use Then::{Again, Do};

pub const WORDS: &[Words] = &[
    // Moderation.
    one(
        "unban",
        "the end of a timed ban",
        Do("Take the ban away in Discord: Server Settings > Bans."),
    ),
    one(
        "timeout_renew",
        "making a long timeout go on",
        Do("Time the member out again if the timeout must go on."),
    ),
    one(
        "timeout_end",
        "the log of a timeout that ended",
        Do(NOTHING),
    ),
    one(
        "restore_main_roles",
        "giving a member's roles back after a timeout",
        Do("Look at the member's roles in Discord and give back the ones that are missing."),
    ),
    one(
        "staff_lift",
        "an unban or a release from quarantine",
        Do("Press Unban or Release on the dashboard again."),
    ),
    one(
        "appeal_accept",
        "lifting a punishment after an accepted appeal",
        Do("Unban the member, or end their timeout or quarantine, in Discord."),
    ),
    one("appeal_log", "the log of an appeal", Do(NOTHING)),
    one("note_log", "the log of a note", Do(NOTHING)),
    one("case_log", "the log of a case", Do(NOTHING)),
    one("feed_broken_log", "the log of a stopped feed", Do(NOTHING)),
    one("case_delete_log", "the log of a deleted case", Do(NOTHING)),
    one(
        "old_cases_log",
        "the log of the old cases that were deleted",
        Do(NOTHING),
    ),
    one(
        "report_post",
        "posting a report",
        Do("Open the report on the dashboard's Reports page."),
    ),
    one(
        "delete_message",
        "deleting a message",
        Do("Delete the message in Discord."),
    ),
    one(
        "confirm_expire",
        "closing a question that nobody answered",
        Do(NOTHING),
    ),
    one(
        "slowmode_off",
        "the end of auto slowmode in a channel",
        Do("Set the channel's slowmode in Discord."),
    ),
    one(
        "sticky_restore",
        "giving a member who came back their roles",
        Do("Look at the member's roles in Discord and give back the ones that are missing."),
    ),
    one(
        "quarantine_dm",
        "the message to a member in quarantine",
        Do(NOTHING),
    ),
    one(
        "quarantine_dm_cooldown",
        "the pause between two quarantine messages",
        Do(NOTHING),
    ),
    one(
        "change_log_notice",
        "the note on what a log channel gets now",
        Do(NOTHING),
    ),
    whole(
        "catch_notice",
        "the warning in the golden channel",
        Do("Save the Golden Channel page on the dashboard again."),
    ),
    whole(
        "keyword_rule_sync",
        "bringing the blocked words to Discord AutoMod",
        Do("Save the blocked words on the dashboard again."),
    ),
    whole(
        "enforce_permits_sweep",
        "taking dangerous roles away",
        Again,
    ),
    whole(
        "quarantine_role_move",
        "giving the members in quarantine the new Quarantine role",
        Again,
    ),
    // Protection.
    one(
        "lock",
        "a lock",
        Do("Look at the channels in Discord, then lock again on the dashboard's Lockdown page."),
    ),
    one(
        "unlock",
        "an unlock",
        Do("Press Unlock on the dashboard's Lockdown page."),
    ),
    one(
        "lock_update",
        "posting a lockdown update",
        Do("Send the update again on the dashboard's Lockdown page."),
    ),
    one(
        "panic_start",
        "the start of panic mode",
        Do("Start panic mode again."),
    ),
    one(
        "panic_resume",
        "the start of panic mode",
        Do("Start panic mode again."),
    ),
    whole(
        "panic_lock",
        "locking the server in panic mode",
        Do("Lock the server on the dashboard's Lockdown page while panic mode is on."),
    ),
    whole(
        "panic_open",
        "opening a whitelisted category in panic mode",
        Do("Let the members write in the category in Discord while panic mode is on."),
    ),
    one(
        "panic_end",
        "the end of panic mode",
        Do("Press Unlock on the dashboard's Lockdown page, then look at the roles in Discord."),
    ),
    one(
        "nuke_revert",
        "undoing an attack on the server",
        Do("Open the Revert Center on the dashboard and undo what is left there."),
    ),
    one(
        "revert_rows",
        "undoing changes from the Revert Center",
        Do("Open the Revert Center and undo what is left there."),
    ),
    whole(
        "auto_lock",
        "locking the server against spam",
        Do("Lock the server on the dashboard's Lockdown page while the spam goes on."),
    ),
    one(
        "raid_punish",
        "removing a raider",
        Do("Kick or ban the member in Discord."),
    ),
    one(
        "raid_lock",
        "locking the server in a raid",
        Do("Lock the server on the dashboard's Lockdown page while the raid goes on."),
    ),
    one("raid_end", "the report of a raid", Do(NOTHING)),
    one("voice_raid_end", "the report of a voice raid", Do(NOTHING)),
    one(
        "owner_notice",
        "the message to the owner about a protection that was turned off",
        Do("Look at History on the dashboard."),
    ),
    whole(
        "requarantine_missed",
        "quarantining members who left and came back while Brim was offline",
        Again,
    ),
    one(
        "missed_joins",
        "checking who joined while Brim was offline",
        Again,
    ),
    one(
        "raider_check",
        "checking a member who is on the Raider List",
        Do("Look for the member in Discord, and ban them if they should go."),
    ),
    whole(
        "raider_scan",
        "looking for members who are on the Raider List",
        Do("Start the scan again on the dashboard's Raider List page."),
    ),
    one(
        "raider_lift",
        "undoing what the Raider List did to a member",
        Do("Unban the member in Discord, or release them from quarantine."),
    ),
    one(
        "raider_notify",
        "a message about the Raider List",
        Do(NOTHING),
    ),
    one(
        "raider_autolist",
        "adding an account to the Raider List",
        Do("Add the account on the Raider List page."),
    ),
    // Verification.
    whole(
        "verify_grant_all",
        "giving the verification role to the members who are here",
        Again,
    ),
    whole(
        "verify_sweep",
        "asking the members without the verification role to verify",
        Again,
    ),
    whole(
        "verify_catch_up",
        "checking the verification roles given while Brim was offline",
        Again,
    ),
    whole(
        "verify_look",
        "checking that new members can verify",
        Do("Open Overview on the dashboard and look at the verification rows."),
    ),
    one(
        "verify_give",
        "giving a member the verification role",
        Do("Give the member the role in Discord."),
    ),
    one(
        "verify_grant",
        "giving a member who verified the role",
        Do("Verify the member with the verify command."),
    ),
    one(
        "verify_blocked",
        "the log of a member who could not verify",
        Do(NOTHING),
    ),
    one(
        "verify_deadline",
        "removing a member who did not verify in time",
        Do("Kick the member in Discord if they still have not verified."),
    ),
    one(
        "verify_hold",
        "quarantining a new member who did not verify yet",
        Do("Quarantine the member with the quarantine command if they have not verified."),
    ),
    one("verify_remind", "reminding a member to verify", Do(NOTHING)),
    // Settings, roles and channels.
    whole("config_follow", "the work after saved settings", Again),
    whole(
        "config_ranges",
        "moving old settings into their range",
        Do("Open the page on the dashboard and save it again."),
    ),
    whole("permit_sync", "giving the permit roles", Again),
    whole("exempt_roles_move", "moving exempt roles to members", Again),
    one(
        "staff_role_off",
        "taking the Staff role off",
        Do("Take the Staff role off the members in Discord, or delete the role."),
    ),
    one(
        "role_give_all",
        "giving a role to everyone",
        Do("Start it again on the dashboard."),
    ),
    one(
        "channel_push",
        "a Channel Setup push",
        Do("Open Channel Setup on the dashboard and press Push again."),
    ),
    one(
        "discord_edit_end",
        "the end of Edit in Discord",
        Do("Take the Edit in Discord role off the member in Discord."),
    ),
    one(
        "backup_create",
        "making a backup",
        Do("Make the backup again on the dashboard's Backups page."),
    ),
    one(
        "backup_load",
        "loading a backup",
        Do("Look at the server, then load the backup again on the dashboard's Backups page."),
    ),
    one(
        "load_log",
        "the log of a loaded backup or layout file",
        Do(NOTHING),
    ),
    whole(
        "auto_backup",
        "an automatic backup",
        Do("Brim tries again by itself every 10 minutes and tells you no more about this cause."),
    ),
    whole(
        "owner_check",
        "checking who owns the server",
        Do("Brim looks again when it starts."),
    ),
    whole(
        "rescue_expired",
        "asking the owner to make a new rescue key",
        Do("The owner makes a new rescue key on the dashboard."),
    ),
    whole(
        "setup_message",
        "the setup message to the server owner",
        Do("Open the dashboard to set Brim up."),
    ),
    one(
        "data_request",
        "a request about personal data",
        Do("The bot owner answers it again on the dashboard."),
    ),
    // Giveaways.
    one("giveaway_end", "the end of a giveaway", Again),
    whole(
        "giveaway_refresh",
        "the number of entries on a giveaway",
        Do(NOTHING),
    ),
    one(
        "giveaway_repost",
        "posting a giveaway again",
        Do("Open the giveaway on the dashboard and post it again."),
    ),
    one(
        "giveaway_announce",
        "posting the winners of a giveaway",
        Do("The winners are on the dashboard's Giveaways page. Post them yourself."),
    ),
    one(
        "giveaway_action",
        "a change to a giveaway",
        Do("Open the giveaway on the dashboard and do it again."),
    ),
    one(
        "giveaway_dm",
        "the message to a giveaway winner",
        Do("Tell the winner yourself, and give them the winner role if the giveaway has one."),
    ),
    one(
        "giveaway_role_off",
        "taking a giveaway's winner role off",
        Do("Take the winner role off the member in Discord."),
    ),
    one(
        "giveaway_thread",
        "the thread for giveaway winners",
        Do("Make a thread for the winners in Discord."),
    ),
    one(
        "giveaway_thread_close",
        "closing the thread of giveaway winners",
        Do("Close the thread in Discord."),
    ),
    one(
        "giveaway_claim",
        "drawing a new winner after a prize was not claimed",
        Do("Redraw the place on the dashboard's Giveaways page."),
    ),
    // Forms.
    one("form_response", "the review post of a form answer", Again),
    one("form_roles", "the roles of a form answer", Again),
    one("form_ticket", "the ticket of a form answer", Again),
    one("form_channel", "the channel of a form", Again),
    one(
        "form_decided",
        "telling a member about the decision on their form answer",
        Do("Tell the member yourself."),
    ),
    one(
        "form_posts_gone",
        "taking the buttons off the posts of a deleted form",
        Do("Delete the old review posts in Discord."),
    ),
    one(
        "form_open",
        "opening a form at its time",
        Do("Open the form on the dashboard."),
    ),
    one(
        "form_close",
        "closing a form at its time",
        Do("Close the form on the dashboard."),
    ),
    // Tickets, reaction roles, temporary voice channels.
    one(
        "ticket_close_check",
        "closing a ticket",
        Do("Close the ticket again."),
    ),
    whole(
        "ticket_type_rename",
        "giving the posted ticket panels the new type names",
        Do("Post the ticket panels again from the dashboard."),
    ),
    one(
        "rr_react",
        "updating a reaction role message",
        Do("Save the reaction role message on the dashboard again."),
    ),
    one(
        "rr_strip",
        "taking a reaction role from members",
        Do("Take the role off the members in Discord."),
    ),
    whole("rr_catchup", "catching up reaction roles", Again),
    one(
        "temp_voice_end",
        "removing an empty temporary voice channel",
        Do("Delete the channel in Discord."),
    ),
    one(
        "temp_voice_claim",
        "giving a temporary voice channel to a new owner",
        Do("A member in the channel can claim it."),
    ),
    one(
        "temp_voice_disconnect",
        "taking everyone out of the temporary voice channels",
        Do("Take the members out of the voice channels in Discord."),
    ),
];

/// The kinds that go when Brim comes back to a server it had left and their time came meanwhile
/// ([`KEPT_ON_RETURN`] has the others): a lock, a punishment, a restore or a post that nobody expects
/// any more, perhaps weeks later.
pub const DROPPED_ON_RETURN: &[&str] = &[
    // They lock, punish or take something away.
    "lock",
    "auto_lock",
    "panic_start",
    "panic_resume",
    "panic_lock",
    "raid_lock",
    "raid_punish",
    "raider_check",
    "requarantine_missed",
    "missed_joins",
    "rr_strip",
    "verify_deadline",
    "verify_hold",
    "verify_sweep",
    "verify_catch_up",
    "temp_voice_disconnect",
    // They change much of the server at once.
    "nuke_revert",
    "revert_rows",
    "backup_create",
    "backup_load",
    "channel_push",
    "role_give_all",
    // They hand out something for an answer or a prize of that time.
    "giveaway_action",
    "form_roles",
    "form_ticket",
    "temp_voice_claim",
    // They only post, log or send a message.
    "timeout_end",
    "appeal_log",
    "note_log",
    "case_log",
    "case_delete_log",
    "old_cases_log",
    "feed_broken_log",
    "load_log",
    "report_post",
    "lock_update",
    "quarantine_dm",
    "quarantine_dm_cooldown",
    "raid_end",
    "voice_raid_end",
    "setup_message",
    "verify_blocked",
    "verify_remind",
    "giveaway_repost",
    "giveaway_announce",
    "giveaway_dm",
    "giveaway_thread",
    "form_response",
    "form_decided",
    "change_log_notice",
];

/// The kinds that still run then: without them somebody stays punished or locked out, or something
/// stays open for ever.
pub const KEPT_ON_RETURN: &[&str] = &[
    // They end a punishment or a lock, or give roles back.
    "unban",
    "unlock",
    "panic_end",
    "panic_open",
    "staff_lift",
    "appeal_accept",
    "raider_lift",
    "restore_main_roles",
    "sticky_restore",
    "slowmode_off",
    // It goes on with a timeout only until the end that staff chose.
    "timeout_renew",
    // They let members in who verified, or who were there before verification.
    "verify_grant_all",
    "verify_grant",
    "verify_give",
    // They end what had an end.
    "giveaway_end",
    "giveaway_claim",
    "giveaway_role_off",
    "giveaway_thread_close",
    "discord_edit_end",
    "staff_role_off",
    "form_open",
    "form_close",
    "form_posts_gone",
    "temp_voice_end",
    "ticket_close_check",
    "confirm_expire",
    "delete_message",
    // They read the server and the settings as they are now.
    "config_follow",
    "config_ranges",
    "permit_sync",
    "enforce_permits_sweep",
    "quarantine_role_move",
    "raider_scan",
    "exempt_roles_move",
    "keyword_rule_sync",
    "catch_notice",
    "verify_look",
    "owner_check",
    "rescue_expired",
    "auto_backup",
    "form_channel",
    "giveaway_refresh",
    "ticket_type_rename",
    "rr_react",
    "rr_catchup",
    // The owner must know that a protection was turned off, also late.
    "owner_notice",
    // They are not of one server, so Brim never leaves theirs.
    "data_request",
    "raider_notify",
    "raider_autolist",
];

/// The kinds that stay when a server deletes its data while Brim is in it. They take back what Brim
/// did: the end of a temp ban, the rest of a long timeout, the main roles a timeout took, a
/// giveaway role that ends, and an automatic slowmode.
pub const KEPT_ON_PURGE: &[&str] = &[
    "unban",
    "timeout_renew",
    "restore_main_roles",
    "giveaway_role_off",
    "slowmode_off",
];

fn words(kind: &str) -> Option<&'static Words> {
    WORDS.iter().find(|w| w.kind == kind)
}

/// The job in everyday words. A kind of a newer Brim has none yet.
pub fn name(kind: &str) -> &'static str {
    words(kind).map_or("some work", |w| w.name)
}

/// What to do about a job of this kind that Brim gave up on.
pub fn then(kind: &str) -> &'static str {
    words(kind).map_or("Look at Overview on the dashboard.", |w| w.then.text())
}

/// The kinds the Overview's Run again queues.
pub fn runs_again() -> Vec<&'static str> {
    let again = WORDS.iter().filter(|w| matches!(w.then, Then::Again));
    again.map(|w| w.kind).collect()
}

fn is_whole(kind: &str) -> bool {
    words(kind).is_some_and(|w| w.whole)
}

/// In the payload of a kept job for the whole server: no post told staff of it yet ([`told`]).
pub const UNTOLD: &str = "untold";

/// Keeps a job Brim gave up on for the Overview (7 days). False when staff know of it: work for the
/// whole server failed for the same cause, was not done since, and a post told of it ([`told`]).
/// Other work is told each time, as nobody tells Brim when staff did the last one by hand; so is work
/// a person asked for (`by`).
pub async fn gave_up(
    db: &PgPool,
    guild: i64,
    kind: &str,
    payload: &serde_json::Value,
    why: &str,
) -> sqlx::Result<bool> {
    let whole = is_whole(kind) && payload["by"].is_null();
    let mut payload = payload.clone();
    if payload["by"].is_null() {
        let known: Vec<bool> = sqlx::query_scalar(
            "UPDATE jobs_given_up SET at = now()
             WHERE guild_id = $1 AND kind = $2 AND error = $4 AND ($5 OR payload = $3)
             RETURNING payload ? $6",
        )
        .bind(guild)
        .bind(kind)
        .bind(&payload)
        .bind(why)
        .bind(whole)
        .bind(UNTOLD)
        .fetch_all(db)
        .await?;
        if !known.is_empty() {
            return Ok(!whole || known.contains(&true));
        }
    }
    if let (true, Some(p)) = (whole, payload.as_object_mut()) {
        p.insert(UNTOLD.into(), true.into());
    }
    sqlx::query(
        "INSERT INTO jobs_given_up (guild_id, kind, payload, error) VALUES ($1, $2, $3, $4)",
    )
    .bind(guild)
    .bind(kind)
    .bind(payload)
    .bind(why)
    .execute(db)
    .await?;
    Ok(true)
}

/// A post told staff of what [`gave_up`] kept.
pub async fn told(db: &PgPool, guild: i64, kind: &str, why: &str) -> sqlx::Result<()> {
    sqlx::query(
        "UPDATE jobs_given_up SET payload = payload - $4
         WHERE guild_id = $1 AND kind = $2 AND error = $3 AND payload ? $4",
    )
    .bind(guild)
    .bind(kind)
    .bind(why)
    .bind(UNTOLD)
    .execute(db)
    .await?;
    Ok(())
}

/// The ban of `user` is gone, whoever lifted it: every unban of them that Brim gave up on is done.
pub async fn unbanned(db: &PgPool, guild: i64, user: i64) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM jobs_given_up j WHERE guild_id = $1 AND (
           (payload->>'user' = $2::text AND (kind IN ('unban', 'raider_lift')
              OR (kind = 'staff_lift' AND payload->>'what' = 'unban')))
           OR (kind = 'appeal_accept' AND EXISTS (SELECT 1 FROM appeals a
              WHERE a.guild_id = $1 AND a.user_id = $2 AND a.kind = 'ban'
                AND a.id::text = j.payload->>'id')))",
    )
    .bind(guild)
    .bind(user)
    .execute(db)
    .await?;
    Ok(())
}

/// The locks `open` (as in a job's payload) are lifted, or with `all` nothing is locked any more: the
/// unlocks and unfinished locks of them that Brim gave up on are done. With `all` the end of panic
/// mode too, as its unlock is what was left of it.
pub async fn unlocked(
    db: &PgPool,
    guild: i64,
    open: &[serde_json::Value],
    all: bool,
) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM jobs_given_up WHERE guild_id = $1 AND (
           (kind = 'unlock' AND ($3 OR payload->'lock' = ANY($2)))
           OR (kind = 'lock' AND payload ? 'finish' AND ($3 OR payload->'finish' = ANY($2)))
           OR (kind IN ('panic_end', 'panic_lock', 'panic_open', 'auto_lock', 'raid_lock') AND $3))",
    )
    .bind(guild)
    .bind(open)
    .bind(all)
    .execute(db)
    .await?;
    Ok(())
}

/// Panic mode has ended: an end or a lock of it that Brim gave up on is done.
pub async fn panic_ended(db: &PgPool, guild: i64) -> sqlx::Result<()> {
    sqlx::query(
        "DELETE FROM jobs_given_up WHERE guild_id = $1 AND kind IN ('panic_end', 'panic_lock', 'panic_open')",
    )
    .bind(guild)
    .execute(db)
    .await?;
    Ok(())
}

/// This work was done, or nothing asks for it any more: what Brim gave up on before leaves the
/// Overview, and the same cause is told again when it comes back. Work that is not for the whole
/// server ends only its own row, by its `payload`.
pub async fn solved(
    db: &PgPool,
    guild: i64,
    kinds: &[&str],
    payload: &serde_json::Value,
) -> sqlx::Result<()> {
    let whole: Vec<&str> = kinds.iter().copied().filter(|k| is_whole(k)).collect();
    sqlx::query(
        "DELETE FROM jobs_given_up
         WHERE guild_id = $1 AND kind = ANY($2) AND (kind = ANY($3) OR payload = $4)",
    )
    .bind(guild)
    .bind(kinds)
    .bind(whole)
    .bind(payload)
    .execute(db)
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every line reads for someone who knows no job names, and stands once.
    #[test]
    fn the_words_are_everyday_words() {
        for (i, w) in WORDS.iter().enumerate() {
            assert!(
                WORDS[..i].iter().all(|o| o.kind != w.kind),
                "{} twice",
                w.kind
            );
            for text in [w.name, w.then.text()] {
                assert!(!text.contains('_') && !text.contains('`'), "{text}");
                for bad in ["see logs", "bot log", "by hand", "job", "—"] {
                    assert!(!text.contains(bad), "{}: {text}", w.kind);
                }
            }
            assert!(w.then.text().ends_with('.'), "{}", w.kind);
        }
        // Each kind has one answer to what happens to it when Brim comes back to a server.
        let mut sorted = [DROPPED_ON_RETURN, KEPT_ON_RETURN].concat();
        let mut all: Vec<&str> = WORDS.iter().map(|w| w.kind).collect();
        sorted.sort_unstable();
        all.sort_unstable();
        assert_eq!(sorted, all);
        for k in crate::jobs::HEAVY.iter().chain(&crate::jobs::URGENT) {
            assert!(words(k).is_some(), "{k} has no words");
        }
        assert!(runs_again().contains(&"giveaway_end"));
        assert!(["unlock", "backup_load"]
            .iter()
            .all(|k| !runs_again().contains(k)));
    }
}
