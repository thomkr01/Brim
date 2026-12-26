# A switch got the opposite words, and its stored value kept the old meaning

When: You change the words of a switch so that on means the opposite of its stored key.
Do: Mark the field with `flip` in `schema.rs`, and turn the row of the bot's panel by hand under a new variable name. Then look at the form, the History lines, the panel and a saved panel text.
Why: Each place writes on or off from the stored value by itself.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A switch turned round must turn round everywhere it shows

"Do not send what Brim catches here" became "Share what Brim catches here", but the stored key `no_collect` keeps its meaning. The form, the History lines and the bot's panel each write on or off from the stored value, so each one said the opposite of the new words until it was turned round too.
*Avoid:* mark the field with `flip` in `schema.rs`: the form and the History lines read it. Turn the row in `crates/bot/src/settings/maps.rs` by hand, under a new variable name. A saved panel text with the old words keeps the old variable and its old value.
*Check:* the unit tests `plain_lines_with_names` and `a_saved_raider_list_panel_keeps_its_meaning`, and the part "Pages that are off" of `tests/e2e/dashboard.js`.
