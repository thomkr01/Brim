# Several copies answered "is Brim protecting now"

When: Code waits, skips or refuses while a raid, panic or nuke goes on.
Do: Ask `brim_core::protect::why`, and tell staff once that it waits. A protection lasts until its last write. A state that only a running task ends also gets a time limit.
Why: Memory, jobs and rows each knew a part.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs, Message Builder.

## Cases

### A draw or an entry during an attack.

`paused_at` existed but nothing set it, so a raid, lockdown, panic mode or nuke did not stop entries or the draw. *Avoid:* the Enter press and the end job read the live state (`giveaways::attacked`: raid detector, panic run, open anti-nuke case, server locks; a lock of one channel does not count) and set the pause at once; a round every 15 s pauses and resumes. A restored or remade role or channel moves into running giveaways (`giveaways::relink`), so a remade blocked role still keeps its members out.

### A lock of one channel ended Edit in Discord.

The lock's code and its job ended the mode for every lock, with a comment that said `protect::why` counts them all. It does not count a lock of one channel. *Avoid:* read `why` before you write what it counts; a `lock` job for a channel has `kind` `channel` or `c`, and its `finish` job names `Channel`. Test `discord_edit::tests::only_a_lock_of_the_server_ends_the_mode`.

### A plan must not start a giveaway in a server under attack.

The attack state is in the bot's memory, the plan runner is in the dashboard. *Avoid:* the bot's pause round (every 15 s) moves the plans due soon of an attacked server a minute on, with the reason on the plan; it starts once when the attack is over. Tests that call the pause round side by side use `pause_round`, not `sync_pauses`, whose one-round guard makes a second call do nothing.

### An unlock counted as no protection while it still wrote

`protect::why` left out a lock whose row is `unlocking`. An unlock writes for seconds to minutes, so a setup went on beside it, and the unlock then put old access back over the new.

*Avoid:* a protection ends when its last write is done, not when its end begins. A state that only a running task can end also gets a limit (`UNLOCK_SECS`, from `unlocking_at` in the snapshot), or a task that died holds up the server for ever. The row itself is also taken up again within ten minutes (`lockdown::resume_stopped`, not while the guild's mutex is taken), because other places ask only if it is there. The next lock or unlock does the same first (`keep_stopped`): the rest gets a job of its own and leaves what somebody changed since.

*Check:* the tests `an_unlock_counts_as_a_lock_until_it_has_ended`, `an_unlock_that_stopped_halfway_goes_on` (crates/bot/src/lockdown/exact_tests.rs) and `each_protection_state_is_seen_and_a_calm_server_has_none` (crates/core/src/protect.rs).

### Eleven copies of "Brim is protecting now" disagreed (2026-12-09).

Each feature wrote its own check: the push, temporary voice, feeds, giveaways, tickets, forms, reaction roles, the dashboard's channel makers and its message runners. Some left out a nuke revert, a backup load or panic mode; the dashboard counted a raid as a raid log row of the last 10 minutes and the bot as 30 minutes; an anti-nuke case was 10 minutes from its start on the dashboard and from its last action in the bot. Overview Fix, Auto Setup, Layout Guard save and the ticket DM had no check at all, so they wrote to Discord during a lock or a restore. Root cause: no shared rule, so every new feature copied the nearest one. *Avoid:* `brim_core::protect::why` reads the database truth (raid and voice raid report jobs with `until_ms`, panic jobs, `nuke_revert`, `backup_load`, locks other than one channel, `nuke_incidents.updated_at`); the bot's `protecting::now` reads its memory first and never answers "safe" on its own. Protection work itself (a lock, panic, a nuke revert, a backup load) never asks it.

### Form roles were dropped after a fixed number of waits during protection.

*Avoid:* wait while Brim protects, however long, and tell staff once.
