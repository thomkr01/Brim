# Normal joins counted as a raid, or a raid was found in part

When: You change what counts as a raid or how its accounts are found.
Do: Count what `RaidDetector::flagged` finds, with `joinraid.suspicious_only` on. A finer step replaces a coarse one only when it still finds nearly all. Try it with a busy server and with ten friends.
Why: Number of joins alone says little.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: joins and verification.

## Cases

### A busy server's own new members were a raid

With `suspicious_only`, a join counted when it was suspicious, but the action hit only who a flag found. A server with 400 joins a day, a fifth without an avatar, was in a raid all day that punished nobody. The ID flag made it worse on a big one: four accounts made on nearly the same days are chance among hundreds of joins, and those members were banned.
*Avoid:* one definition: a join counts when `RaidDetector::flagged` finds it, the accounts the raid acts on. Suspicious alone counts only with the raid lock on or with no flag on (`counted`). A group of the ID flag must also hold `FARM_SHARE` percent of the window on top of its minimum. 5% was not enough in the simulation (one false raid in about three weeks at 800 joins a day with 60% young accounts), 8% is the highest that still finds 12 accounts among 100. Change a value here only with the simulation.
*Check:* `a_busy_server_has_no_raid_and_a_small_batch_is_caught`, `a_raid_counts_who_it_can_act_on`.

### Join Raid found only a part of the accounts

Three ways in one detector. Adaptive went from the day to the hour when one day held over half of the joins, so a farm made over 6 to 24 hours fell apart: on a quiet server 13% to 34% of the accounts were found. A record stood for each join, so one member who came back ten times was a raid. During a raid only the newest join was judged, so the first three or more accounts of a second batch stayed.
*Avoid:* a finer step replaces a coarse one only when it still finds nearly all that the coarse one found (`NARROW_OVER`). Count accounts, not joins. When a rule needs several accounts to see a group, look at the whole window again with each join and return who was not returned yet (`JoinRec::returned`).
*Check:* `accounts_made_over_a_day_are_found`, `an_account_that_joins_ten_times_is_no_raid`, `a_raid_finds_the_first_accounts_of_a_new_batch`. After a change run `how_often_new_accounts_look_like_a_raid` (`--ignored --nocapture`) too.

### Ten friends who joined were a raid

The recommended values counted every join: ten in three hours started a raid, also when no account was suspicious. The server then stood still for 30 minutes (no greetings, no new voice channels, no roles for old members, no setup) and the owner got an alarm, over and over on a server with many joins a day. To count suspicious accounts only was not enough by itself: accounts made in one batch with a picture and some age look clean one by one, so such a raid would have started nothing.
*Avoid:* the recommended `joinraid.suspicious_only` is on, and with it a join counts when a flag of the raid finds it (`RaidDetector::counted`; `busy-server-was-a-raid.md` tells why suspicious alone does not count).
*Check:* `a_batch_counts_as_suspicious_and_friends_do_not`, `a_raid_that_counts_every_join_is_a_line_of_the_row`.
