# A database rule could be switched off by every role

When: A trigger has a way to be skipped.
Do: The skip needs a proof that only the owner role can write.
Why: A session setting is open to all.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP.

## Cases

### Any role could switch the erasure log off for its own deletes.

`note_erasure` and `log_erasure` skipped logging whenever the setting `brim.erasing` (before: `tommybot.erasing`) was `on`, and any session may set a custom setting, so the dashboard's role could `SET LOCAL brim.erasing = on` and delete Extra Owners, permits, a rescue key or 2FA without a log line; a later restore brought them back. Root cause: a setting says nothing about who set it. *Avoid:* a skip that only the owner may grant needs a proof only the owner can write. Migration 4056: `purge_guild` and `restore_erasures` call `brim_owner.erasing_on`, which writes the transaction id (and its start time, so a row restored from another database cannot match) into `brim_owner.erasing`, a schema no other role may use (not `public`: an older image grants every table there again); `brim_owner.erasing(guild)` checks flag AND row, and the row names the purged server (NULL only for a restore): the dashboard may call `purge_guild` itself, and the log triggers are deferred to commit, so a purge of an unused server id in the same transaction would otherwise hide its other deletes. Postgres 16 already refuses a non-superuser role to keep the flag as its own `ALTER ROLE ... SET` default, but a role can keep other defaults (the MCP role could turn its read-only default off): `db::set_dashboard_role` and `set_mcp_password` clear them (`RESET ALL`, also per database) at every start. No other function reads a session setting for a decision.
