# Input from people made the code panic or hit id 0

When: You parse an id, cut a text or do maths on a number that a person typed.
Do: Use `Id::new_checked`, `chars`, and checked maths. Never `&s[..n]`.
Why: Id 0 and half letters panic.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Discord calls.

## Cases

### `Id::new` panics on 0.

Join Raid read its Warned Roles (strings in the config) with `r.parse.ok.map(Id::new)`, so a stored `"0"` (import or hand edit) panicked the join task before the raid log and punishments. A parsed number is not a valid snowflake. *Avoid:* turn parsed or stored numbers into ids with `Id::new_checked` and skip `None`. Both raid triggers use `joingate::warned_roles`; `verify::guild_of` (guild from a button's custom id) also uses `new_checked`. Other `Id::new` calls take ids Discord or the database already gave.

### Byte slicing panics on non-ASCII.

Duration parsing sliced off the last character by byte and panicked on `5å`; converting large values to milliseconds overflowed. *Avoid:* split on `char` boundaries (`chars`, `char_indices`), use checked or saturating maths. Never `&s[..n]` on user input.

### Id 0 parsed as a target.

The prefix parser and `info` accepted `0` and `<@0>`, which reached Discord as a request for a user that cannot exist. *Avoid:* both parsers drop id 0. A test covers users, roles and channels.
