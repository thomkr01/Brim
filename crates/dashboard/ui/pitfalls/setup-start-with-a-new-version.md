# The setup sent old settings with a new version

The start read the newest version number right before it sent the settings, but the settings were built on the ones from when the page opened. The server checks the version to find exactly this, so a save of someone else in between was undone without a word.

*Avoid:* settings and their version are one thing. `take` in setup.rs sets both from one answer, and the start sends that version. On a conflict the page reads again, puts the person's own choices on top (`on_top_of`) and sends again.

*Check:* the test `own_choices_go_on_top_of_a_newer_config` and `tests/e2e/setup.js`, part "a save in between".
