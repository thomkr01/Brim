# A setup, Fix or list did not say what was done or left

When: A step with many writes gives a result, an error or a history line.
Do: Name each refused write and what was made. Skip a part that is off without a note. Store each change line before it is posted. A list that grows has pages.
Why: A count or an error was the shortest answer.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server.

## Cases

### A finished setup said that something was left

With verification turned off, the setup still ran the steps that need it. Their "not changed" became a fault that running the setup again could never solve.

*Avoid:* a step that belongs to a part which the person turned off is skipped, with no note.

*Check:* the test `a_part_turned_off_is_not_left_to_do` (crates/dashboard/src/auto_setup/runs.rs).

### A Fix counted its failures without the names

The Fix for the standard access answered with the number of refused changes. Staff could not see in which channel to look.
*Avoid:* a part that writes to many channels returns the channel of each refused write, not a count. The answer names them in `where`.
*Check:* `the_access_fix_names_what_it_could_not_change`.

### A Fix reported only an error although its channel was made

"Create channel" makes the channel, saves it, and then lets the staff in. When Discord refused the last part, the page showed only that error.

*Avoid:* after the first change that stays, an error says what was made and what is left, with the row that does the rest (`ops::staff_in_new`).

*Check:* the test `a_fix_says_what_it_made_when_a_later_part_is_refused` (crates/dashboard/src/auto_setup/runs.rs).

### A late refusal lost the record of what the Fix opened

The verification hand-over ended with `?` on the golden channel, after it had opened other channels. The caller got an error and never stored what was opened. *Avoid:* after the first write of a step, count a later refusal and still return what was done. Test: `a_refused_golden_channel_does_not_end_the_hand_over`.

### Some change lines showed only in a Discord channel

The History page listed only the change lines that belong to a settings version. A deleted backup, a changed feed or a claimed rescue key has no version, so nobody saw its line on the dashboard. Setup made `#config-logs` on every server to show them, and without it all of them went to `#brim-logs`, between the logs that matter. A new rescue key and a new owner had no line at all.

*Avoid:* a change line is stored first and shows on the History page (`history` for a version, `history_actions` for the rest). `brim_core::change_log::warns` alone decides if it also warns in Discord. A picked Config changes channel picks the place, never which lines go there: it once got every line, and setup had picked it on old servers. An action or a settings section that the rule does not know warns.

*Check:* the tests in `crates/core/src/change_log.rs`, and `every_section_warns_when_it_goes_off` and `history_lines_have_no_mention_or_version_note` (crates/dashboard/src/api.rs).

### The History page stopped at the newest 200 lines

The page and its routes read the newest 200 versions and the newest 200 other changes, with no way to older ones, while the lines are kept 90 days. The cap did not show as long as a Discord channel got every line too. Without that channel the older lines were lost for the reader. The line of a settings version was lost too when that version was deleted (a server keeps its newest 200).

*Avoid:* a list that can grow has pages of 50 (`records::pager`, `records::offset`), and it is never only capped. Before a record leaves one place, look if the other place shows all of it. A line that hangs on another row still shows when that row is gone.

*Check:* the test `every_history_line_has_a_page` (crates/dashboard/src/api.rs).

### The setup asked to move channels that do not fit

Channels outside a category go into Text Channels or Voice Channels. With more of them than the 50 places of a category, the setup stopped with a block, and the Overview row had a Fix that could never work.

*Avoid:* count only what fits (`channel_access::shelves`), in the question, the row and the move, and name the others in the result.

*Check:* the test `loose_channels_that_do_not_fit_are_named` (crates/dashboard/src/auto_setup/runs.rs).
