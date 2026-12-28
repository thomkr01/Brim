# A kept Discord answer was old, or a read waited behind other calls

When: Code keeps or reads roles, channels or "unknown server".
Do: Read from Brim's own copy (`crates/bot/src/live.rs`), which every event changes. Drop a kept refusal at the event that ends it.
Why: The copy had no link to the event that made it wrong.
Check: `tools/make-check.mjs` rule 4 for overwrites; none for other reads.
Seen: dashboard server, Discord calls.

## Cases

### A kept "unknown server" stayed after Brim was in

The dashboard keeps Discord's answers for a short time, also a 404. Someone who opened the setup before Brim had joined got that 404 kept, and the waiting page said "not in this server" while Brim was in. One failed answer ended the wait too, and a server whose bot was offline looked like one without Brim.

*Avoid:* a kept refusal goes away with the event that ends it. When the bot's own table has the server, `api::forget_missing` drops the kept 404. After the wait the page asks Discord once with the bot's token (`?look=true`), so "offline" and "not there" are two answers, and a failed answer is no answer (`joining` in main.rs of the web app).

*Check:* the tests `a_server_the_bot_has_not_seen_yet_waits` (api.rs) and `the_wait_for_brim_ends_only_with_an_answer` (main.rs of the web app).

### A lock waited a minute for the channel list

Discord allows only 10 reads of a server's channel list in 60 seconds. The bot forgot what it knew of a server after each role or channel event, and read the server again for the next check. Each quarantine and each blind lock read the list too. In a raid the reads were gone after a few seconds. Then a blind lock did not start for up to a minute, and a quarantined member kept the channels that their own permissions open.

*Avoid:* the bot has a copy of the roles and channels of each server in `crates/bot/src/live.rs`. Every event changes it, in the order of the gateway. `App::guild_info` and `live::channels` answer from it. Do not read the channel list for a check, and do not read it at all where a lock or a quarantine waits. A new event about a role or a channel gets its line in `live::observe`. A permission of a channel is written only with `live::put_overwrite` and `live::drop_overwrite`, because the event comes after the answer and a second lock must see what the first unlock wrote. Give `live::channels` the ids of channels that were made a moment ago. While the connection to Discord is gone, and until `Resumed` or `Ready` says that all missed events are there (`gap::behind`), the copy is only the second choice.

A connection can break with no close message. twilight then connects again and says nothing until that fails or works, up to 10 seconds later. `next_message` in `main.rs` reads the state of the shard after each poll, so the copy counts as unsure at once. Do not wait for an error or an event to learn of a break.

A copy goes wrong in its first second. The answer to an own write and the events of the channel come in any order, so an own write lies on top of the events only from its answer to its own event, and for 5 seconds at most. The channels that are in sync with a category change with it.

Read Discord itself where an old answer does harm that nothing repairs: a backup, an order of roles or channels, the rest of a lock that was cut off, and the role permissions that a lock saves.

*Check:* `crates/bot/src/live/tests.rs`. 200 random changes give the same copy as a read of Discord, and two blind locks with twenty quarantines read no channel list. `tools/make-check.mjs` refuses a channel permission that is written outside `live.rs`. `a_silent_break_is_known_at_once` in `gap.rs` cuts a connection with no close message.

### A second writer of the copy dropped what deleted roles had.

`live::Servers::put` moved the overwrites of deleted roles to the new copy; `put_new` (`tshoot`) did not, so a restore then used the backup overwrites, also ones removed since.
*Avoid:* one `Copy::keep_gone`, which both writers call; test `a_new_read_keeps_what_a_deleted_role_had`.

### Every page request asked Discord again

After Brim is invited, the "not found" answers of Discord from before must go. They were dropped at every access request, so each page view of a person who is not in the server cost a call to Discord.

*Avoid:* drop a kept answer when the thing that made it wrong happens, once: the page waited for Brim (`api.rs::WAITED`) and Brim came in.

*Check:* the end of `a_server_the_bot_has_not_seen_yet_waits`.
