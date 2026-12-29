# An undo hit a newer change, or outlived what it undoes

When: You undo a ban, timeout, role, name or permission later than the action.
Do: Read the live value and undo only if it is still the one that the action left. Every new ban, unban or timeout drops the older pending job. Undo newest first, with a stable order.
Why: The undo trusted the moment at which it was planned.
Check: `tools/role-take-check.mjs` fails when a role is taken for good and the saved copy keeps it. The rest has no check, because each test covers one case.
Seen: restore and undo.

## Cases

### A late rerun put back a name from a rename in between.

O → X → Y → Z: the first run read two renames and restored O, then the row of Y → Z reached the rerun and set Y, the attacker's name. Compare-and-set on `from` alone was not enough: when the first run read before the last row was logged (live already Z), it skipped both rows and the rerun still set Y. Root cause: a "set to value" inverse applied per row, while each run sees a different subset and the right target is the oldest row of the incident. *Avoid:* the bot revert (`revert_actor`, `/revert`, the guard job) replaces all name and icon ops with one op each holding the value of the actor's oldest row since `since`, reverted or not (`settle_guild`), applies it only when the live value differs, and marks the newer rows reverted. The dashboard keeps compare-and-set on `from` (`still_set`, after a GET of the guild): staff pick rows already logged and it reverts them newest first; a row whose change is no longer live is listed under Skipped and left unreverted, so selecting the rest later still walks back to the original. Rows without `from` (written before) apply as before.

### A late undo set back a newer change.

`guard_perms` restored the entry's old permissions on a role or channel overwrite without looking at the current value, so a replayed or slow entry could undo a later, correct change. *Avoid:* before the undo it reads the role (`http.roles`) or the overwrite (the channel) live; when the current value is no longer the entry's new value it skips the undo and logs that. Anti-nuke on or off. `guard_lock` sets back to the lock's snapshot, which is meant to win, so it has no such check.

### A lift button of an old case lifted a later punishment

The case page's "Unban" and "Release" sent only the member, so the button of an old, still open case lifted a later ban or quarantine. The mod log button of the same case refused. *Avoid:* a button that belongs to a case sends the case number, and the server asks `cases::not_current` before it lifts. *Check:* `a_case_that_no_longer_holds_the_member_lifts_nothing`.

### A lift in the Discord app left the job of the older punishment

Only Brim's own unban and untimeout dropped the waiting `unban` or `timeout_renew` job. Staff who did it in the Discord app got the timeout back at the next renewal, and a later ban by hand was lifted by the old job.

*Avoid:* `modstats::drop_older_jobs` drops them from the audit entry, and only jobs that were queued before that entry. The gateway event is no good for this: a softban sends it too.

*Check:* `a_lift_in_discord_drops_the_older_job`.

### A nuker's ban and unban made the revert ban the member.

The unban row's undo (ban again) ran first, then the ban row's undo was skipped as "a later unban exists". *Avoid:* `cases::reban_current` skips the re-ban when the same actor banned the member first or a later ban change exists, and `reban_ok` never bans an immune member.

### A nuker's unbans, timeouts and renames stayed after a revert.

The undo rows covered creates and bans only. *Avoid:* each counted action that can come back saves its undo (`Ban` again, `EndTimeout`, `Rename`). An undo that a later change would overwrite checks the live value first (the timeout end, the name the nuker set), as the server name does.

### A revert applied same-second actions in any order.

`revert_actor` read rows without `ORDER BY`, and `plan_revert` sorts by whole seconds, so two server renames in one second could be put back in the wrong order, leaving the attacker's first name. Root cause: a sort key coarser than the order of events, tie left to Postgres. Only name and icon reverts depend on order.
*Avoid:* read rows `ORDER BY id DESC` and keep the sort stable, so ties stay newest first. (The dashboard revert already orders by `created_at desc, id desc`.)

### A revert marked a skipped row as undone.

