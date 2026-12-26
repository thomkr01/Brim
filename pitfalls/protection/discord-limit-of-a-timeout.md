# A timeout longer than Discord allows was cut

When: You set a timeout longer than 28 days, or change `timeout_until`.
Do: Use `commands::timeout`; it renews the timeout.
Why: Discord takes 28 days at most.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod links.

## Cases

### A timeout over 28 days was cut.

*Avoid:* `commands::timeout` calls `timeout_until` for a longer time, so it is renewed.
