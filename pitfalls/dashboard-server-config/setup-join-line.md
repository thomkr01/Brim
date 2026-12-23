# The Overview warned about a double greeting right after the setup

Greetings turned on in the setup wizard posts in Discord's System Messages channel when no other one is picked. Discord posts its own join line there too. The setup left that line on, and the Overview then warned about it.

*Avoid:* a finished setup turns off what its own choice makes double, with the same function as the Overview's Fix (`greetings::fix`, which checks its own rule and changes one flag).

*Check:* the test `the_fix_turns_off_discords_join_line_where_brim_greets` (sections.rs) and `a_new_server_is_set_up_with_few_calls` (auto_setup/runs.rs).
