# Ten friends who joined were a raid

The recommended values counted every join: ten in three hours started a raid, also when no account was suspicious. The server then stood still for 30 minutes (no greetings, no new voice channels, no roles for old members, no setup) and the owner got an alarm, over and over on a server with many joins a day. To count suspicious accounts only was not enough by itself: accounts made in one batch with a picture and some age look clean one by one, so such a raid would have started nothing.
*Avoid:* the recommended `joinraid.suspicious_only` is on, and with it a join counts when a flag of the raid finds it (`RaidDetector::counted`; `busy-server-was-a-raid.md` tells why suspicious alone does not count).
*Check:* `a_batch_counts_as_suspicious_and_friends_do_not`, `a_raid_that_counts_every_join_is_a_line_of_the_row`.
