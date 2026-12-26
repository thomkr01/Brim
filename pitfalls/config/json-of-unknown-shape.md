# Code wrote into JSON of a shape it did not check

When: Code changes a `serde_json::Value` through `v["key"]` or takes `&mut v[key]`.
Do: Read with `get_mut` or `pointer_mut`, and write only after `as_object_mut`.
Why: Indexing makes a missing key as null, and panics on a value that is no object.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod filters, dashboard server, Message Builder, message limits and logs, moderation.

## Cases

### `v["key"].as_array_mut` added `"key": null` to a body sent to Discord.

**`v["key"].as_array_mut` added `"key": null` to a body sent to Discord.** serde_json's `IndexMut` inserts a missing key as null, so filling variables in an embed without fields sent `"fields": null`. *Avoid:* read optional keys of JSON that leaves the process with `get_mut(..)`/`pointer_mut(..)`, never `v["key"]` on a `&mut`.

### A JSON body that is not an object panicked a handler.

`spec["channels"] = ..` on a user-sent `Value` panics when it is a number or a string. *Avoid:* use `as_object_mut` (or a typed struct) before writing into JSON from a request.

### Indexing a JSON value with `["key"]` in a mutable call adds the key (2026-11-30)

`e["fields"].as_array_mut()` on an embed that had no `fields` wrote `"fields": null` into it (`IndexMut` makes the key), and the embed then failed to parse as a Discord embed, so a private answer with a plain embed showed no embed. *Avoid:* to change a part that may be missing, use `get_mut("key").and_then(Value::as_array_mut)`; read with `["key"]` only through a shared reference. Same place: an image or thumbnail whose only key was removed must go as a whole (an empty `image` object has no `url`).

### Saving a Discord AutoMod rule turned off all its Brim actions.

`set_bot_actions` took `&mut config["discord_automod"][key]` for `actions`, `scopes` and `locks`. serde_json's index inserts `null` for a missing key, so a rule with no mention scope or lock saved `"scopes": null, "locks": null`. The bot cannot read a map from `null`, put the whole section back to defaults, and every Brim action on Discord AutoMod rules in that server stopped. *Avoid:* never take `&mut v[key]` on JSON just to read or remove. Use `get_mut` and index only to write a value. The lenient map readers (`lenient::map`, `map_of_lists`) read `null` as empty, so servers that already stored a `null` recover.

### Writing into Discord JSON by position panicked after the decision was saved.

Appeals `close_log` added the Decision field with `embeds[0]["fields"].as_array_mut`. `v[0]` panics when `v` is not an array or is empty, and `v["k"]` write panics when `v` is a string, number, bool or array. A log message with no embed panicked after `decide` had committed, so the member never got the verdict DM. The UI embed editor's `set_at` also panicked on a stored `"image": "url"` and now replaces a non-object parent with `{}`. The Decision field could pass Discord's 1024 limit, which made Discord refuse the edit and left the buttons on the log. *Avoid:* to change JSON from outside (Discord replies, stored documents, user input), use `get_mut(i)` / `as_object_mut` / `entry(..)` and do nothing on a wrong shape (reading with `v["x"]` never panics). Side work like `close_log` must not stop what comes after it. The dashboard and the bot's button path cut the Decision field to 1024 and skip a 26th field.
