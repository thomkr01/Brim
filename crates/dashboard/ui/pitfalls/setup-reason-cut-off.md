# The setup page cut the reason off

The page showed the first sentence of the server's reason and dropped the rest, and the result of a run that ended early did not show its reason at all.

*Avoid:* the server sends a sentence that fits the place where it stands, and the page shows it whole. Never cut a text at its first full stop.

*Check:* the UI test `a_wait_is_said_in_plain_words` (setup.rs) and "a server with members" in `tests/e2e/setup.js`.
