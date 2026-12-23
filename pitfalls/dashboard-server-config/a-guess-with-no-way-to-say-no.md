# A red row that a server owner could not answer

The row "New members see no channels" says that nothing gives new members the main role. Another bot can give it at the join, which Brim cannot see, and the row had no Keep. So a server where all worked stayed red.

*Avoid:* a row about something that Brim cannot see for sure gets a Keep. It holds the text it was pressed on, a setup never stores it by itself, and it ends when the state it is about ends (`sections::end_keeps`).

*Check:* the test `closed_channels_with_verification_off_are_a_fault` (crates/dashboard/src/auto_setup/runs.rs).
