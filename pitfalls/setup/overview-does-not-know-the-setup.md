# The Overview warned about what setup made, or was silent about what is off

When: You add a protection, a recommended value or something that a setup makes.
Do: Add it to `security::MODULES` and `sections::OFF_ROWS`, and to the list `makes` of its Fix. Ask `sections::part_on` for "on". A switch that a person turned off has one answer everywhere.
Why: Setup, Fix and Overview each had a list.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server.

## Cases

### Fix all turned on what the person had turned off

A part that was turned off in the setup got a red row in the Overview the moment the setup was done. The row had no Keep, and Fix all turned the part on again. "Security setup differs" did the same a second time: it listed the values of parts that were off, and its Fix turned their modules on. The page could not tell "never thought about" from "turned off on purpose".

*Avoid:* a switch that a person can turn off has one answer everywhere. `sections::OFF_ROWS` (crates/core) names the row of each switch; such a row is a choice, has Keep and is not in Fix all. The setup stores the Keep of each part it turns off (`rowmodel::keep_off`), and every writer of the settings, the dashboard and the bot, drops it when the part goes on again (`sections::end_keeps`, in the transaction of the save). A row or Fix about the values of a part asks first whether the part runs (`overview::on`).

*Check:* the tests `a_part_turned_off_in_the_setup_is_no_fault` (runs.rs), `a_part_turned_off_in_the_setup_is_kept` (rowmodel.rs) `a_part_turned_on_ends_its_keep` (the bot's settings) and `a_part_that_is_off_has_no_line_and_stays_off` (security_setup.rs).

### Panic Mode counted as on while it was off

`overview::on` read a section without a field `enabled` as always on. Panic Mode has no such field: its trigger count or the heat trigger turns it on. So the result of a setup said that it works.

*Avoid:* ask `brim_core::sections::part_on` for a section whose `switch_keys` are not `enabled`.

*Check:* the test `panic_mode_counts_as_on_only_with_a_trigger` (crates/dashboard/src/auto_setup/runs.rs).

### The Overview warned about a double greeting right after the setup

Greetings turned on in the setup wizard posts in Discord's System Messages channel when no other one is picked. Discord posts its own join line there too. The setup left that line on, and the Overview then warned about it.

*Avoid:* a finished setup turns off what its own choice makes double, with the same function as the Overview's Fix (`greetings::fix`, which checks its own rule and changes one flag).

*Check:* the test `the_fix_turns_off_discords_join_line_where_brim_greets` (sections.rs) and `a_new_server_is_set_up_with_few_calls` (auto_setup/runs.rs).

### The quarantine role of a Fix counted as the server's own

"Create role" on the Overview made the quarantine role at the bottom and did not note that Brim made it. Setup moves only the roles that Brim made, so it left the role there.
*Avoid:* each Fix that makes a role or a channel is in the list `makes` of `ops::fix`, which notes it as Brim's. A made quarantine role goes under Brim at once (`sections::lift_quarantine`).
*Check:* `a_quarantine_role_of_a_fix_goes_under_brim`.

### Three protections were off and the Overview said nothing

Auto Mod, the Raider List and Panic Mode had no Overview row while they were off, so a server without them looked complete. Another list of the parts, for the score, read only `enabled`, which Panic Mode does not have.

*Avoid:* a new protection goes into `security::MODULES` and `sections::OFF_ROWS`. Whether it is on is asked with `sections::part_on`, never with `enabled` (`push/live.rs::modules`).

*Check:* `a_protection_that_is_off_is_told` (crates/core), `a_part_turned_off_in_the_setup_is_no_fault` (runs.rs).
