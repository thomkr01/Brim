# A channel locked during the setup was written over

Setup looked for locked channels only before its first change. Its wait for the members can take hours. A channel that staff locked in that time was written over, and the unlock then put the old, open access back.

*Avoid:* a check at the start does not hold after a wait. Each write of channel permissions asks `channel_access::locked` right before it, leaves a locked channel alone and names it in the result.

*Check:* the tests `a_channel_locked_during_the_wait_is_left_alone` and `no_fix_writes_to_a_locked_channel` (crates/dashboard/src/auto_setup/runs.rs).