`run_inverse` returned `Ok` also when it skipped a row because the value changed since (a later rename, timeout or server name), so the Revert Center marked it reverted and staff could not pick it again. *Avoid:* `apply_inverse` returns false for a skip; the caller counts it as left for staff and does not mark the row.

### A revert of an old unban lifted a newer ban.

`revert_actor` and the Revert Center undid every Unban row of an actor, also one whose case was no longer the current case for the member. The member was let back in after a later, correct ban. *Avoid:* an unban is undone only through `cases::lift_current`, which checks that the case is still the current one.

### A role that had ended came back with a release or a rejoin

The end of a temporary giveaway role took it from the member. A quarantined member and one who left do not hold it then, so the call did nothing, and the saved roles gave it back later with no end.

The removal of a left-over reaction role, of the Staff role that was turned off and of the role of Edit in Discord had the same gap.
*Avoid:* what takes a role for good calls `antinuke::forget_saved_role`, which takes it out of `quarantines.saved_roles` and `member_roles.roles`.

*Check:* `a_role_that_ended_is_not_saved_for_later`.

### An undo kept less than it undid.

An accepted appeal stored `{"op":"ban"}` and the visible timeout end, so a revert gave a temp ban back as permanent and a 90-day timeout as at most 28 days (the dashboard's PATCH past 28 days was refused). Root cause: the real end lived only in the job about to be dropped (`unban`, `timeout_renew`). *Avoid:* read the end from that job before dropping it and store it in the inverse (`Inverse::Ban.until`, `Inverse::Timeout.until` from `until_secs`); a revert queues the matching job again (bot `antinuke::run_inverse`, dashboard `ops::run_inverse`, 28-day chunk plus renewal) and skips a punishment that would have ended by now. A revert deletes the job it queued when the Discord call fails (both `run_inverse`; else a failed ban leaves the `unban` to lift a later permanent ban). The appeal's status, the action-log row with the end and the job drop are one transaction (else a crash between made the retry record a permanent ban as the undo, or answer "already handled" with no verdict DM and the log buttons left on), together with the Raider List allow of an accepted ban appeal (`raiders::allow` on the transaction; it once ran after the commit and was skipped on a resume). A retry by the same staff member that finds the appeal already accepted only sends the missed verdict DM (`appeals.verdict_sent_at`, migration 3922) and closes the log.

### An undo outlived what it undoes.

Jobs queued to end something (a temp ban's `unban`, a long timeout's `timeout_renew`, a timed lock's `unlock`, panic's `panic_end` unlock) were not removed when it ended another way, so they hit what came later: a permanent ban after a temp ban was lifted by the old job, an untimeout or accepted appeal was timed out again by the renewal, a manual unlock and new lock was lifted by the first lock's timer, and panic's end lifted a role lock it did not make (its `lock` had returned false). Root cause: "queue the undo first" without the other half, "drop the undo when the thing is gone or replaced".
*Avoid:* every ban, unban, lift and new timeout drops the user's older pending job (`jobs::cancel_user`, `scheduler::forget_jobs` in the bot; the dashboard's appeal accept and revert call `cancel_user` in their own transaction), keeping only the job it just queued (`keep`). A lifted lock drops its own timer and clears panic's claim on the role lock (`lockdown::forget_timers`); `panic_end` carries `locked` (set by `panic::own_lock` only when panic's own lock call saved a snapshot, `lockdown::lock_marked`) and unlocks only then. Ban Sync does not skip a member who only has a local temp ban that ends before the copy would. The renewal is dropped only after the new timeout's PATCH worked (inside `timeout_until`, keeping its own job), so a failed new timeout keeps the old chain; a ban drops renewals too. A renewal that finds the member gone (10007) retries hourly until the timeout's end, since Discord keeps the timeout for a rejoin. Nuke reverts re-ban (`Inverse::Ban`) on purpose without dropping anything (it restores the earlier state).
