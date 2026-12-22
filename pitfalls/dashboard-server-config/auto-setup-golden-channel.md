# Auto Setup made a golden channel that was off, and left a deleted one

Auto Setup looked only at the saved channel id. With no id it made the golden channel and turned it on, also for a server that had turned it off. With the id of a deleted channel it made nothing, and the result still listed the golden channel as a protection.

*Avoid:* a setup step asks two questions: does the part end up on, and does the channel still exist in Discord. A saved id is no proof (`sections::catch_missing`).

*Check:* the test `auto_setup_makes_the_golden_channel_only_when_it_is_missing` (sections.rs).
