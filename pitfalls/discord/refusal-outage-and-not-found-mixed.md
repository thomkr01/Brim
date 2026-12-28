# A refusal, an outage and "not found" were treated as one

When: Code reads the error of a Discord call.
Do: 404 means gone, other 4xx refused, 429 and 5xx mean try again. Use `http_err::member`, `refused`, `best_effort`. For a gone thing read Discord's error `code` too.
Why: Every error was read as the most common one.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Discord calls, Message Builder.

## Cases

### A 404 for a member who left was read as done, or as failed

An accepted timeout appeal read it as "already lifted", although Discord keeps the timeout for a rejoin. A quarantine release read it as a failure, so the account stayed quarantined. *Avoid:* say for each call what "Unknown Member" means for the state that Brim keeps. *Test:* `a_timeout_appeal_of_a_member_who_left_waits_for_them`, `a_member_who_left_is_released`.

### A 429 counted as a refusal.

`http_err::refused` took every 4xx as "Discord says no", also 429, so a rate-limited call was dropped and not tried again. *Avoid:* `refused` leaves out 429; a 429 is Discord's pace and is tried again.

### A banned user showed as not banned.

`info` took every error of the ban read for "not banned", also a missing Ban Members or an outage. *Avoid:* `http_err::ban`, and show "Unknown" for an error. Test: `a_ban_that_cannot_be_read_is_unknown`.

### A Discord outage is not a refusal.

`commands::apply_dm` turned every failed Discord call, a 502 too, into a refusal reply. A job that bans through it (Ban Sync copy) marked the row skipped and never retried. The error arm did not tell "Discord said no" (4xx) from "Discord did not answer" (5xx, timeout).
*Avoid:* only a 4xx is a refusal (`http_err::refused`); anything else returns `Err`, so jobs retry and commands show "Something went wrong". Other `http_err::why` uses are fine: `confirm`, `reports`, `appeals`, `slash`, `tickets::dm` answer a person who can press again; `verify::deleted` sends the failure to the owner; `joingate::punish` returns the error after its log, so the job retries.
Join and voice raid punishments only logged the error in a loop, so a 5xx left the raider in. They go through `joingate::punish_or_retry`, which queues a `raid_punish` job for anything not a refusal. A retry is safe only when the error means the action did not happen: `joingate::finish` returned its Join Gate log's error, so a ban that worked plus a failed log was punished again. `finish` only warns now; Warn (case written first) is never retried; the job skips whoever is immune or allowed by then; `raiders::allow` (every unban, ban appeal, Allow) drops a pending retry.

### A failed webhook read marked the webhook as deleted

After a new bot token, each answer but 2xx to the read of the webhook counted as deleted, so one 502 made all its copies not editable. *Avoid:* only 404 says that a thing is gone. *Test:* `an_outage_does_not_mark_a_webhook_as_deleted`.

### A gone webhook looked like a gone message.

Discord answers 404 for both "Unknown Webhook" (10015) and "Unknown Message" (10008). Treating every 404 as "copy deleted" hid live copies from the Sent log, and Delete left them up. *Avoid:* read Discord's error `code`, not only the status; delete a copy as the bot when its webhook is gone, and keep a webhook while copies it posted are still up.

### A refused edit of a post stopped the DM after it

The `form_decided` job draws the review post and then sends the DM. The edit passed only a 404, so a lost View Channel there failed every try and the member got no DM. *Avoid:* a cosmetic edit before a needed step passes a refusal that will not change (10003, 50001, 50013) and logs it. *Test:* `a_decision_reaches_the_member_when_brim_cannot_edit_the_review_post`.

### A request that Brim could not build counted as an outage

`http_err::outage` took every error without an answer of Discord as an outage, also a message that the client refuses to build (too many characters). Work that waits for the end of an outage tries such a request again and again.
*Avoid:* `outage` leaves out the errors of a request that was never sent. `http_err::passing` is the one question for "does the same call work later".
*Check:* none, because the client finds these errors before a call.

