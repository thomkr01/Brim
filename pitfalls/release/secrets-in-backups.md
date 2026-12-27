# A backup or script exposed secrets

When: A script writes a backup or reads `.env`.
Do: Set `umask 077`, read the named keys as text and never run `.env` as shell code. A trap removes temporary files.
Why: Default rights are open to all users of the machine.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: CI and release.

## Cases

### A dump cut off by a restart stayed, as plain text.

A restart during the dump before an update left `pre-update-N.sql.gz.tmp` in `/backups`, plain also with a backup key, and keep-three counted it, so a good dump was deleted. *Avoid:* the updater removes `/backups/pre-update-*.tmp` when it starts. `tests/e2e/updater.sh` starts it beside such a file.

### The backup was world-readable and ran `.env` as shell code.

`backup.sh` wrote the dump (2FA secrets, session tokens) with mode 644, sourced `.env` (a value with spaces, `&` or `$(` broke the script or ran code), left `*.tmp` files after a failed dump, and `rclone delete` removed every file older than 30 days on the remote, not only dumps. *Avoid:* `umask 077`; read only `BACKUP_DIR`, `RCLONE_REMOTE` and `RCLONE_CONFIG_DIR` from `.env` as text; a trap removes the temp file; the remote delete has `--include '*.sql.gz'`.
