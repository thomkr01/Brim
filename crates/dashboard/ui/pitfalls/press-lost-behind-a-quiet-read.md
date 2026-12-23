# A press did nothing while the page read by itself

The setup page asks every 10 seconds if a block is gone. One flag stopped a second question while one was on its way. It stopped the press on "1-click setup" too, with no sign on the page.

*Avoid:* a press never waits for a read that the page started by itself. The press sends its own question, and the answer to the older one counts for nothing (`look` in setup.rs).

*Check:* the part "a press while the page checks by itself" of `tests/e2e/setup.js`.
