# A lock waited a minute for the channel list

Discord allows only 10 reads of a server's channel list in 60 seconds. The bot forgot what it knew of a server after each role or channel event, and read the server again for the next check. Each quarantine and each blind lock read the list too. In a raid the reads were gone after a few seconds. Then a blind lock did not start for up to a minute, and a quarantined member kept the channels that their own permissions open.

*Avoid:* the bot has a copy of the roles and channels of each server in `crates/bot/src/live.rs`. Every event changes it, in the order of the gateway. `App::guild_info` and `live::channels` answer from it. Do not read the channel list for a check, and do not read it at all where a lock or a quarantine waits. A new event about a role or a channel gets its line in `live::observe`. A permission of a channel is written only with `live::put_overwrite` and `live::drop_overwrite`, because the event comes after the answer and a second lock must see what the first unlock wrote. Give `live::channels` the ids of channels that were made a moment ago. While the connection to Discord is gone, and until `Resumed` or `Ready` says that all missed events are there (`gap::behind`), the copy is only the second choice.

A connection can break with no close message. twilight then connects again and says nothing until that fails or works, up to 10 seconds later. `next_message` in `main.rs` reads the state of the shard after each poll, so the copy counts as unsure at once. Do not wait for an error or an event to learn of a break.

A copy goes wrong in its first second. The answer to an own write and the events of the channel come in any order, so an own write lies on top of the events only from its answer to its own event, and for 5 seconds at most. The channels that are in sync with a category change with it.

Read Discord itself where an old answer does harm that nothing repairs: a backup, an order of roles or channels, the rest of a lock that was cut off, and the role permissions that a lock saves.

*Check:* `crates/bot/src/live/tests.rs`. 200 random changes give the same copy as a read of Discord, and two blind locks with twenty quarantines read no channel list. `tools/make-check.mjs` refuses a channel permission that is written outside `live.rs`. `a_silent_break_is_known_at_once` in `gap.rs` cuts a connection with no close message.
