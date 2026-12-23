# Fix all turned on what the person had turned off

A part that was turned off in the setup got a red row in the Overview the moment the setup was done. The row had no Keep, and Fix all turned the part on again. "Security setup differs" did the same a second time: it listed the values of parts that were off, and its Fix turned their modules on. The page could not tell "never thought about" from "turned off on purpose".

*Avoid:* a switch that a person can turn off has one answer everywhere. `sections::OFF_ROWS` (crates/core) names the row of each switch; such a row is a choice, has Keep and is not in Fix all. The setup stores the Keep of each part it turns off (`rowmodel::keep_off`), and every writer of the settings, the dashboard and the bot, drops it when the part goes on again (`sections::end_keeps`, in the transaction of the save). A row or Fix about the values of a part asks first whether the part runs (`overview::on`).

*Check:* the tests `a_part_turned_off_in_the_setup_is_no_fault` (runs.rs), `a_part_turned_off_in_the_setup_is_kept` (rowmodel.rs) `a_part_turned_on_ends_its_keep` (the bot's settings) and `a_part_that_is_off_has_no_line_and_stays_off` (security_setup.rs).
