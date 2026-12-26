# Brim lacked a permission and did not say so

When: A lock, a setup or a give needs a Discord permission.
Do: Put it in `reach::BOT_NEEDS` or `reach::LOCK_NEEDS`. Compare what the plan sets with what Brim holds before and after it. The first refusal of a role ends the calls for it, with one line to staff.
Why: Brim was tried with Administrator.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server, joins and verification, panic mode and lockdown.

## Cases

### A verification role Brim cannot give was tried for ever

When no verification role was safe, or Discord refused the role because it stood above Brim's, the grant to the members already here failed five times, was given up, and was queued again by the next save or sweep. It sent one refused call for each member and told nobody in the server.
*Avoid:* the first refusal of a role ends the calls for that role. Staff read the reason once in the verification log (`verify_started.refused`), the other roles are given, and the grant looks again each hour in silence. A member who left is no failure.
*Check:* `a_verification_role_brim_cannot_give_is_said_once`.

### Brim lost a permission in the middle of the setup

The check before the start looked at what Brim may do now. A permission that only @everyone gives it is gone when the setup has emptied @everyone, so later changes were refused.

*Avoid:* without Administrator, compare each bit that the plan sets with what Brim holds before and after the plan (`auto_setup::blocks`). Discord also leaves out the channels that Brim cannot see then, which the setup says before it starts.

*Check:* the test `without_administrator_the_setup_says_what_it_needs` (crates/dashboard/src/auto_setup/runs.rs).

### The Overview did not name what Brim lacks for a lock

A lock takes only what Brim can give back. The list of permissions that the Overview checks had no Send Messages in Threads, no thread, poll, external app or voice permissions, so without Administrator a lock left them to the members and no row said it.

*Avoid:* each permission that a lock can take stands in `reach::BOT_NEEDS` or `reach::LOCK_NEEDS`. The second list gives a yellow row and never stops a setup.

*Check:* the last part of the test of `bot_access` in crates/dashboard/src/overview.rs: `SILENCE` and `VOICE` have no bit outside the two lists.
