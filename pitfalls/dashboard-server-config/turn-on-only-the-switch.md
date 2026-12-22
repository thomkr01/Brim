# "Turn on" gave a part its switch and nothing else

The Overview's "Turn on" saved only `enabled`. Join Gate was then on with no filter, so it stopped nobody, and the next Overview row said that the setup differs from the Setup wizard. The wizard had the same gap: it filled the recommended values only for a part whose switch was never saved.

*Avoid:* everything that turns a protection on with recommended values uses `fill` (`crates/dashboard/ui/src/wizard.rs`, included by the server). It fills only what nobody saved. A Fix that adds a punishment says so in its row (`security_setup::explain`).

*Check:* the tests `turn_on_saves_the_switch_as_a_version` (ops.rs), `an_off_row_says_which_punishments_turn_on_adds` (security_setup.rs), and the UI tests `fill_keeps_every_saved_value` and `the_recommended_draft_fills_a_part_that_is_on`.
