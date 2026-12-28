# A map in memory grew, or was cleared whole

When: You add a map, cache or set that lives as long as the bot.
Do: Drop old entries, then the biggest server's entries past a cap in bytes (`caps::drop_biggest`). Keep locks in `keyed::Keyed`. Keep "done" marks apart from it.
Why: It was empty in every test.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs.

## Cases

### A "sent once" set shared the size-cap clear with the counts.

The owner DM count map was cleared at 10 000 entries, and with it the record of who was DMed, so a busy server could DM the owner again. The key also held the role set, so one actor giving other roles counted again. *Avoid:* keep "already done" apart from a cache that gets cleared, and key it by what the message is about (guild, actor).

### A full process-wide map was cleared whole.

Heat, ping windows, reaction-spam windows, scam-hit counts, live captchas, the spammer-flag cache, trigger cooldowns, anti-nuke heat, fight and take-back counts, and the "already acted on this message" sets were cleared whole past their cap, so a flood in one server wiped every other server's detection state (heat restarted, live captchas went invalid, a message could be punished twice). *Avoid:* past the cap, after dropping idle entries, `caps::drop_biggest` drops only the server (or rule) holding the most; maps keyed by message id drop their older half (`caps::newer_half`; by an id that is a snowflake, never a 0 placeholder). A restart counts the size this hour's log file already has. Caches that only cost a lookup (levels, thread parents) may still clear whole.

### A map of Fix all backups was cleared whole and never expired.

Clearing it at 1,000 entries made runs in progress take extra backups, and an old entry could be reused days later. *Avoid:* keep the time with each entry, reuse it only for 30 minutes, and drop only old entries.

### Bounded maps that dropped everything or nothing.

The punished names of the join gate had no cap, and the dehoist marks and anti-nuke panic tracker cleared all servers at once or never. *Avoid:* past the cap drop the biggest server's entries, and drop idle servers.

### Per-key locks were copied in four places and grew without end.

Protected locks, the banner draw, temp voice and the appeal log each kept their own map of locks, and an entry stayed for every server or appeal ever seen. *Avoid:* use `brim_core::keyed::Keyed` (one async lock per key; idle locks are dropped past 256).

### The message cache counted messages, not bytes.

`MessageCache` kept 50k messages per server, so 4,000-character messages held about 200 MB per server. *Avoid:* a per-server byte budget (`MAX_BYTES`, 16 MB) also evicts the oldest; the byte count is kept on insert, edit, remove and prune, and a test checks it against the map.

### The message cache grew with the number of servers.

No total cap, no count of map and queue memory, and text kept for servers with no message log (300 servers: about 5 GB). *Avoid:* an in-memory store per server also has a total cap (`cache::MAX_TOTAL_BYTES`, 512 MB; over it the biggest server loses its oldest first), counts per-entry overhead (`OVERHEAD`), and holds data only where a feature reads it (`Logger::handle` caches only while a message edit or delete log is set; an edit while it is off drops the cached copy, which would be stale later).

### The order list of a map kept the ids that the map had dropped

The logger keeps event names in a map and their order in a list. A deleted event and each reconnect took the names out of the map only, so the list grew until a restart, and its double ids pushed live events out early. *Avoid:* one function takes an entry out of both (`forget_events`). Test: `the_event_order_holds_only_the_kept_events`.

### Two in-memory maps grew until restart.

Unanswered captchas (`app.captchas`) and emptied anti-nuke windows (`AntiNuke::windows`) were never removed. *Avoid:* a map keyed by member or actor drops stale entries once it passes a size cap, as `cool`, `remember_flag`, `remember_code` and `on_actions_at` do. `App::nuke_heat` (per actor) had the same gap and now drops decayed entries.
