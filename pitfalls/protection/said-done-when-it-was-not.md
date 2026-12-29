# A log, case or reply said "done" when a step was refused or never ran

When: You write a log, a case, a reply, a count or a row about what an action did.
Do: Take the text from the result of the call. Count only the steps that succeeded, keep the first reason of a failure, and treat a skip as left over. An unread result says "not known".
Why: The text was built from the plan and not from the result.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: CI and release, joins and verification, panic mode and lockdown, restore and undo.

## Cases

### A deleted reaction roles post said ok while the message stayed

A refused delete in Discord was only a warning in the log. The row was gone, so nothing could remove the message later.
*Avoid:* the answer says that the message stays and must be deleted by hand. Test: `a_failed_edit_of_the_post_still_cleans_up_the_emoji`.

### A DM told of a ban that Brim could not do.

The Join Gate sent its DM before it looked at Brim's permission, so each joiner was told of a ban and stayed. *Avoid:* a DM before a punishment asks `refusing` and `permitted` first. Test: `the_join_gate_tells_no_punishment_it_cannot_do`.

### A heat purge dropped the messages that it did not delete.

After the purge of the channel, Auto Mod dropped every tracked message of that channel from its list. The purge reads the last 100 only and can fail, so spam stayed, and what the purge deleted was not counted. *Avoid:* `reply::purge_user` returns the deleted ids; only those leave the list, and their number is counted. Test: `a_heat_purge_deletes_and_counts_every_tracked_message`.

### A log named members and messages that nothing happened to

`voice remove` logged everyone that was picked, also those it skipped, and logged nothing when the list was full after the first. A giveaway whose first post failed was logged as deleted when the later post worked.

*Avoid:* the reply, the log and the disconnect use one list of what was done, and a full list ends the loop, not the function. The job says why it posts (`lost`).

*Check:* `a_removal_logs_and_disconnects_exactly_the_removed_members`, `only_a_deleted_message_is_logged_as_deleted`.

### A nuke case counted failed undo steps as undone.

`revert_actor` returned every planned step as `done`, also those Discord refused, and `report` stored it in `nuke_incidents.data.reverted`, so the MCP `nuke_incidents` view and the case showed more undone than real.
*Avoid:* a result list holds only steps that succeeded; `revert_actor` drops failed ones from `done` (test: `a_failed_revert_step_stays_for_the_next_run`). The dashboard revert counts `done` only after a step succeeds.

### A raid outcome was assumed, not checked.

`joingate::on_join` skipped the Join Gate and verification once the raid's action *would* remove the joiner, so a raid ban that Discord refused left the joiner in with no quarantine, and a raid set to Kick cancelled a Join Gate Ban, so the raider could rejoin at once. *Avoid:* decide on what a punishment did, not what it was meant to do: `punish_or_retry` returns whether the member was removed, and the gate still bans after a raid kick.

### A refused verification grant still counted as granted.

The grant job marked the server granted after Discord refused some role adds. The sweep then started the time limit of members who should have been let in, and `on_fail` could kick them. *Avoid:* the server counts as granted only when every add went through; a refusal is kept in the job (`failed`) and a new run starts in an hour.

### A release with no case

`verify` with no verification role to give ended a quarantine and returned before the case and the mod log, so nothing showed who ended it.
*Avoid:* after a step that changed the member, no early return skips the case. The kind names the step that ran.
*Check:* `verify_of_a_listed_member_keeps_the_list_off_them` (crates/bot/src/modcmds_tests.rs).

### A repair counted as the cure

Another bot deleted the Verify button again and again. Each new post ended the note "nobody can verify", so staff got the same message every ten minutes, and each post started the time limits of all members again. Verification that was turned off left the note standing.

*Avoid:* a repair is not proof. While the note stands, posting the button changes nothing; a later look that still finds it ends the note and starts the time limits once (`no_way_in`, `panel::made_lately`). Every way out of the state clears it, "turned off" too.

*Check:* `a_deleted_button_removes_nobody_and_comes_back`.

### A restore said "Restored" when Discord refused steps.

`backup::execute` only traced each refused step (and the role order call). *Avoid:* every step goes through `Summary::count`, which counts the failure and keeps the first reason; the load reply and the panic report show "N steps failed, first: <reason>". Webhook deletes and both position calls use it too.

### A revoked invite link was marked gone when its delete failed.

The delete of a banned member's link only logged its failure, and the row was then marked deleted. The link still worked and no later run tried it again. *Avoid:* mark a thing gone only after Discord deleted it or answered 404. Test: `a_link_whose_delete_failed_stays_listed`.

### A rollback reported success without checking the old version.

