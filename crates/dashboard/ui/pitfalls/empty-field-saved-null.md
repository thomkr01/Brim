# An emptied field saved null

When: You add a text or number field to a settings page.
Do: Use `Field`; an emptied field saves its schema default. Give a text field that maps to a `String` a `dv(…)`. A fraction with a range below 1 is a `pct` field.
Why: Empty became null, and the server refused it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A number field's +/- did not fit its range

Bugs in `Field` (`form.rs`). A `float` field with range 0.001-0.99 ("Cooling per second") stepped by 1, so + went to 0.99 and - to 0.001, never back to 0.01. A field without default and empty = off (Join Raid "Minimum matches", `id_flag_min`, range 2-500; Join Gate optional age override, duration from 5 s): + from empty gave the minimum, and - was disabled there, so it could not be turned off.
*Avoid:* a fraction with a range below 1 is a `pct` field (steps by 1 %), not a `float` (`similarity_floor` is `pct` now; `heat.max`, heat weights and `webhook_multiplier` step by 1 fine). A number field without a default keeps - enabled at the bottom of its range, and - there empties it (`at_floor` in `Field`, number and duration branch). A range that depends on another setting (heat weights up to `heat.max`) comes as `max_path` in the schema, and `Field` reads it from the section, so form and server agree.

### An emptied number field saved `null`

Clearing a number field stored `null`, but most number settings are plain `i64`/`u32`/`f64`, so the save failed ("invalid type: null, expected i64"). A float step also kept float error (`0.01 + 1 - 1` = `0.010000000000000009`).
*Avoid:* `Field` sets the default when a number input is emptied, and float steps are rounded like percent steps. A new number field gets a default (`dv`) unless `null` means something.

### An emptied text field saved null, and the save was refused.

(Tickets 2.0)
Greeting, closing, pause reason and ban appeal message are plain strings in the config, but the form sent `null` when cleared ("invalid type: null").
*Avoid:* an emptied number or text field saves its schema default. Give every text field that maps to a plain `String` a `dv(.., "")` default in schema.rs.
