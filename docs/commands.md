# Commands

[Back to the README](../README.md)

Brim answers slash commands. Type `/` in Discord to see them. Brim also answers the same commands with a prefix. The default prefix is `t!`. Example: `t!ban @member spam` or `t!help`.

You change the prefix on the Bot settings page of the dashboard, under Tools.

`COMMAND -h` shows the help of a command. Settings pages also have prefix panels, for example `t!antinuke`.

## The Commands page

The Commands page lists every command with what it does and which permit it needs. It greys out the ones you cannot use.

The server owner and the Extra Owners can change each command for their server. Use the three dots on its row. They can:

- turn the prefix form or the slash form off,
- add aliases,
- narrow who may use the command,
- delete the command message or the answer,
- answer as a reply,
- set a cooldown.

Saving asks for their 2FA code. The safety commands always stay on: lock, unlock, unquarantine and the panic panel.

Next: [Settings in `.env`](configuration.md)
