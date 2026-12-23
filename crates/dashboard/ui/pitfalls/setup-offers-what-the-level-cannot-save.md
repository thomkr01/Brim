# The setup offered what the person could not save

Below Trusted Admin a person may turn most protections on, but may not turn them off or change their values. The setup sent the recommended values along, so the server refused each whole part, and the browser test had made-up answers that hid it. Extra Owners were sent to a rescue key that only the owner account can make, and a Trusted Admin read "is protected" while the parts of the Owner were off.

*Avoid:* the page asks the same rules as the server before it offers something: `lacks`, `Access::weaker` and `Access::of`. `may_send` leaves out what the server refuses. What is on after a save is the server's answer (`wizard/on`), and a part that is on but not in that answer is named as something left (`not_working`). A browser test plays the run, never the answer to a save.

*Check:* the tests `only_switches_that_go_on_are_sent_for_a_part_that_can_only_go_on` and `a_part_waits_for_the_level_that_can_turn_it_on`, and `tests/e2e/setup.js`, parts "below Trusted Admin" and "an Extra Owner".
