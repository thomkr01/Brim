# Permissions changed by a lock were read or saved as the real ones

When: You read, judge, save or write role permissions or overwrites while a lock or panic mode can be on.
Do: Read them through `lockdown::unlocked_info` or the lock's snapshot. A write that depends on a lock holds `lockdown::exclusive` and reads the locks again. Write nothing that gives back what a lock takes. Make no backup while `recovery::no_backup_now` is true.
Why: A lock changes the live state, and the code did not ask if a lock was on.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup, dashboard server, joins and verification, panic mode and lockdown, restore and undo.

## Cases

### "Delete server data" deleted what a lock, panic mode or quarantine gives back.

`purge_guild` empties `lock_snapshots`, `quarantines.saved_roles`, the `panic_end` and revert jobs, and `guild_owners`, while the bot stays in the server. *Avoid:* `api::purge` refuses while any `lock_snapshots` row exists (also one that is unlocking), while `recovery::no_backup_now` is true, or while a staff or automatic quarantine (not `on_join`) exists. It writes the checked owner back into `guild_owners`, so the next transfer still runs the D47 reset.

The delete also took the jobs that end a temp ban, a long timeout or a giveaway role, and the record of the AutoMod rule that Brim wrote. *Avoid:* the dashboard calls `db::purge_guild_in_use`, which keeps the jobs of `job_words::KEPT_ON_PURGE` and queues the job that turns the rule off. The delete waits while Edit in Discord is on. *Check:* `purge_waits_for_a_quarantine_and_keeps_the_owner_row`.

### A backup kept the slowmode of a flood

A backup during an automatic slowmode saved that value. A restore set it with no job to end it.

*Avoid:* every backup passes `push::live::own_slowmode`, which puts back the value from before the flood.

*Check:* `a_backup_saves_the_slowmode_from_before_the_flood`.

### A channel locked during the setup was written over

Setup looked for locked channels only before its first change. Its wait for the members can take hours. A channel that staff locked in that time was written over, and the unlock then put the old, open access back.

*Avoid:* a check at the start does not hold after a wait. Each write of channel permissions asks `channel_access::locked` right before it, leaves a locked channel alone and names it in the result.

*Check:* the tests `a_channel_locked_during_the_wait_is_left_alone` and `no_fix_writes_to_a_locked_channel` (crates/dashboard/src/auto_setup/runs.rs).

### A judgement on role permissions read the live roles during a role lock.

A role lock strips permissions from roles, so a saved Administrator role looked harmless and `t!verify` could free it. *Avoid:* judge a role by its unlocked permissions (`lockdown::unlocked_role_perms`, the oldest lock snapshot wins over the live role). The rejoin grace for an autorole bot covers any number of bot changes in its 60 s, but only roles with no dangerous permission and no permit, read live (a failed lookup or a role Discord does not list counts as not plain; the cached guild info missed a role created a moment before); anything else quarantines the bot as before. A single-use grace brought back the false positive for a second autorole or level bot.

### A layout export kept the denies of a lock and the slowmode of a flood

The export read the live server raw, so a file taken during a lock or an automatic slowmode made both permanent at a later load. The backup had the right step already. *Avoid:* everything that saves the live server for a later write runs `push::live::backup_image` and refuses on `false`. Test `layout_file::tests::an_export_has_no_lock_and_no_automatic_slowmode`.

### A lock could run for years.

No upper bound on lock duration (`999999d`). *Avoid:* `lock_marked` caps the duration at 30 days (`MAX_LOCK_SECS`).

### A lock on one channel was not seen

`protect::why` and `protecting::now_or_doubt` leave out a lock on one channel. A Channel Setup push and the owner of a temporary channel wrote over it, and the unlock then put the old permissions over theirs.

*Avoid:* code that writes the overwrites of a channel also asks `protect::channel_locked`. The push asks `push::run::locked` before each step, and a temporary channel is written again after the unlock.

*Check:* `a_push_does_not_write_over_the_lock_of_one_channel`, `a_staff_lock_on_the_channel_stays_until_the_unlock`.

### A lock set-back used the audit entry's old value.

`guard_lock` set a locked role or overwrite back to the entry's `old` value. Two quick edits (L -> L+Send -> L+Send+Embed) set the second back to L+Send, so members could write during a lock. *Avoid:* `lock_target` takes the target from the lock snapshots only, with no live read: a role gets its saved value minus every holding lock's `takes`; an overwrite gets what `lockdown::exec` wrote (`prior` allow minus SILENCE, `prior` deny plus SILENCE). The role remap after a restore already strips `takes`. On purpose: under an All lock a non-main staff role is set back without SILENCE too, as the restore path does. A set-back never adds a `DANGEROUS` bit the entry's old value lacked (`& !(DANGEROUS & !old)`): a channel-only lock takes none, and its saved value can hold Administrator that staff removed since. The same holds for an overwrite's allow, against the entry's old allow (empty when the entry has none).

