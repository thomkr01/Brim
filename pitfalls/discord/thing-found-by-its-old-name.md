# A renamed thing was made a second time

When: Code finds a role, rule, channel or webhook by the name it gave.
Do: Match the old name after a rename, or the stored id.
Why: The name in Discord stays as it was.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Discord calls.

## Cases

### Renaming the bot would have made a second Discord AutoMod rule.

The bot finds its own keyword rule in Discord by its name ("TommyBot keywords"). With only the name changed, the next sync finds no rule, makes a new one in every server, and the old rule keeps blocking the old word list. *Avoid:* anything the bot finds by a name it gave (Discord AutoMod rules, channels, roles, webhooks) also matches the old name after a rename (`discord_api::is_keyword_rule`), and the sync writes the new name. Prefer a stored id over a name. Old exported files keep their internal ids (message kit `tommybot-messages`) so they still import.
