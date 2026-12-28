# A log, a DM or one failed step skipped the protection after it

When: You put a log, DM, record, early return or `?` before or between steps that protect.
Do: Do the protective steps first. Each step keeps its own error and lets the next one run. Return the error last.
Why: Independent steps stood in one chain, so the least important one could stop the rest.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Anti-Nuke guards, Auto Mod filters, Auto Mod links, jobs, joins and verification, panic mode and lockdown, restore and undo.

## Cases

### A failed case insert dropped the nuke report, and a nuker the bot could not contain got a case per action.

`report` used `?` on `open_case` and `record_nuke` before the log and the owner DM. The live path had no `reported` check, so each run against an uncontainable nuker opened a case and a full report. *Avoid:* the case and the record are best effort (the log says what was not saved); a live run reports only when the last report in the hour did not leave the actor free (`reported_free`), so a released nuker who nukes again is reported again.

### A failed command reply or lookup skipped automod.

The ticket relay and command steps before `automod::on_message` used `?`, so a 403 on the reply or a DB error in `commands::ignored` left `t!ban x <scam link>` unchecked. *Avoid:* the command block runs in its own `async` block whose error is only logged; automod always runs after it.

### A failed log must not stop protection.

(#100, #133)
The timeout DM went out before the timeout worked, and a failed anti-nuke report stopped panic mode.
*Avoid:* fixed order Contain → Revert → Report → Panic. Logs and DMs are side effects; their failure never skips the next protective step.
Same mistake found in Join Raid (a failed raid log or report job skipped the lockdown and every punishment, and one raider who had left stopped the punish loop), in automod (the mention-lock log and lock came before the strike, the timeout log before the strike-cap lock) and in `warn_actions`. A loop that punishes several members logs a failure and goes on with the next.
`voice_nuke::apply` broke it with `?`: the audit deltas were already stored as seen, so one actor's failed whitelist read or count dropped every later actor's delta for good. Root cause: `?` inside a loop whose input was already marked done. It logs per actor and goes on.
Join Gate: a refused gate punishment (403 on kick) ended `on_join`, so the join raid check never ran for that joiner. Gate punishments log and go on.
`panic::note`: a failed heat panic log returned `Err` after heat panic was on, and automod (`automod.rs` twice), `activity::heat_up` and anti-nuke's heat path passed it on with `?`, so the strike, timeout or `on_actions` count that tripped it never ran. The panic report and lockdown logs in `panic::start` did the same and ended the nuke run that called it. Those logs only warn, and every heat caller goes through `panic::note_heat`, which logs a failure and returns. Also `catch::on_message` (a failed log handed a caught message on to automod as uncaught) and `verify::deadline` (a failed log failed the job, which would punish again); both warn. `native_action`'s Report log was left: its caller already logs per action and goes on.

### A failed panic end log retried the end, and start dropped a dashboard end.

`panic::end` returned the end log's result, so a refused log made the job retry and write the saved category overwrites again. `end_payload` replaced the whole payload (losing `ended_by`) and pushed `run_at` 60 s ahead, delaying a dashboard end during start. The backup step read the config with `?` after the locks were taken. *Avoid:* the end log is best effort. `end_payload` keeps `ended_by` and leaves `run_at` alone when set (`ends_later` handles the early end). A failed config read in the backup step reports `Backup::Failed` and goes on.

### A failed side step skipped the protection after it.

`guard_perms` undid the change with `?` before quarantining, so when the undo failed (role above the bot, a 403) the actor was not quarantined; the hold did the same. The nuke report sent its log with `?` before the owner DM, so a nuker who hid the log channel from the bot also kept the owner from hearing of the nuke.
*Avoid:* an undo, a log or any other side step logs its error and lets the protection (contain, alert) run. Same pattern in `panic.rs` `start` and the other `?` under D13: fixed by g2a (see the `panic::note` D13 note above).

### A failed step returned before the next protective one.

A failed strike timeout returned before the strike-cap lockdown, and a failed case did the same. Native rule actions and reaction or thread heat timeouts failed with only a trace line. *Avoid:* as in "A failed log must not stop protection": keep the error, run the remaining protective steps, return it last, and report a failed action with `action_failed`. Every path that records a strike runs `automod::strike_cap_lock` (messages, reactions, threads, and a warn threshold's timeout). `filter_action` stops after a failed ban, but nothing protective follows there.

### A failed step returned early with `?`.

`keep_top` and the webhook checks stopped the rest of the handler on one error. *Avoid:* log the error and go on.

### A join lock's failed kick let the joiner stay, and skipped the re-quarantine.

The join lock ran before `requarantine_rejoin` with plain `punish` and returned its error, so a 5xx left a quarantined nuker in with no role and no retry. *Avoid:* `on_join` re-quarantines first, then the join lock uses `punish_or_retry`. A security step that comes first in a handler must not return early before a step that contains.

### A raid's log, owner DM and lockdown came before its punishments, and punishments ran one at a time.

`join_raid` awaited the trigger log, `alert_owner` (up to 3 s) and `lockdown::lock` (one Discord call per role or channel) before punishing the first wave, and each punishment awaited its DM. The mention spam lock did the same in automod. *Avoid:* punish first: the raid spawns the log, DM and lock task (not awaited) and punishes the flagged list at once (`join_all`); the lock must not wait for the whole first wave either. The mention spam lock runs in `automod::check` after the punishment, as auto slowmode does. An earlier flagged joiner's level is read from the roles of their join (`RaidDetector::set_roles`, a DB read), not by a member fetch per flagged joiner (they queue before the bans). A member update forgets those roles, so that member is fetched again; a TA or EO added by id is still seen, because the level is resolved again.

### A Raider List hit was invisible to Join Raid.

`joingate::on_join` returned right after the list acted, so listed raiders never counted and a raid of partly listed accounts did not trigger.
*Avoid:* an early return on a protection path must not skip the counters of the next check. The hit counts (`RaidDetector::note(.., listed)`) and the raid skips whoever the list already punished.

### A saved reaction roles change got no History line

Save and the take-off Fix committed the change, then `?` on the edit of the post returned before the History line.
*Avoid:* write the line when the change is stored, then return the error of the later step. Test: `a_failed_edit_of_the_post_still_cleans_up_the_emoji`.

### An early return in front of an unrelated protection.

Heat panic's raider hold sat after "automod off", so with automod off raiders posted freely. The catch channel's test mode returned "handled", so automod skipped every message there. A restore job with no `joined_at` and a `?` on the member lookup gave main roles to a rejoined unverified member, and retried for a member who left. *Avoid:* before an early return, check that everything below it belongs to the switch or case it tests. A delayed role add carries its membership and treats 404 as done (`http_err::member`), and skips a member whose roles are held for verification (`sticky::pending`). A job that gives roles back to a quarantined member adds them to the quarantine's `saved_roles` instead of dropping them, so the release returns them.

### Every event posted its logs before raid detection, anti-nuke and automod ran.

`events::run` awaited each log post, which waits on the log channel's rate limit (about 5 per 5 s), so the 300th joiner's detection ran minutes late; `Logger::handle` also returns the due held logs of every server, so one server's delete flood slowed all others. A failed config read there (`?`) ended the whole event. *Avoid:* the event path never awaits a log post: `events::run` sends logs in a spawned task with the event's span and an `InFlight` drop guard (a panic must not keep shutdown waiting); a failed config read skips only the logs. One task per event, not one sender for all servers.

### One failed step stopped the rest of ChannelDelete.

`tickets::on_channel_delete(..).await?` returned before the log channel and verification channel remakes. *Avoid:* in a handler with several independent steps, each step logs its error and the next one runs.

### One refused channel stopped hiding the rest from a quarantined member.

`hide_channels` used `?` on each channel's deny, so a 404 (a channel deleted in the nuke) or a 403 left every later channel open. *Avoid:* the loop logs each failure and goes on, returns an error naming the failed channels at the end, and `hide_channels_best_effort` posts it to the Anti Nuke log. Containment first: when `deny_member` cannot save the member's own overwrite, the deny still goes on, and the log names that overwrite's allow and deny bits, since it will not come back on release.

### The first-start rule approval ran at the first hit and stopped on a log failure.

`first_start` ran from the first native hit, so a rule changed between deploy and that hit was approved in its changed state, and a failed approval log (`?`) skipped the guild's done marker, so the next fetch approved again. *Avoid:* `native::on_guild_create` runs the fetch and the one-time approval while the marker row is missing; a hit only fills the cache. Log failures are warnings, never `?` before a marker or a state write (as in `drop_bots`). A guild that adds the bot later, or returns after the purge deleted its marker, gets its rules approved once at that GuildCreate (test `a_guild_back_after_the_purge_gets_its_rules_approved_once`).

### The voice raid's log and owner DM came before its disconnects.

The join that started a voice raid waited for the log post and the owner DM before it disconnected anybody, and the members were then handled one at a time. *Avoid:* as for a join raid: the log and the alert run in their own task, and the punishments run at once (`join_all`). *Check:* `a_voice_raid_disconnects_before_its_log_is_posted` (lifecycle_tests.rs).
