# Audit entries and events did not match one to one

When: You count, log or act on audit entries or gateway events.
Do: An entry can grow (`count`), repeat or come late. Use the entry id once (`Logger::repeat`), and read the live value when the bot itself writes that field.
Why: One action was thought to be one entry.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Discord calls.

## Cases

### A gateway event's value can be older than the bot's own write.

Events run in parallel tasks and Discord sends a channel update for every edit (a rename too), so a ChannelUpdate handled after the bot's own PATCH can still carry the old slowmode. Auto slowmode read that as "staff changed it" and put it back, undoing its own slowmode.
*Avoid:* don't decide from an event field when the bot itself writes that field. Read the live value (`GET channel`) and compare with both the old and the bot's value (`slowmode::staff_value`), or skip the event when a later compare-and-set already handles it (the off job reverts only its own value). `enforce_quarantine` and `catch::keep_top` act on event values too, but their writes are idempotent, so a stale event only repeats them.

### An action name that ends in Delete was read as a gone channel

The log left out "Go to Channel" for each action that ends in `Delete`, also the removal of an overwrite and the end of a stage, where the channel stays. *Avoid:* name the actions that remove the thing. *Test:* `a_delete_that_keeps_its_channel_keeps_the_button`.

### Brim took off the reaction of a pick that worked.

After a successful pick the list of reactions to take off was empty, and an empty list meant "the pick's own". The ReactionRemove then took the role that was just given. *Avoid:* take a reaction off only for a role that was replaced or refused. *Check:* `a_reaction_gives_the_role_and_taking_it_back_takes_the_role`.

### One server edit was logged three times.

A name and description edit in one save gave three identical "Guild Update" logs. Every audit handler in the bot runs once per entry (`audit_catchup::saw_audit`), but the logger is not behind that claim: `Logger::audit` built a log for each audit event it got. Discord can send one entry more than once, or make several entries with the same change for one edit.
*Avoid:* `Logger::repeat` is the one check for every log built from the audit log. An entry id seen in the last 10 s is not logged again, and a change whose action, actor, changes and options equal the last entry on the same target is not a new change (the first one already replaced the old value). An entry with no changes (a kick, a pin) can really happen again, so only its id counts. A new log path that reads audit entries goes through `Logger::audit`. Check: `tests::an_audit_change_is_logged_once`.

### Reaction picks: a new message, a refused reaction, and a cut list read as "took the reaction off"

`rr_picks` says who got a role through a reaction. A post sent again is a new message with no reactions, and an emoji changed on a kept role has no reactors: the catch-up read both as "took it off" and stripped the roles. A reaction Brim deletes itself (refused) sends a ReactionRemove that took the role from a member who held it from elsewhere. A reactor list cut at the cap is not everyone. *Avoid:* clear the picks when the message or the emoji changes (`forget_picks`), take a role on ReactionRemove only when `rr_picks` says Brim gave it, never take roles on a cut list. Also: a queued job re-reads the member (its press data is old after a flood); a Fix that strips a role from every member must check the role is one the feature left behind (`rr_dropped_roles`), in the route and in the job; a loop of role calls must record what it already did before it returns an error.

### Voice disconnects and moves are merged into one audit entry.

Discord merges `MEMBER_DISCONNECT` (27) and `MEMBER_MOVE` (26) by the same actor in quick succession into the first entry and raises its `options.count`, and those updates fire no gateway event. Counting gateway entries sees 1 for a mass disconnect of 20.
*Avoid:* count the growth of `count`, not entries. `voice_nuke` watches a guild for 10 minutes after the first entry and rereads the audit log on voice updates (one fetch at a time, at most one per 3 s, plus a trailing fetch so the end of a burst counts). The last seen count per entry is read and stored under one lock, entries older than the bot are seeded at their count (a restart does not recount them), `count` is a string parsed to u32 and capped at 500, and 26/27 are counted only there, never also through `watched`. Message deletes merge the same way (see "Discord's own rendering quirks").
A fetch can be the first sight of an old entry, so "first sight" is not "new": growth from while the guild was unwatched (a moderator moving 12 members over minutes) landed as one lump and quarantined them. A fetch seeds an unseen entry made before the current watch began (minus 5 s slack, `State::seed_before`); a gateway entry (`note`) is new by definition and counts from its count.
