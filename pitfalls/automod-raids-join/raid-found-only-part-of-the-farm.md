# Join Raid found only a part of the accounts

Three ways in one detector. Adaptive went from the day to the hour when one day held over half of the joins, so a farm made over 6 to 24 hours fell apart: on a quiet server 13% to 34% of the accounts were found. A record stood for each join, so one member who came back ten times was a raid. During a raid only the newest join was judged, so the first three or more accounts of a second batch stayed.
*Avoid:* a finer step replaces a coarse one only when it still finds nearly all that the coarse one found (`NARROW_OVER`). Count accounts, not joins. When a rule needs several accounts to see a group, look at the whole window again with each join and return who was not returned yet (`JoinRec::returned`).
*Check:* `accounts_made_over_a_day_are_found`, `an_account_that_joins_ten_times_is_no_raid`, `a_raid_finds_the_first_accounts_of_a_new_batch`. After a change run `how_often_new_accounts_look_like_a_raid` (`--ignored --nocapture`) too.
