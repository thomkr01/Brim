# A release needed a hand step on the server

When: A change needs a command, a cron line, a file mode or an env line on the server.
Do: Build the step into the updater, the bot or the image. Commit scripts with mode 755. Let a step that can fail note itself (`db_backup_status`).
Why: The release worked only for a person who read the notes.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: CI and release.

## Cases

### A backup that runs outside Brim can fail without anyone seeing it

The daily database backup and its off-site copy run from the host's cron, so Brim could not tell a failed upload, an unencrypted copy or a dead cron line from a good run; cron mail was the only sign. *Avoid:* `scripts/backup.sh` notes every run in `db_backup_status` (migration 4196) from its EXIT trap, so a failure notes itself too, and the Overview row `db_backup_offsite` warns after 36 hours without a good off-site copy. The off-site time is noted only after `rclone copy` succeeds and `rclone lsf` lists today's file. The bot and dashboard roles have no write on the table (a bug there could show a failed backup as fine), the row holds only times and fixed words (no bucket, key or error text), and `restore-sql.sh` clears it (a restored dump holds an older note that must not read as fresh). A change to the script's exits keeps `problem` right on each path: check `bash scripts/backup.sh` paths by reading the trap, and run shellcheck. The check that catches a wrong row logic is the unit test `the_database_backup_row_says_what_is_wrong_in_plain_words`; the grants are in `bot_role_has_rows_only` and `dashboard_role_has_rows_only`.

### A changed emoji needed two hand commands on the server.

The PNGs were drawn only by a Playwright container on the server, and the bot and the dashboard read the emoji ids once at start, so every icon change needed an upload and a restart by hand. *Avoid:* the PNGs are drawn when the icon changes (`node tools/emojis.mjs png`) and go into the bot binary; the bot uploads a new or changed one at start and the dashboard loads the new ids on `NOTIFY app_emojis`. *Check:* the test `every_icon_has_its_current_png` fails when an icon has no PNG or its PNG is older than the SVG.

### A compose or updater change needed the server command after every such release.

The updater mounted the Brim folder read-only and never replaced itself, so a release that changed `docker-compose.yml`, `scripts/updater.sh` or the updater image reached the server only by hand. *Avoid:* the updater moves the folder to the commit the signed images name, makes missing random keys, and puts the new updater in its own place with a fallback to the old one. *Check:* `tests/e2e/updater.sh` (folder move and rollback, hand change refused, keys, old volume, swap and swap back).

### No logs without `RUST_LOG=info`.

The bot prints nothing useful at the default level. *Avoid:* `live.sh` and compose set it.

### The backup scripts were not executable.

`backup.sh` and `restore-test.sh` had mode 644, so the crontab lines in DEPLOY.md (`~/tommybot/scripts/backup.sh`) failed with "Permission denied" and no dump was made. *Avoid:* a script DEPLOY.md runs by its path is committed with mode 755 (`git ls-files -s scripts` shows 100755).

### The daily backup needed a cron line by hand.

The backup ran only from a crontab line the owner added over ssh, outside Brim, and a missing line was seen only as a late Overview row. *Avoid:* the updater runs `scripts/backup.sh` once a day (`backup_tick`) and writes the folder paths into `.env` (`host_paths`). It mounts the folders at their host paths, because `backup.sh` hands these paths to Docker; a path that differs inside and outside the container would mount an empty folder. A start in another way does nothing while the mark `.timer` is fresh, so an old cron line does not run the backup twice. *Check:* the case "daily backup timer" in `tests/e2e/updater.sh` (started once a day, files the owner's, a cron start skipped, `host_paths` keeps a set value).

### The updater does not update itself.

*Avoid:* a change to `docker-compose.yml` or the updater needs `git pull && docker compose up -d` on the VPS once.
