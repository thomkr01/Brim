# Discord drew a text in another way

When: A text holds a mention, a name or markup.
Do: Write `@everyone` plain. Trim a leading `@` from a role name before you add one. Test the text in a real channel.
Why: Discord has its own rules for drawing.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Discord calls, web app.

## Cases

### Discord's own rendering quirks.

A mention of the @everyone role renders as `@@everyone`: write plain `@everyone`. Discord lists each mentioned user once per message, so mention spam counts one ping per user per message. Discord merges audit log entries, so the bot's deletion of someone else's message can show no Responsible.

### Role names from Discord already start with `@` for @everyone

(#158). The dashboard added its own `@` and showed `@@everyone`. *Avoid:* trim a leading `@` before adding one (done in `form::items` and the `md.rs` role mentions; `recovery.rs` and the wizard's ticket pings already did). The bot never writes a role name after `@`.
