# Auto Setup made log channels while Logging was off

Auto Setup turned on only the Protection module. With the Logging module off it still made the log channels, and they stayed empty of message, member, channel and role logs. The Overview had no row for it, and none for a golden channel that was off.

*Avoid:* Auto Setup turns on the module of each part it builds (`auto_setup::turn_on`). A part of the setup that can be off has an Overview row with Keep, so the two never disagree in silence.

*Check:* the tests `auto_setup_turns_its_modules_on` (auto_setup.rs) and `a_golden_channel_or_logging_that_is_off_has_one_row` (overview_on.rs).
