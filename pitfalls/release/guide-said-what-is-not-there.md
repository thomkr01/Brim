# A guide or example named something that does not exist

When: You write a name, a menu, a command, SQL or an env variable in DEPLOY.md, README or `.env.example`.
Do: Look the name up in the code or the page. Run each SQL block on a migrated database. A new env variable goes in `.env.example` and compose.
Why: The text was written from memory.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: CI and release.

## Cases

### DEPLOY.md named a menu that does not exist.

It said **MCP** in the top bar; the link is **MCP tokens** in the account menu. *Avoid:* when a guide names a button or menu, check its label and place in `crates/dashboard/ui/src/main.rs` (header) or the page itself. After a rename, grep every .md, CHANGELOG and README included, for the old label (a rename missed "new MCP page" in CHANGELOG.md).

### Docs and config said what the code does not do.

Cargo.toml named a licence with no LICENSE file, compose did not pass `PHISHING_LIST_URL`, `NSFW_LIST_URL` and `NSFW_THREADS`, `METRICS_ADDR` did nothing under Docker, the CHANGELOG named Postgres 18 for the database, an unused workspace dependency stayed, and the invite feature carried the name of another Discord bot (now Invite Tracking). *Avoid:* a new env variable goes into `.env.example` and, if the container reads it, `docker-compose.yml`; check a feature name against existing bot products first.

### The stolen-account SQL in DEPLOY.md used `now` without brackets.

In "Stolen Discord account", step 2 set `revoked_at = now`. Postgres reads `now` as a column name, so the statement failed. The whole `-c` string is one transaction, so all six statements rolled back and no session, token or 2FA entry was removed. The steps are for an emergency and nobody had run them. Root cause: doc SQL was never run. *Avoid:* run each SQL block of DEPLOY.md against a database with the migrations applied (fill in `<your id>`) before you commit it. The function call is `now()`.