### A lock took a permission that Brim could not give back

Discord lets a bot give a role only the permissions the bot has. On a server where Brim had Send Messages only through @everyone, the lock took it from @everyone and so from Brim, and Discord refused the unlock. The snapshot was dropped after that one try, so members stayed locked.

*Avoid:* before a step takes something that a later step must give back, look if Brim has it then. `lockdown::own` is what Brim has itself while the lock is on; the lock takes nothing else from any role, nor denies it in any channel (`Plan::kept`, told in the log). The rule was first only for @everyone and the roles Brim wears, and a members' role lost Send Messages in Threads for good. An undo that Discord refused keeps what is left in its record (`left_of`) and is tried again a limited number of times.

*Check:* `a_lock_leaves_what_brim_could_not_give_back`, `a_lock_says_what_it_had_to_leave`, `a_refused_unlock_is_tried_again`. The mock Discord of the bot tests refuses such a call too.

### A resumed lock ran steps its snapshot could not undo.

`resume` read the channels again, so a channel made after the crash (or #server-locked when @everyone is the main role) was hidden with no saved overwrite to give back. *Avoid:* a resumed lock runs only the channel steps whose (channel, role) is in its saved `channel_denies`.

### A role edit during a lock gave Send Messages back.

The Roles tab may set Send Messages; during a lock or panic mode that is the lock's, and Brim's own audit entries are not put back. *Avoid:* any editor that writes Send (channel overwrites or role permissions) reads `Ctx.locked` first (`roles::editable`).

### A rule that clears permission bits removed a lock's denies.

The Advanced switches of Channel Setup (`Item.limits`) first cleared every switch bit on @everyone and then denied the ones that were off. A channel lock also denies some of those bits (Add Reactions, threads, Speak), so a switch turned back on during a lock opened them again. The switch state was also read from @everyone's denies, so the lock's bits and a read-only channel's thread denies showed as switches that were off. *Avoid:* a rule clears only the bits it owns. While `Ctx::locked` it only adds, a read-only channel keeps its thread denies, and the switch state leaves those bits out. Set the switches before the grid, so that a role's own cell wins.

### A set-back ran at the same time as an unlock

Anti-nuke read the active locks, asked who made the change, and then wrote the locked value. An unlock in between had opened the channel already, so the set-back closed it with no lock left to open it. In the same way `lock_new_channels` marked a lock that was cut off as done, and the rest of the server stayed open.

*Avoid:* a write that depends on a lock holds `lockdown::exclusive` and reads the locks again under it. Only the run that did all steps of a lock marks it done: a part of the steps uses `run_ops`, not `apply`.

*Check:* `a_set_back_never_closes_what_an_unlock_opened`, `new_channels_do_not_finish_a_cut_lock`.

### A settings save during a blind lock opened the public ticket channel

The save put the usual overwrites back over the denies of the lock. *Avoid:* a writer of overwrites on a channel that exists asks `protecting::now` first and queues the work again. *Test:* `the_public_channel_gets_its_button_back_and_keeps_a_locks_denies`.

### An unlock lifted invite and DM pauses the lock did not set.

The unlock sent `pause_invites(None)`, which clears both pauses, so the owner's own 24 h pause (or one a Discord AutoMod rule set) ended with a 10-minute lock. *Avoid:* before a lock pauses invites, `plan_now` reads the guild's `incidents_data` into the snapshot's `prior_pauses`, and the unlock puts back each end still ahead (`set_pauses`). A failed read, or one slower than 2 s, does not stop the lock; that unlock lifts both, as before.

### Dashboard fixes and Channel Setup pushes saved a locked state as the newest backup.

The security-score fixes (`ops::backup`) and the Channel Setup push inserted a backup with no state check, while `backup::save`, backup create and delete refuse during a lock or panic mode. The newest backup is anti-nuke's restore source, so a later restore put the locked layout back. *Avoid:* these backups are skipped while `recovery::no_backup_now` is true (a lock, panic mode, or a nuke revert's guard job), and the log says "no backup" (`recovery::backup_named`).

### During a Role lock the stripped permissions were read as the real ones.

