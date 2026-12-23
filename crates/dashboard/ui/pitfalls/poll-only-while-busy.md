# A page did not see work that another tab started

The setup page read the run only while it knew of one. A second tab stayed on its steps while the first tab ran the setup, and an answer sent before the start could put the page back to "no run".

*Avoid:* a page that shows shared work asks slowly also while it knows of none. A start makes every answer that was asked for before it old (`turn` in setup.rs), and only one question is on its way at a time.

*Check:* the part "a second tab" of `tests/e2e/setup.js`.
