# Verification went on before anyone could verify

Setup saved verification as on together with everything else. The bot posted the Verify button after that, and only when verification was on. When the channel or the button then failed, new members had a time limit and nothing to press.

*Avoid:* the switch is the last write, not part of the first save. The order is one function chain in `crates/dashboard/src/way_in.rs`: role, channel that people without the role see, button (`button`, which the bot also posts with verification off when it is asked), then `turn_on`. A setup and the Overview's Fixes both use it. A part that fails leaves verification as it was.

*Check:* the tests `verification_waits_for_its_button` and `the_fix_turns_verification_on_after_its_button` (crates/dashboard/src/auto_setup/runs.rs), and `the_button_is_there_before_verification_goes_on` (crates/bot/src/verify/way_in_tests.rs).
