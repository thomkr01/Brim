# The rescue key went away while it was shown

The setup page follows the run of the server on every screen. When someone else started a setup, the page left the rescue key's screen, and the key is shown only once. A reload went to the first screen.

*Avoid:* what is shown once stays until the person leaves it. The effect that follows the run does nothing on that screen, and the browser keeps the screen until the person goes on.

*Check:* `tests/e2e/setup.js`, part "1-click".
