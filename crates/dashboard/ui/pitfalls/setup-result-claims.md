# The setup said "is protected" after steps that failed

The headline came from the switches in the settings, not from what worked, and the notes under it held the raw answer of Discord.

*Avoid:* a result has one source, the answer of the server: `on` for what works and `left` for what does not. The good headline shows only when `left` is empty (`headline`, setup.rs). Each thing left is a plain sentence with one button; an end that names nothing still gets one (`left_of`).

*Check:* the UI test `the_headline_never_claims_more_than_the_run_did`, and the part "something left" of `tests/e2e/setup.js`, which also looks for raw answers.
