# A setup card showed a part as on that did not run

The setup wizard read only the switch of a part. A part of a module that was off showed as on, and the result counted it, while the Overview said it was off. The Panic mode card read only the account count. Turned off there, Panic mode could still start on heat.

*Avoid:* a page that says "on" uses the bot's rule: the switch or triggers of the part, and its module (`security_step::is_on`, the same as `part_on` in `crates/core/src/sections.rs`).

*Check:* the UI tests `a_part_of_an_off_module_is_off` and `panic_off_stops_both_triggers` (security_step.rs) and `the_recommended_draft_leaves_an_off_module` (setup.rs).
