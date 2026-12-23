# The log channels stayed open to everyone

Every change that hides a channel from @everyone waited until the members had their role. For a server's own Logs or Staff category that was wrong: the log channels were made in it while it was open, and stayed open when the bot did not answer.

*Avoid:* only a change that hides a channel which members see at the end is `late` (`Changes::sort_late`). A category that was there is changed before a channel is made in it, and no channel is made in one that Discord does not let Brim close. `works` counts Logging only when members cannot read its channel.

*Check:* the test `staff_channels_never_wait_for_the_members` (crates/dashboard/src/auto_setup/runs.rs).