### A saved id can point at something deleted in Discord.

Config keeps ids after the role or channel is gone (deleted by hand, backup restore). Auto Setup answered "internal error": the saved Quarantine role was deleted, the PATCH got 404, the whole setup stopped. With the role deleted, each quarantine PATCHed a list holding the dead id, Discord refused it, and no human could be quarantined.
*Avoid:* treat a 404 on a saved id as "missing" and make it again (`sections::create` checks an existing id first); never let a 404 on reuse fail a whole setup. `quarantine_as` reads the live roles, leaves a missing quarantine role out (the member is stripped to their managed roles) and posts "Quarantine role missing" in the anti-nuke log. The hold and the live containment check use the same `quarantine_parts`.
Other half: a revert, panic restore or backup load makes the object again with a new id while the config names the old one, and a deleted log channel was already dropped from `logging` (`forget_log_channel`), so logs, catch, tickets and the quarantine role stay broken.
*Avoid:* every restore passes its old-to-new id map to `relink::relink` (`backup::recreate`, `backup::restore`). It swaps the id everywhere in the config and in `permit_roles` as one config version, and puts back the log routes of the version just before the deletion (the version before the bot's `forget_log_channel` version, never an older one, so a route staff removed on purpose does not come back; a slot that version had empty stays empty). The lookup is per deleted channel (`forget_log_channel` writes one version per channel). `relink` takes the image and looks up only ids that were channels in it (`relink::channels`); the `permit_roles` swap covers every id.

### A walk only logged an outage, and the work was lost

The permit sync, the sweep of dangerous roles and the Staff role walk wrote a warning for each failed role call and went on. After an outage the job was done, and the members it had missed stayed as they were. The quarantine of a new member and the logs were lost in the same way.
*Avoid:* a walk goes on after an outage (`http_err::passing`), and fails at the end of the page, so the next try reads the page again. A long wait of Discord ends it at once. Counts are kept without the members that are left, and a log is written only when the work is done. Work outside a job queues one. A log goes through `events::send_log`, which keeps it in `late_logs.rs`. A log that is the last step of a job goes through `send_job_log`: memory does not outlive a restart, and the job does.
*Check:* the tests in `crates/bot/src/outage_tests.rs`, `a_failed_log_does_not_load_a_backup_again`.

### Not every member lookup error means "not a member".

All `guild_member` errors (5xx, timeouts) were read as "left the server". Staff then lost their permit level for that event, so automod or anti-nuke could act on them.
*Avoid:* use `http_err::member`. Only a 404 means not a member. Other errors propagate.

### One missing permission stopped every punishment in a server.

The refused-calls guard was per server, so a raid without Ban Members also stopped kicks and timeouts, and the join lock let joiners in. *Avoid:* `discord_health` counts and blocks per server and per punishment (its permission bit).

A member's reaction stays on a message after they leave. `rr_picks` was deleted at the leave, so after a rejoin the catch-up read the old reaction as a new one and gave the role back. *Avoid:* keep the record of a reaction for as long as the reaction can stand; do not tie it to the membership. The record then has to go everywhere the reaction goes: a deleted message or channel, a role taken off the menu. *Check:* `a_rejoin_gets_no_role_back_from_an_old_reaction`, `a_pick_goes_with_its_reaction`.

### Swallowed errors hide missing permissions.

`.await.ok` dropped real failures, so a punishment Discord refused left no trace.
*Avoid:* use `http_err::best_effort`. It stays quiet only for 404 and closed DMs (50007) and logs everything else. Failed automod actions go to the log with `action_failed`.

### The text of an error was searched for 404.

Deleting a custom message took an error as "already gone" when its text held "404". The text holds the URL, so a 403 for a channel or message id with 404 in it counted as deleted. *Avoid:* ask the status (`discord::not_found`). Test: `a_refused_copy_delete_counts_as_left`.
