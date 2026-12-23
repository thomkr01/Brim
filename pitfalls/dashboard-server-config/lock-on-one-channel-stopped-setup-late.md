# A lock on one channel stopped the setup at its last step

`protect::why` leaves out a lock on one channel, because it is no lock of the server. The last step of the setup counts every lock. So the check said nothing, the setup made everything, and only then it stopped.

*Avoid:* what the last step refuses is a block before the first change, with one thing to do (`channel_access::held_channels`).

*Check:* the test `a_locked_channel_is_said_before_the_first_change` (crates/dashboard/src/auto_setup/runs.rs).
