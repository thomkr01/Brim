# Members who joined before Brim was in the server were judged
Brim was added to a server after a restart, or added back, and the check of the joins it missed kicked and banned people who had joined while Brim was not in that server. Root cause: the check began at the time Brim was last online, and that says nothing about one server. Its end was read after slow work, so joins that came live were counted twice.
*Avoid:* a catch-up never begins before `joined_at` of the GuildCreate, and its end is the time of the event, read before the first await.
*Check:* `joins_from_before_brim_was_in_the_server_are_not_judged` (lifecycle_tests.rs).
