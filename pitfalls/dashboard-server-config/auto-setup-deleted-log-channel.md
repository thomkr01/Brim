# Auto Setup skipped a log channel that was deleted in Discord

Auto Setup made a log channel only for a log type with no saved id. A channel that was deleted while Brim was offline kept its id in the settings, so Auto Setup and "Create a channel per log type" on the Logging page skipped it. The Overview then warned about the same channel.

*Avoid:* every step that makes log channels goes through `sections::log_channels_again`, which clears dead ids first. The Overview's Fix uses the same function.

*Check:* the test `setup_makes_deleted_log_channels_again` (sections.rs).
