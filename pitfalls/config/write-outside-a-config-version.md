# A settings write had no version, or lost to another save

When: You write settings, permits or anything that a rollback brings back.
Do: Run it in a config-version transaction. After a side effect, read the version again under the config lock (`store::locked…`). Every version change calls `log_change` with that version.
Why: The write went past the shared save.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server.

## Cases

### A dashboard change was recorded only in a Discord channel.

`log_change` posted the line to the config-changes log channel and kept nothing, so a server with no such channel (or a deleted one) had no record of who changed what. *Avoid:* `log_change` takes who made the change (`by`, 0 for Brim itself) and stores every line in `dashboard_audit` before it posts (migration 4031, 90 days, removed with the server's data). The dashboard role may insert but not update those rows. A new record of who did what is stored first and posted second.

### A repair in Discord alone left no History line

The Repair of the members' role returned before its log when no setting changed, so History and the backup it took were not named anywhere.
*Avoid:* a History line follows a change in Discord too, not only a new settings version.
*Check:* `a_repair_of_the_role_alone_goes_to_history` (crates/dashboard/src/auto_setup/runs.rs).

### A save after a Discord call lost the race to an unrelated save.

`set_bot_actions` read the config, and after the AutoMod rule was made in Discord, committed with that version; any save in between answered 409 and the rule had no bot actions. *Avoid:* a config write that follows a side effect reads the version under the config lock in its own transaction (`store::locked`). Keep Discord calls outside that lock.

### A settings version was named in three places, each by its own number format.

The History list, its two boxes and the config-changes log line each built "v{number}". *Avoid:* a person-facing name of a settings version comes from `api.rs::VERSION_NAME` only (the UI reads the row's `name`); the number stays for routes and the database. The name is the time to the second, and a later version in the same second adds microseconds, so a server's names stay unique (test: `api::tests::versions_are_named_by_their_time`; e2e `history: a version is not named by its time`).

### A write to the permit tables without a config version came back with a rollback.

`statics 10 ?remove` deleted a Trusted Admin straight from the table, and the rescue claim added an Extra Owner the same way. Every config version keeps a `permits` copy, so a rollback rewrote the removed TA, a Permits page opened before the removal saved it back (version check passed), and History's "Diff vs current" compared two stale copies. One piece of state in two places (tables and version copy), with writers updating only one.
*Avoid:* every write to `extra_owners`, `trusted_admins`, `permits` or `permit_roles` runs in a config-version transaction: the dashboard's `store::commit` and the bot's `settings::save` take the copy from the live tables (`permits::snapshot`), and a table-only change appends a version (`store::bump`, the bot's `locked` + `append`). Read permits you write back after any Discord call (Auto Setup). Take the config lock before the first permit-table write (`store::write_permits` does): the bot's TA edit locks first, so a dashboard path that wrote rows first and locked in `commit` deadlocked with it.

### The config-change log read the new config.

A save that cleared or moved `logging.config_changes` was announced only in the new channel, so clearing it hid itself. *Avoid:* a caller that saved a version passes it to `log_change`, which then also posts to that version's predecessor's channel. Events that saved nothing post to the current channel only, or moving the log would not stop them reaching the old one.
