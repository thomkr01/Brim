# The keyboard started over on each step of the setup

A press on "Next" takes the pressed button out of the page. The browser then puts the focus on the page itself, so each step began again at the header links, and a screen reader said nothing of the new step.

*Avoid:* where a view changes its whole screen, move the focus to the headline of the new one (the screen effect in setup.rs).

*Check:* the part "chosen in the steps" of `tests/e2e/setup.js` goes on with the Enter key and finds the focus on the headline.