After a failed update the updater restarted the old images and wrote "running again" without a health check, so an old binary crash-looping on a newer migration was reported as fine. *Avoid:* the rollback recreates the containers (`--force-recreate`, so the restart count starts at 0), waits on the same `settled` check as the update and reports `failed` when the old version does not start. `tests/e2e/updater.sh` covers it with a marker file standing in for the migration. The old version must also run on the newer schema and config: `db::connect` sets `set_ignore_missing(true)` (so migrations must stay additive: never drop or rename what an older binary reads), and a key or enum value an older binary does not know drops only that entry (`brim_logging::lenient::{map, list}` on anti-nuke `limits`, logging `routes`/`events`/custom `events`, Raider List `categories`, Discord AutoMod `bot_actions`), never the whole section (anti-nuke off). A section that still fails falls back to defaults and DMs the owner once a day (`reply::fallback_alert`). A DM alone was missed with DMs closed, while the dashboard kept showing the section on: the alert also posts to the config-changes (or fallback) log channel, read from the raw config since `logging` may be the failed section, only when @everyone cannot read that channel (`events::public_with`, the log path's check without a config read); it posts nothing when `lockdown` (the main roles that check needs) is itself unreadable, and only to a channel of that server. The dashboard names such sections (`api::unread_sections`) in a red Overview row, a banner on the page and an off Quick Systems switch. *Avoid:* every enum-keyed map or enum list in a config section uses the lenient readers; a single enum field still fails its section, which is then announced. Writes still refuse such an entry (`sections::unreadable_entry` in the dashboard's `validate` and the bot's `check_section`), so only data a newer version wrote is ever skipped. That check first looked at the whole section, and the UI sends the stored section back, so after a downgrade every save of a section holding a newer entry was refused; it also checked only keys, so a bad value under a known key (`limits.Ban.enabled = "no"`, a route that is no id) was saved and then silently dropped; and `lenient::map` over the AutoMod `actions` dropped a whole rule for one unknown action. *Avoid:* `unreadable_entry(section, new, stored)` checks keys and values, and refuses only an entry that is not stored as it is (the rule `limits::check` uses with `old`); list items count as stored when the stored list holds them. A map of lists uses `lenient::map_of_lists`, which drops one item, not the entry.

### A staff unlock of one lock was counted as ended by its timer.

The unlock job worked out whether staff asked, and then took the cause of the count from another value: whether the job named a lock. *Avoid:* use the one value for the call and for its record. Test: `an_unlock_of_one_lock_by_staff_counts_as_staff`.

### A text said what Brim had not done

Three texts came from the plan and not from the facts. "Panic Mode Triggered" said that Brim locks the server also with that switch off. The Lockdown page said that invites are paused after Discord had ended the pause (24 hours). A lock that hides the server said nothing about a channel that stayed visible, because a lock of its own holds it.

*Avoid:* a text about a switch asks the switch (`triggered_log(locks)`), a text about Discord's state reads that state (`invites_paused` in crates/dashboard/src/lockdown.rs), and a step that a lock leaves out is named in the log (`Plan::visible`).

*Check:* the tests `every_panic_log_reads_as_before` (crates/bot/src/d4_texts_tests.rs), `a_lock_shows_the_invite_pause_only_while_it_lasts` (crates/dashboard/src/lockdown.rs) and `a_lock_names_the_channels_it_leaves_visible` (crates/bot/src/lockdown/exact_tests.rs).

### A thread that stayed was logged as deleted.

The thread delete was best effort and the title said "Thread deleted" whatever Discord answered. *Avoid:* take the title from the result. Test: `a_failed_thread_delete_is_not_logged_as_done`.

### A web pass in a real quarantine promised roles that never came.

The verification page answered "VERIFIED" to a member whom staff, Anti-Nuke or the Raider List held. The job then failed in `self_grant` on every try, sent the alt log each time and told staff to verify the member. *Avoid:* `web_grant` gives no role and goes on to the alt row and action, and the page's `answer` reads `quarantines` and says what the Verify button says (`verify_pass::QUARANTINED`). Tests: `a_web_pass_in_quarantine_ends_with_no_role_and_the_alt_action`, `a_member_on_hold_reads_it_on_their_page`.

### Anti-nuke logs said "undone" or gave a wrong reason.

The vanity guard only warned on a failed PATCH (and undid nothing when there was no earlier code), `hold_overwrite` only warned on a failed undo and then logged "undone where it can be", and every failed nuke quarantine said "check that the bot's role is on top", also when the nuker had left or only the `action_log` row failed (which also made `contain_bot` kick a quarantined bot). *Avoid:* a failed undo goes into `undo` or its own failure log, and no "undone" log follows it. `Applied::Failed` carries the reason (left the server, missing permissions, see logs). `record_quarantine` is best effort once the role change worked. The hold's `unsure` branch uses `undo_role_change` (retry and log), not `?`.

### closeall counted a ticket whose channel stayed

`tickets::staff::close` answered Ok also when it left the ticket open, and `closeall` counted each Ok. *Avoid:* a function that can end without its effect says so in its return value. *Test:* `closeall_does_not_count_a_channel_that_stays`.

### One refused member held back the grant for all

The grant of the verification role to the members already here counted as done only when Discord took every single call. One member it refused made the whole pass wait an hour, and nothing told how far it was, so a setup could not know when channels may be hidden. The time limits of everyone else waited with it, and each look read the whole member list again, every 10 minutes. A role that Brim's own rule refuses was worse: it was noted as given to everyone, so no later look gave it.
*Avoid:* the pass notes members looked at, members refused, members a raid caught and the roles a whole pass went through everyone with (`brim_core::verify_pass`, migrations 4338 and 4343). Who waits for the grant asks `verify_pass::read` and never the job or `granted`. A refused member is tried again alone (job `verify_give`). Only a role that every page gave is noted as given.
*Check:* `the_grant_tells_how_far_it_is` (a refused member, a member who left, a role above Brim's), `one_refused_member_holds_nobody_back`.

### The updater swap said that the old updater runs when it did not.

`up` ended in `| tail`, so its status was that of `tail`. *Avoid:* keep the status of `docker compose` and cut its output after. `tests/e2e/updater.sh` reads the line of a swap that worked; a failed start has no test.
