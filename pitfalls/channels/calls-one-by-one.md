# A setup, page or push waited for Discord once per item

When: A page, a setup run or a push reads or moves many roles, channels or members.
Do: Collect the moves and send them once (`send_moves`). Read each list once per request. Pages use the last read (`ops::reads_cached`, `ops::live_edit`). Long work is a job of the bot.
Why: A call per item is fine with three items.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup.

## Cases

### A big Push stopped at the first long rate-limit wait, and a long request would die at the proxy.

The shared Discord client waits at most 15 s in all for a 429 and then returns it, so a Push with many steps stopped at the step that hit a longer limit and the owner had to press Push again. The Push is one web request; behind Cloudflare a request with no answer for about 100 s is cut, so a long wait could show an error while the Push went on.
*Avoid:* Push no longer runs in the web request. It queues job `channel_push` and answers at once; the bot runs the steps with its one rate limiter and waits as long as Discord asks (`crates/bot/src/channel_push.rs`). The dashboard's own calls keep the 15 s cap.

### Auto Setup took two minutes, because each channel move was its own call.

Information, loose channels, the catch channel and the ticket log each sent their own `PATCH /guilds/{g}/channels`. That route has a strict rate limit; the client waits at most 10 s for a 429 and tries 3 times, so about 10 channels took two minutes and the catch move failed with 429.
*Avoid:* collect every move of one run and send once (`channel_access::send_moves`); a step only pushes its entries (`information`, `sort_loose`, `move_catch`, `logs_back`, `verification_first`). Discord refuses the whole list for one bad entry (a category holds at most 50 channels), so after a refusal each move is tried alone. Name a refused move in the result. Never list a channel twice in one call.

### Every Channel Setup edit waited for Discord (about 3 s for a rename).

Each edit is a `PUT` of the draft, and the page shows the tree of the reply. The `PUT` read the guild, roles, channels and Brim's own roles from Discord before it answered, though nothing is written to Discord before Push. With a mock Discord at 200 ms a call: rename 1045 ms, delete 843 ms, undo 843 ms; after the fix 41 to 81 ms (add, delete, rename, undo, Server tab).
*Avoid:* an edit (`put_draft`, `discard`) works on the last Discord read (`ops::live_edit`, `world_edit`): the page load (`get_draft`, `world_keep`) stores it, one older than 20 s is renewed in the background, one older than 10 minutes is read again before the answer. Everything else in `live` (config, permits, locks) is read fresh each time. Push (`world_live`) always reads Discord fresh and drops the stored read when it ends (`ops::forget_reads`). New code on this path sends no Discord call before Push.

### Overview read the member list once per row.

`members_without` (up to 20 pages of members) ran once for each of the two rows with the same arguments, and the Channel Setup draft check read the guild, roles and channels again. *Avoid:* read the members once per request, and pass the score's `Live` to `channels::overview_check` (`world_of`).

### Overview showed 0 % and no rows for about 90 s after a module switch.

Every page read the server's channel list from Discord, shared only for 2 s. Discord's rate limit held that read; `Discord::send` waits up to 15 s, the score then failed, and the page drew an empty score as 0 %. Each page load and switch asked again and waited again. *Avoid:* pages read the server through `ops::reads_cached`: a load waits 1.5 s at most for a new read, and none at all while the rate limit holds it (`Discord::held`), then uses the last read and renews it in the background. A page shows the loading mark until its first answer, never an empty result.
