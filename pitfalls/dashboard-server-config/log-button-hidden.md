# The button that makes deleted log channels again was hidden

"Create a channel per log type" on the Logging page makes deleted log channels again. The page showed the button only when a log type had no saved id. When every type had one and a channel was deleted, the button was hidden.

*Avoid:* the check that shows a button asks the same question as the code behind it. When the code learns a new case, the check gets it too (`log_gone` in `log_setup_todo`, sections.rs).

*Check:* the test `the_log_channel_button_shows_for_a_deleted_channel` (sections.rs).
