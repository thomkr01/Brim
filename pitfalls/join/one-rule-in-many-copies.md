# One rule about joiners stood in several places

When: You need the names, roles or filters of a joiner a second time.
Do: Use the one rule: `joingate::names`, `join::verify_roles`. Make the shared function first when there is none.
Why: The copies got different fixes.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: joins and verification.

## Cases

### The rule for which roles verification gives was copied in five places.

Bot, dashboard gate, channel access, Overview and reaction roles each had their own "verification roles, else main roles". *Avoid:* `brim_automod::join::verify_roles` and `verify_roles_of` are the one rule.

### The verify button judged "suspicious" on other names than Join Gate.

Join Gate checks the cured username and display name; the verification Start button checked only the raw username. A member caught by the username filter at join (lookalike letters or the display name) passed without a captcha in "suspicious only" mode. *Avoid:* build the name for `is_suspicious` with `joingate::names`. Discord's spammer flag has the same gap: only the join frame carries it, so the Start button asks Discord (`Api::public_flags`) when the flag would turn a Grant into a challenge, and a failed lookup means a captcha.
