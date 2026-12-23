# A setup ended and the page went back to its start

A draft from an older version of the page must not show the end of the old run as a result. The rule looked only at the draft, so a run that the same page had just started also ended with no result, and the person saw the first screen again.

*Avoid:* an old draft says something about the past only. A run that the page saw go on is its own (`mine_to_show` in setup.rs).

*Check:* `tests/e2e/setup.js`, part "chosen in the steps".
