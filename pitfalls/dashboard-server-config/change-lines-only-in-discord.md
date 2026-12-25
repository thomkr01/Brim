# Some change lines showed only in a Discord channel

The History page listed only the change lines that belong to a settings version. A deleted backup, a changed feed or a claimed rescue key has no version, so nobody saw its line on the dashboard. Setup made `#config-logs` on every server to show them, and without it all of them went to `#brim-logs`, between the logs that matter. A new rescue key and a new owner had no line at all.

*Avoid:* a change line is stored first and shows on the History page (`history` for a version, `history_actions` for the rest). `brim_core::change_log::warns` alone decides if it also warns in Discord. A picked Config changes channel picks the place, never which lines go there: it once got every line, and setup had picked it on old servers. An action or a settings section that the rule does not know warns.

*Check:* the tests in `crates/core/src/change_log.rs`, and `every_section_warns_when_it_goes_off` and `history_lines_have_no_mention_or_version_note` (crates/dashboard/src/api.rs).
