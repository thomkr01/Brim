# The Overview warned about a value that was picked in the setup

"Advanced" in the setup wizard lets a person pick another value than the recommended one. The Overview compared the saved values with the recommended ones and knew nothing of the pick, so it warned right after the setup.

*Avoid:* a pick in the wizard is a choice. The save after the run sends the picked values to `wizard/after` (`chosen`, setup.rs), which stores the same Keep as the button on the Overview. A protection that is turned off is no pick: the Overview still warns.

*Check:* the UI test `a_picked_value_is_a_choice_and_a_switch_is_not` (setup.rs) and the test `a_value_picked_in_the_setup_is_kept_on_the_overview` (sections.rs).
