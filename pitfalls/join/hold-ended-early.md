# A hold for staff ended by itself

When: You change a time limit, a clean-up, a pass over held members or how verification roles are given.
Do: A hold ends only by staff. Look at the hold before the switches.
Why: It was treated as a time limit.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: joins and verification.

## Cases

### A hold for staff ended after a day

The daily look at a member on hold asked first if verification is on and removes people. With the action Nothing, as web verification has, the note of the hold went away. A later give to everyone let the member in. Verification turned off and on again did the same.
*Avoid:* a hold is no time limit. `limit::judge` looks at the hold before the switches, and `limit::drop_all` leaves holds alone. Only the role, a permit or a leave ends one.
*Check:* `a_hold_for_staff_ends_only_with_staff`.

### A second login let a held member in

The alt account finder put a member on hold. They logged in again from another device, nothing matched, and `web_grant` gave them the roles: only the gives to many members read the hold. *Avoid:* each way that a member starts reads `limit::waits_for_staff` (`web_grant`, `own_grant`). `self_grant` does not, because staff who verify by hand come through it. *Check:* `an_alt_match_does_what_the_server_set`.
