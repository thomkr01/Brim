# An automatic send skipped the checks of a sent message

When: You add a way for Brim to send without a person who presses Send.
Do: Check at the time of the send: module switch, saver's level (`msgrules::saver_may_run`), rollback (`msgrules::trusted`), own channels and their threads, server cap per minute, `allowed_mentions` without pings, and after Auto Mod.
Why: The checks were done at save, or in the first way only.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: message limits and logs, other modules, permits.

## Cases

### A Message Builder rule kept running after its saver lost the level to make it.

A schedule, trigger or sticky message is saved by an Owner, Extra Owner or Trusted Admin, but the runner never asked again. *Avoid:* `msgrules::saver_may_run` reads the level of `updated_by` before every schedule run, trigger answer and sticky repost (`sticky_msgs` for stickies). Below Admin it turns the rule off with the reason in `issue` (shown on the card) and logs once (the update matches `enabled`, so a second run changes nothing). A save by someone with the level sets `updated_by` and `issue = null`. An unread level fails the run and pauses nothing. No migration.

### A new automated send went out as "manual" and skipped every per-minute cap.

`/tag` runs called `send_copy` with no rule and no answer, so `send_copy` filed them as `manual` (cap 0), and only the per-member limit held them back: ten permit holders could post 60 messages a minute. *Avoid:* every path that sends without a person at the dashboard has a server-wide cap. `/tag` checks it in the bot's queue insert (10 a minute per server), next to the per-member and per-channel limits.

### A plan runs with the rights of who saved it last.

Like message schedules, the runner reads the saver's permit (`giveaways`, or Trusted Admin and up) before each run and stops the plan with the reason when it is gone; an unreadable level only skips the pass. A template and a plan never keep an entry code (only a hash is stored, salted with the giveaway id): a giveaway made from them has none, and the form asks for a new one.

### A send-time check done only at save.

The schedule's channel was checked against log, ticket, verification and appeal channels only when saved; a later config change made the runner post there. *Avoid:* a check that guards a delayed action runs again right before the action.

### A sticky's repost pinged again each time.

`send_copy` forced no pings only for trigger answers, so a sticky with @everyone pinged on every repost. *Avoid:* every send that repeats by itself without a person pressing Send (trigger answers, sticky reposts) uses `allowed_mentions: {"parse": []}`.

### A thread passed the built-message channel check.

`embeds::bot_channel` compared a thread's parent only with the ticket category, so a schedule or sticky could post in a thread of a log, appeal, verification or ticket channel. *Avoid:* pass `embeds::parents` (the parent and, for a thread, its parent) and compare each with the bot's own channels and the ticket category.

### A trigger answer skipped the rollback check that schedules have.

Schedules refuse a message an older Brim saved after a rollback (no rights check there), but trigger answers sent it. *Avoid:* every automated send (schedule, trigger, sticky) calls `msgrules::trusted` before it sends.

### A trigger answered a message automod removed.

Trigger answers were queued before `automod::on_message` ran, and the dashboard woke at once (NOTIFY), so a spam message with a trigger word got an answer before automod deleted it. *Avoid:* the Message Builder hook runs after automod in `events.rs`; the dashboard checks the message, member, timeout and quarantine again before it answers; a reply uses `fail_if_not_exists: true`.

### Message Builder Send and Delete had weaker checks than Edit and Save.

Send (`publish`) did not refuse Brim's log, ticket, verification and appeal channels, which edit, the schedule and trigger rules and the Builder's new channel refuse, so an Editor could post a fake log line as the bot. Delete needed only Editor, with no `emergency_gate`, so an Editor could delete a message that pings, sends as a webhook or runs by itself (which only a Trusted Admin may save), with its rules and every copy, also during a lockdown. *Avoid:* Send asks `bot_channel` like edit. Delete reads the row `for update`, calls `emergency_gate` and the same `trusted_only` check as save. Same class as "A second way to change something had a weaker check than the main way".

### Saving a schedule vouched for text nobody checked.

The first build stamped the message as saved by the Trusted Admin on every rule save, so after a rollback an Editor's text (saved by the older image) got back the pings and webhook a Trusted Admin had set. *Avoid:* a schedule that is turned on vouches only for the version the page showed (`seen` = `embeds::VERSION`, refused on a mismatch or unsaved changes) and never for a save by an older image (`saved_at <> updated_at`); a rule that is off vouches for nothing.

### The shortest repeat held per line, not per rule.

Ten daily times one minute apart, or "every 15" plus "every 16", passed the 15-minute minimum. *Avoid:* check the whole rule (`msgsched::too_close` over its next 400 runs) at save; the runner also skips a clock run less than 15 minutes after the last one (`last_clock`).
