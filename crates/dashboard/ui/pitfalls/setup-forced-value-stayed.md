# A value that the page forced stayed after its reason was gone

Website verification has no Action, so the setup page sets the Action to Nothing. It kept the Action from before only in memory. After a reload another way to verify kept the Action Nothing, so members who did not verify were not removed.

*Avoid:* a value that the page changes by itself is kept with the draft, together with the value it took away (`web_action` in setup.rs, `action` in the kept draft).

*Check:* the UI test `the_action_comes_back_after_website` and the part "Website" of `tests/e2e/setup.js`.
