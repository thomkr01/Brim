# A variable was known to one part only

When: You add, rename or refuse a message variable.
Do: Change the one table (`msgvars`, `fill_links`), then try editor, preview, test send, bot and old copies. Run `cargo test -p brim-logging`.
Why: Each part had its own idea of a variable.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Message Builder.

## Cases

### `{msg_trigger}` in a button answer was always empty.

*Avoid:* refuse it at save in button, chain step and option answers, and in a saved message that a button copies.

### A bot message copy could keep a Message Builder variable that it never fills.

`botmsg::unknown_vars` only counted `{a_z}` names, so a saved copy with `{guild.name}` or `{role:1}` passed the save check, and the member got the raw text: bot message templates fill only their own variables. *Avoid:* a check that refuses unknown variables reads every `{...}` name the senders could treat as a variable (letters, digits, `_`, `.`, `:`); a test holds one of each kind. A built-in message also cannot hold buttons (code adds them), an embed time or `<t:+N>` (only the Message Builder sender fills those): `dashboard/src/botmsgs.rs` `problem` refuses them.

### A fixed line in a default shows in every state of that message

The CONGRATS word was a fixed first line of the ended giveaway card, so a giveaway that nobody won said CONGRATS above "Result: Nobody". *Avoid:* a line that must not show in some state is a variable alone on its line (`{ga_congrats}`, code name `congrats`, passed by `giveaways.rs`), empty in that state; `fill_text` drops a line whose variables are all empty. When a default gets a celebratory or state-bound line, search for the same pattern: a state without that fact needs its own default or an empty variable.

### A kit import logged the names from before the conversion.

The import converted a version 1 kit's variable names and saved the result, but built the security text's audit line from the raw kit. *Avoid:* after a conversion, read only the converted value, and build a stored shape in one function (`botmsgs::stored_shape`). Test: `security_texts_change_only_after_a_2fa_step_up`.

### A new message group needs its variables known to the logging tests (Reaction roles)

`every_default_uses_only_its_variables` rejects `{e:name}` tags in a group unless `unknown_vars` exempts its key prefix, and `every_variable_has_a_name_and_example` needs every variable (also a plain `roles`) in `VAR_INFO`. *Avoid:* when you add a group of Bot Messages, run `cargo test -p brim-logging` (not only the tests with your feature's name): cargo stops at the first failing test binary in CI and hides what comes after it.

### A notice of a job offered the variables of a person

The editor offered `{user}` for "closing did not finish", which a job posts after a restart: no person is known there, so it was always empty. *Avoid:* a message that only a job sends goes in the arm of `botmsg::common` that gives the server alone. Test: the job keys in the logging tests of the common variables.

### A picture variable stayed as typed text in the link slot.

`fill_value` skips every `url` key, so only `fill_links` fills a link. *Avoid:* a new link variable (`{sponsor_picture}`, `{banner}`) goes in the `LINKS` list of `fill_links` in `botmsg.rs`, and its message key must be one that calls it (`feed.*` and `giveaway.*`). An empty or non-web value then drops the slot, so Discord never gets an empty link.

### A rename of variables missed a check on the old name's prefix.

The Message Builder read the server from Discord only when a used variable began with `server.`; after `{server.name}` became `{guild.name}`, no send filled it and members saw the raw text. *Avoid:* such a check is one function beside the names (`msgvars::needs_guild`), never a copied string; a rename greps for the old prefix as a string (`"server."`), not only the whole names. Variable names follow `botmsg::public_name` (Discord things keep Discord's API names, Brim's own are `function_name`); code passes values by code name, and `to_code`/`to_public` convert at the edge.

### A variable hint showed `{e:error}` as raw text.

Hints (the second text of a variable) are plain words in the editor chips; only sample values and message text are drawn through `fill_tags`. *Avoid:* a hint never holds an emoji tag; say "yes or no mark". Test `no_variable_hint_holds_an_emoji_tag`.

### The code kept old Discord names behind a name map.

The first rename changed only the names members see: defaults still said `{server}`, code passed `("server", ..)`, and `public_name` mapped it to `{guild.name}`, so a reader took the old name for a missed rename. A hidden spot also matched the old name (the dashboard examples gave the real server name to `"server" | "name"`). *Avoid:* a Discord thing has Discord's name in the code too (`guild.name`, `channel.name`); only old copies on load are mapped (`OLD_DISCORD_NAMES`). A rename greps for the old name as a match arm or a list item (`"server" |`, `&["server"]`), not only as `{server}`.
