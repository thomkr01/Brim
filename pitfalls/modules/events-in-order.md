# Events that need an order were compared by luck

When: Code compares the state before and after an event (invites, joins).
Do: Send these events to one actor per server before the task starts.
Why: Tasks run in any order.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: other modules.

## Cases

### A channel update dropped a `voice remove` that a staff lock had not written yet.

An update with no overwrite for a member deleted their temporary channel access row, also while the row waited for the unlock. The restore's own event can come before or after the unlock writes the row. *Avoid:* mark a row that is not on Discord yet and let no event drop it (`temp_voice_panel::apply`). Test: `a_staff_lock_on_the_channel_stays_until_the_unlock`.

### An invite diff per join picked a code by luck.

`used_invite` fetched invites in each join's own task, so fetches could finish in either order and the older list overwrote the newer; it had no baseline after a restart, took the first grown code in HashMap order, guessed a vanished code as used and read a missing `uses` as 0. Root cause: a diff of shared state in parallel tasks, with a guess where data was unsure.
*Avoid:* events that must be diffed in order go to one actor per guild before `tokio::spawn` (`invites::observe` in `main.rs`), and an unsure match is stored as unknown (`invites::resolve`). A join arriving within 1 s after a fetch may already be in that list, so it joins the batch and the list is read again (up to 5 rounds); dropping the batch made every busy server and raid unknown and emptied `raid_log.invite_code`. A 403 on the list waits 10 minutes before joins ask again (403s count towards Discord's invalid request limit, which blocks the whole bot); GuildCreate seeds are spread over 10 s. A vanished code counts as its last use only when it was one use short of its limit; expired or event-deleted codes count as no use. A guild's actor checks it still owns the guild before each event, so a GuildDelete and quick GuildCreate never run two writers. No other state is diffed from REST in per-event tasks.

### An invite that was used up before a list read had the bot as its owner.

The owner of a link that Brim made came only from the invite list, and the invite event names the bot. A one-use link that the next join used up was never in a list, so the join was unknown. *Avoid:* what only a later read adds must also reach an entry that ends before that read (`invites::name_gone`). Test: `a_used_up_link_of_brim_credits_its_member`.