A Role lock saves each role's permissions and strips them, so sticky roles, verification, `strict_member_roles` and "enforce permits" saw a stripped Admin role as harmless; when the lock ended the member held Administrator.
*Avoid:* a check that judges a role dangerous reads `lockdown::unlocked_info` (live permissions OR the active locks' saved ones): `sticky` (3 places), `verify::grant`, `antinuke::guard_perms`, `enforce_permits`, `events::public`. Active locks are kept in memory (`lockdown::active_locks`, also read by `guard_lock`), forgotten on every lock write in `lockdown.rs`: these checks run per join and per audit entry. `info` shows live permissions on purpose; `setup` checks the bot's own role (never locked).

### Staff could take a lock apart one channel at a time.

During an active lock, deleting a locked overwrite, removing its deny or giving a stripped role its permissions back went unwatched (overwrite changes are not a watched action, a role's permission change counted only as a rename), and nothing reapplied the lock. *Avoid:* `antinuke::guard_lock` checks every role update and overwrite update or delete against the active locks' snapshots (`role_perms`, `channel_denies`, `prior`): the change is set back from the audit entry, logged, and counted on the Channel Updates or Role Updates card (when on). An Owner, Extra Owner or Trusted Admin is only logged. Every check in `on_audit` runs whatever an earlier one returned and the first error is returned at the end (`keep`): a `?` on `guard_perms` or `hold_overwrite` skipped the set-back, and one on the kick/ban hold skipped the count (D21).

### The backup before a push or a Fix kept a one-channel lock and temporary voice channels.

Both writers checked only the server-wide state, so a load would lock the channel again with no lock row, and make closed temporary channels again.
*Avoid:* both save through `push::live::backup_image`, which puts a locked channel in as it was before its lock; tests `the_backup_of_a_push_holds_a_locked_channel_as_it_was`, `the_backup_of_a_push_leaves_temporary_channels_out`.

### The raid lock was a detached task with no end.

The raid trigger called `lockdown::lock` in a spawned task, behind Auto Mod's "Auto lockdown" switch. A restart lost it, and nothing ended it with the raid. *Avoid:* the raid lock is the protection job `raid_lock`, with its own switch `joinraid.lock_on`, and `lock_for` ends it with the raid.

### The rest of a refused unlock counted as a lock

An unlock that Discord partly refused kept the rest in the snapshot, with its kind. For about 15 minutes everything that reads the kind saw a lock: joins were still kicked or banned, and a new raid lock was refused. The later try named only the kind, so it would also have lifted a new lock.

*Avoid:* a record that changes its meaning says so. `Snapshot::is_left` is true for the rest of an unlock; `holding`, `join_lock` and the anti-nuke set-back leave it out. A new lock takes over the saved values of what it changes (`Snapshot::take_over`) in the same database step, and the later try (`unlock_left`) touches only a rest.

*Check:* `a_new_lock_after_a_refused_unlock_is_whole`, `a_new_lock_takes_over_the_rest_of_a_refused_unlock`.

### The set-back of a changed lock had its own idea of the lock

When someone changed a locked role or channel, anti-nuke worked out the locked value again by a rule of its own. It knew nothing of hidden channels, of what a staff role got for the lock, nor that a combined lock takes only the dangerous permissions from a staff role. So a hidden channel opened again and a staff role lost its writing.

*Avoid:* the snapshot says for each role and overwrite what the lock took (`masks`, `denied`) and gave (`given`, `shown`). The lock, its resume, the set-back and the unlock all read that through `locked_role`, `locked_overwrite` and `unlocked_role`. Nobody works it out from the kind of the lock.

*Check:* `changes_to_locked_targets_are_found`; `held_as_written` in the lock tests compares the set-back value with what stands on Discord after every lock.

### The whole list of overwrites was written without the quarantine

A temporary channel writes all its overwrites from its own record. An invited member who was quarantined got the allow back at the next press, and an allow for one member beats the deny of the quarantine role.

*Avoid:* a write of the whole list first asks who is quarantined (`keep_quarantined_out`).

*Check:* `a_quarantined_member_stays_out_of_a_temporary_channel`.

### Two locks at once saved a locked server as the snapshot.

`lock_for` checked for an active lock, planned with several HTTP calls, then saved with `ON CONFLICT DO UPDATE`. Mention-spam lock calls it for every message past the limit, so a second call could plan after the first began applying and overwrite the first snapshot with locked permissions; unlock then restored the locked state.
*Avoid:* lock and unlock of a guild run one at a time (`lockdown::exclusive`). An in-process lock is enough only because the dashboard queues jobs and never writes `lock_snapshots`; a second writer process needs an advisory lock (see "A per-process flag does not stop a second writer").

### Two locks saved each other's locked overwrite.

A blind lock and a channel lock on one channel both changed the main role's overwrite, and each saved the other's locked state as the one to give back, so the unlock order could leave a channel hidden or locked for good. *Avoid:* a lock never takes an overwrite another active lock holds (`held` from the active snapshots in `lock_marked`): the blind lock leaves it, and a channel lock on a channel the blind lock hid is refused.

### Unlock deleted its snapshot first.

(#97, #111)
Unlock deleted the snapshot, then aborted on the first error (a deleted channel or role), leaving the server half locked with nothing to retry from. A restart in the middle did the same.
*Avoid:* lock state is a row `locking` → `locked` → `unlocking`, deleted only when the permissions are back. `lockdown::resume` finishes cut-off work at startup. A failed step is counted and the rest continue.
