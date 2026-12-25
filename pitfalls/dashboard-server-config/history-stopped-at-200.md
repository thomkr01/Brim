# The History page stopped at the newest 200 lines

The page and its routes read the newest 200 versions and the newest 200 other changes, with no way to older ones, while the lines are kept 90 days. The cap did not show as long as a Discord channel got every line too. Without that channel the older lines were lost for the reader. The line of a settings version was lost too when that version was deleted (a server keeps its newest 200).

*Avoid:* a list that can grow has pages of 50 (`records::pager`, `records::offset`), and it is never only capped. Before a record leaves one place, look if the other place shows all of it. A line that hangs on another row still shows when that row is gone.

*Check:* the test `every_history_line_has_a_page` (crates/dashboard/src/api.rs).
