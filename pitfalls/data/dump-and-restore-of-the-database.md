# A database restore failed half way or brought deleted data back

When: You change the update dump, the backup or restore of the database, or the clean-up of old images.
Do: Use the server's own `pg_dump`. Leave an `erasure_log` line for each deletion so a restore can repeat it. Keep dumps private. Prune old images by script.
Why: A restore was thought of as only a copy back.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: database.

## Cases

### A restore brought back deleted servers and revoked grants, and dumps left the server readable.

A restore replaced the whole database with the dump, so every server purged and every Extra Owner, Trusted Admin, permit holder, rescue key, dashboard 2FA and MCP token removed after the dump came back; the off-site copy was a plain gzip; its rclone image was pinned by tag only; the same rclone key could delete every off-site copy. *Avoid:* a grant or server removal leaves an `erasure_log` line (migration 4035, deferred constraint triggers, so a delete-and-insert in one transaction such as a permits save logs nothing), and `scripts/restore.sh` carries the live log into the restored database and calls `restore_erasures`. A new table that holds a grant gets the trigger in that migration's list. Every daily dump, the 7 local copies too (and the updater's `pre-update` dumps, which keep the newest three and none older than 30 days), is age-encrypted to `BACKUP_AGE_RECIPIENT` and the private key never sits on the server, so anything unattended that reads a dump (the monthly restore test) runs on the plain dump inside `backup.sh` before it is encrypted; the backup key has no delete right and the bucket's object lock keeps copies 30 days; images that scripts run come from `docker-compose.yml`, pinned by digest when they get a credential, so Dependabot updates them.

### A restore test run by hand read another folder.

`restore-test.sh` took `BACKUP_DIR` only from the environment, so with another folder in `.env` it passed on an old dump in `~/brim-backups`. *Avoid:* every backup script reads the value from `.env` when the environment has none. Test: none, checked with a run by hand.

### An update could not be undone with its migrations, and a restore could half drop the database.

The updater took no dump before the new image ran its migrations, so a rollback restored only the old images (not, for example, the column migration 3989 dropped). The DEPLOY.md restore piped into psql with no stop on error and no transaction, after the dump's DROPs. With a pinned tag the update's `up -d` kept the old container, whose restart count failed the health check. *Avoid:* the updater dumps with the server's own `pg_dump` (a newer pg_dump writes settings an older server refuses) into `./pre-update`, after the pull and the same-version check, so a run that changes nothing never rotates out the dump from before a migration. It stops before any restart when `/backups` is not a mount (new image, old compose file), when free space is under twice the database, or when the dump fails or passes its timeout (run inside the container, so it stops pg_dump itself). A restore checks the file (`gunzip -t`), drops and makes `public` again, and runs in `--single-transaction` with `ON_ERROR_STOP=1`; the bot starts only after it succeeded (`&&`). Every `up -d` the updater health checks uses `--force-recreate`.

### Images pulled by digest were never pruned.

The update pulls by digest, and `docker image prune -f` keeps an image that has a repository name and the tag `<none>`, so each update left four images (about 1 GB). *Avoid:* clean with `scripts/clean-images.sh` after `up`; it removes only untagged Brim images, and Docker keeps any that a container uses or that carry a tag (`:latest`, `:rollback`).
