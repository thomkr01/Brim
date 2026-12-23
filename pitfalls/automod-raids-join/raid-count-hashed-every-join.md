# Each join on a busy server cost half a millisecond under a shared lock

The ID flag put every join of the window in hash tables again at each join. With 5,000 joins in the window that took about 0.4 ms in a release build, while the raid lock that all servers share was held, and the test of a busy server ran 90 seconds.

*Avoid:* work under a shared lock is counted in plain arrays, not in hash tables: `farm_ids` counts the accounts by day in one array and adds them up once (0.09 ms). Measure at `MAX_JOINS`.

*Check:* `a_busy_server_has_no_raid_and_a_small_batch_is_caught` ends in about 4 seconds in a debug build.
