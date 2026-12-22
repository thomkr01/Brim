# The setup page showed its first screen while a setup ran

A person who opened the setup page in a second browser during a run saw the first screen for a second. Then the page changed to the run.

The answer with the run came first and opened the run screen. The answer with the settings came after it. It found no run started in this browser, so it went back to the first screen until the next poll.

*Avoid:* the state on the server decides which screen shows. What this browser remembers only fills in the choices.

*Check:* "the run of the setup" in `tests/e2e/replay.js` opens the page during a run and fails when the screen changes.
