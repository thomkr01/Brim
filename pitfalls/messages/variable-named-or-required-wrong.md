# A variable had a vague name, or was required without need

When: You name a variable of a bot message, or say that a text must hold it.
Do: Name it by what it holds. Require it only when the message is wrong or unsafe without it. Security texts keep all facts. A renamed `{text}` needs its `TEXT_NAMES` row and a migration row.
Why: `{text}` was used for everything.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: message limits and logs.

## Cases

### `{text}` of ten bot messages renamed to what it holds (2026-11-25)

The ticket sent, reply, greeting and closing messages, the two usage lines, the wrong use reply, the confirm prompt and the two lock notices had a `{text}` that said nothing. The code still passes it as `text`; `TEXT_NAMES` in `botmsg.rs` gives each its public name (`{tk_reply}`, `{cmd_usage}`, `{lock_updates}` ...), so no sender changed. Migration `4072_text_variable_names.sql` rewrites the saved and Undo copies; `to_public` renames `{text}` in old backups and kits. *Avoid:* a new entry whose `{text}` is one clear thing gets a `TEXT_NAMES` row and a migration row (a test checks the migration against the names). The frames of logs and commands keep `{text}`. Mistake found while renaming the ticket panel: the dashboard example for it (`botmsgs.rs`) still tested the old code name `text`, so the panel's real descriptions never showed as the example. Search for a code name when a variable is renamed.

### `{text}` of the ticket panel was renamed, and the verify panel's server name is only recommended (2026-11-25)

In `ticket.panel` the code name `{text}` is now `panels` (`{tk_panels}` for members, the list of panels with their descriptions): the frame name `{text}` says nothing there. Migration `4071_ticket_panel_variable.sql` rewrites the saved copy and the Undo copy; `to_public` also maps `{text}` to `{tk_panels}` for this entry, so an old backup or kit loads right. *Avoid:* a variable that is not the frame of a bot-built text gets its own `function_name` name (`KEPT_NAMES` is for frames and Discord names). Search for the same when adding an entry: does `{text}` hold one clear thing? Then name it. `verify.panel` lists `{guild.name}` in `Def::important` (saved with a warning), not `required`: the Verify button works without it. Migrations used: 4071.

### Most bot messages refused a save without their variables

The editor of the ticket greeting refused a text with no `{tk_greeting}`, so nobody could write a greeting in their own words. About 200 more messages did the same. `build` in `crates/logging/src/botmsg.rs` made a variable required because the default text shows it (every `{text}`, every fact of a log or an answer), not because the message is wrong without it.

*Avoid:* a variable is required only when the message is wrong or unsafe without it. `must_say` in `botmsg.rs` is the one place that says so. The security texts keep all their facts. All other facts are in `important`: the editor names what is left out, and the save goes through. A sender must not trust that an edited message holds a fact.

*Check:* the test `only_these_messages_force_a_variable` in `botmsg.rs` lists each message outside the security texts that forces a variable. A new one fails the test until it is on the list.

### The ticket panel message demanded `{text}` it does not need (2026-11-25)

The editor of `ticket.panel` showed "Keep this in the message: {text}" and refused a save without it. Root cause: `build` in `botmsg.rs` made `{text}` required for every default whose template shows it, but there `{text}` is only the list of panel descriptions; the buttons come from Brim and the panel works with no text. *Avoid:* a variable is required only when the message cannot do its job without it. `{text}` stays in the variable list and in the default text. Left as they are, because the variable is the content: frames around the bot's own text (`log.*`, `cmd.*`, `ticket.reply|sent|greeting|closing`, `reply.*usage`, `dm.*` frames) and feed links. Check a new entry: does it work with the variable gone? If yes, it is not required. A ticket panel copy with no embed is refused at save (`missing_code`): `panel_message` sends the default for it, so an edit of text only was dropped without a notice (with `{text}` in it too, as before).
