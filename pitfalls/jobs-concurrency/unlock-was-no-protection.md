# An unlock counted as no protection while it still wrote

`protect::why` left out a lock whose row is `unlocking`. An unlock writes for seconds to minutes, so a setup went on beside it, and the unlock then put old access back over the new.

*Avoid:* a protection ends when its last write is done, not when its end begins. A state that only a running task can end also gets a limit (`UNLOCK_SECS`, from `unlocking_at` in the snapshot), or a task that died holds up the server for ever. The row itself is also taken up again within ten minutes (`lockdown::resume_stopped`, not while the guild's mutex is taken), because other places ask only if it is there. The next lock or unlock does the same first (`keep_stopped`): the rest gets a job of its own and leaves what somebody changed since.

*Check:* the tests `an_unlock_counts_as_a_lock_until_it_has_ended`, `an_unlock_that_stopped_halfway_goes_on` (crates/bot/src/lockdown/exact_tests.rs) and `each_protection_state_is_seen_and_a_calm_server_has_none` (crates/core/src/protect.rs).
