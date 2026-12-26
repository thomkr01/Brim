# A migration worked only on one kind of server

When: You write a migration.
Do: Take the number that you were given. Name only roles that it makes itself. Make things outside the schema again at each start. After a new file, `touch crates/core/src/db.rs`.
Why: It was tried on a database that already had the missing part.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: database.

## Cases

### A new migration file was not picked up.

`sqlx::migrate!` embeds the migrations at compile time, and adding a file does not make cargo rebuild `brim-core`; tests fail with "relation mcp_... does not exist". *Avoid:* after adding a migration, `touch crates/core/src/db.rs` before testing (CI builds clean). The same happens after `git merge` brings in a changed `RaidCfg`: touch `crates/automod/src/join.rs`. If a test fails right after a merge on code you did not touch, touch the changed crate's file and run it again before you debug.

### A new migration named a role that only an old server has.

Migration 4180 granted to `tommybot_mcp`. Migration 2700 made that role, but a server moved to the Brim names had renamed it to `brim_mcp`, so the grant failed with "role does not exist", the `migrate` step stopped and the bot, dashboard and MCP server did not start (v2.0.1, 2026-12-10). The checks missed it because every test and CI database is new: migration 2700 makes the old role there. *Avoid:* a migration names a role only when it makes it first (or it is `brim` itself); grants to the MCP, bot and dashboard roles belong to `set_mcp_password`, `set_bot_role` and `set_dashboard_role`. An applied migration may not change (checksum), so a fault found after release is fixed in `db::connect` (`ensure_old_mcp_role`, before the migrations). `migration_4180_runs_on_a_server_without_the_old_mcp_role` builds an old server's state (old role renamed away, migration not run). A new migration with a role name gets a test of the same kind.

### A restore into a new Postgres stopped on the MCP role.

`pg_dump` writes the grants to `tommybot_mcp` but not the role or its `ALTER ROLE ... SET`, so `restore-test.sh` (`ON_ERROR_STOP=1`) failed, and a real restore lost the read-only setting; the migration that makes the role never runs again. *Avoid:* anything a migration makes outside the schema (roles, role settings) is made again by `db::set_mcp_password` on every start with `MCP_DB_PASSWORD` set (settings and connection limit too), and a restore creates the role first. restore-test.sh runs the exact DEPLOY.md restore (schema replaced in one transaction) and checks the role's grants.

### Role names written into SQL broke with the rename.

Migrations 4035 and 4043 compared `current_user` with the literal `'tommybot_dashboard'`, and every MCP grant named `tommybot_mcp`, so a server on the Brim names (`brim_dashboard`, `brim_mcp`) would have lost the dashboard's row limits and the MCP role all its views. Root cause: the role name was a constant in SQL, the code and the compose file at once. *Avoid:* the code uses the Brim names only, and `db::connect` stops at start on a login under the old names (before any migration or role change), the bot grants the MCP views at start (`set_mcp_password`), and SQL that must know the dashboard's role names both (migration 4056). A new check on the dashboard's role in SQL names both names.

### Two PRs used the same migration number.

Git merges them without a conflict, then sqlx fails every test with "duplicate key _sqlx_migrations_pkey". Two merged PRs that each added `4049_*.sql` also stopped every start: a fresh database failed on the second insert into `_sqlx_migrations`, and a database that had one refused to start ("previously applied but has been modified"). *Avoid:* parallel work gets its own number range; the coordinator gives each builder its number; before merging several PRs and after rebasing on main, `ls crates/core/migrations` and look for duplicate prefixes. A test fails on two files with one number (`db::tests::migration_numbers_are_unique`).
