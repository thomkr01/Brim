# A refused kick or ban let the member stay

When: A join, raid or gate step kicks, bans or holds a member.
Do: Use `punish_or_retry` and take "removed" from its result. A retry acts only; it sends no second DM. Stop after the server refused all calls (`discord_health`).
Why: The first refusal was logged and then forgotten.
Check: `every_punishment_call_is_listed` for a call that is not counted. For the retry, none for the whole kind: the cases name their tests.
Seen: joins and verification.

## Cases

### A bad new name stayed after an outage.

The username filter remembers a name it acts on, so that it acts once. It remembered the name before the punishment, and a failed kick was never tried again. *Avoid:* use `punish_or_retry` there too, and forget the name when the immunity read fails. Test: `a_bad_new_name_is_punished_again_after_an_outage`.

### A held back punishment sent no DM.

A punishment queued because the staff level was unread was never tried, but its job ran as a retry, with no DM. *Avoid:* queue it with `queue_held`; the job takes the `tell` mark off before the DM, so it goes once. Test: `a_held_back_punishment_is_told_once`.

### A Join Gate DM told of a ban that Discord then refused.

The DM checked the server permission only, so a renamed member or a bot's adder above Brim's role was told of each punishment that failed. *Avoid:* on those paths ask `automod::may_remove` (it reads the member). A joiner ranks below Brim, so a raid reads none. Ask it only for a timeout, kick or ban: it also answers no for a warn of a member above Brim, which Discord does not refuse, and the DM was lost. *Test:* `a_bad_name_above_brims_role_gets_no_punishment_dm`.

### A Join Gate retry sent the punishment DM again.

`punish` sends the DM before the action, and each `raid_punish` retry called `punish` (six DMs). *Avoid:* `punish` is `tell` then `act`; `punish_job` calls `act` only. The first try still DMs before a kick or ban Discord may refuse (not changed).

### A Join Gate, bot adder or Raider List ban refused by an outage was never retried.

These paths called plain `punish`, so a 503 left the account in the server with nothing queued, and the gate counted it as removed (same as "A join lock's failed kick let the joiner stay"). *Avoid:* they use `punish_or_retry` (it takes the gate's `Detail`), and "removed" comes from its result. `queue_retry` keeps one pending `raid_punish` per (guild, user) with the harshest action, in its enqueue SQL (the join lock, Raider List, raid and gate could each queue one). A Raider List outage counts as "the list acted" (the raid and the gate skip the joiner); a refusal does not (the join goes on, verification holds them). The retry of a list kick or ban writes its case, `raider_actions.case_no` and mod log (`raiders::join::retried`), so staff can undo it.

### Brim sent punishments to a server that refused all of them.

Discord blocks the bot's address in every server for about an hour after 10,000 answers of 401, 403 or 429 in 10 minutes. A raid in a server where Brim lacks Ban Members sent one refused call per raider. *Avoid:* `discord_health` counts the refused calls; a raid checks the permission once (`raid_check`); a server that keeps refusing gets none for the window.

### Refused kicks of filters and Discord AutoMod did not count

A new path sent the kick itself, so the server never reached its limit of refused calls. *Avoid:* an automatic punishment goes through `discord_health::counted`. *Test:* `a_refused_native_kick_counts_towards_the_refusal_limit`; for heat timeouts `a_refused_heat_timeout_counts_towards_the_refusal_limit`.

The heat panic timeout, a warn point punishment and a timeout renewal did the same later, because no check looked for new calls. *Test:* `brims_own_punishments_count_towards_the_refusal_limit`; `every_punishment_call_is_listed` fails on a new call.
