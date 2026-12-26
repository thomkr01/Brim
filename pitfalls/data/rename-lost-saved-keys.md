# A rename lost what servers had saved under the old name

When: You rename or move a command, log kind, ticket type, setting or title that servers can save.
Do: Move the saved keys on every config version, in the undo rows and in old copies, with one migration.
Why: The new name was tried on a new server.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: message limits and logs, other modules, tickets.

## Cases

### A log kind moved and its saved texts stayed behind.

Giveaway and temporary voice logs went to the Server and Voice kinds, so they could not have their own channel. A saved copy of a log text is keyed `log.<kind>.<title>`; a new kind with the old keys would lose the server's edited copies. *Avoid:* when a log moves to a new kind, the migration renames the saved keys in `bot_messages` and `bot_messages_undo` (migration 4286), the titles move to the new group in `LOG_TYPES`, and the new kind goes into `LogKind`, `ignorable`, the schema kind list and the label tables together. A quiet kind (no Brim logs fallback) is listed in `LogConfig::target`.

### A raw module switch was read in two ways.

The rule that reads an old config in the Community shape (Messages off gives Community off) also ran on every bot read. A Messages off saved after the update has no `community` key, so the bot turned Community off while the dashboard showed it on. *Avoid:* a shape change of stored values is done once, by the migration on every version. The bot's read moves only keys that cannot carry two meanings (`sections::move_sticky`). An import file runs the full rule only because the export always writes `modules.community`, so a new file never looks old.

### A renamed command or log title loses what servers saved for it.

A server's own settings of a command sit under its name in config section `commands`, and its own texts sit in `bot_messages` under `cmd.<name>` and `reply.panel.<name>` (and in `bot_messages_undo`). A log's key comes from its built title (`botmsg::slug`). *Avoid:* rename a command with a migration that moves those keys on every config version (see `4305_command_names.sql`). Never change a log's built title: change only the shown title in `crates/logging/src/titles.rs`.

### A renamed ticket type broke what was made with the old name.

A type name is also the preset of a panel, the type of open tickets, a form's ticket type and a hash inside each posted panel button. Root cause: the name is the key; there is no type id. *Avoid:* a rename of a type that servers may have saved goes through one migration that renames the saved list on every config version (only where the new name is not taken), the panel presets, the tickets and the forms, and queues a one-time job that edits the posted panel buttons (`tickets::public::rename_job`). Keep the old name in `sections::RENAMED_TYPES` so a button the job could not reach still opens the new type (`type_of_hash`).
