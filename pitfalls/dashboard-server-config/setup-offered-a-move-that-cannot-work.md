# The setup asked to move channels that do not fit

Channels outside a category go into Text Channels or Voice Channels. With more of them than the 50 places of a category, the setup stopped with a block, and the Overview row had a Fix that could never work.

*Avoid:* count only what fits (`channel_access::shelves`), in the question, the row and the move, and name the others in the result.

*Check:* the test `loose_channels_that_do_not_fit_are_named` (crates/dashboard/src/auto_setup/runs.rs).
