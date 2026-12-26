# A test or build left files, data or a wrong password behind

When: You run builds, containers or database tests on your machine.
Do: Stage files by name. Remove containers with `docker rm -fv`. The database name ends in `_test` and its password is that of `run.sh`.
Why: Local leftovers look like part of the work.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: tests.

## Cases

### A local build folder was committed with a fix.

A test build ran with `CARGO_TARGET_DIR` set to a folder inside the repo (`target-ui16`). Only `/target` was ignored, and the fix was staged with `git add -A`, so 1,890 build files went into the commit and then to main. The trace check read the commit text, the authors and the added lines for names, but not the list of files. *Avoid:* a build folder goes outside the repo or under `target`; `/target-*/` is ignored. Stage the files by name, and before a push read `git diff --stat` of the whole range for files that do not belong.

### A wrong local test database password makes DB tests hang, not fail (2026-12-01)

Some tests call `db::connect` again with the password that `tests/e2e/run.sh` assumes for the `postgres` user. When the local test database uses another password, the first tests pass and the rest wait many minutes at connect before they fail with "password authentication failed", so the run looks stuck. A test of an untouched area fails the same way, so the cause is the setup. *Avoid:* the password in `DATABASE_URL` must match the one `run.sh` sets, and the database name must end in `_test` (or `BRIM_TEST_DB=1`). When a run is slow, run one failing test alone and read its panic first.

### The restore test left a plain copy of the database behind, and leaked rows into its log.

`restore-test.sh` removed its Postgres container with `docker rm -f`, but the image's data folder is an anonymous volume, so every run left the restored database (2FA secrets, session tokens, deleted data) unencrypted under `/var/lib/docker/volumes`. Its psql errors went to the log with DETAIL and CONTEXT lines, which quote rows. A typo in `BACKUP_AGE_RECIPIENT` made `age` fail inside the dump pipe, so no copy at all was made. *Avoid:* a throwaway container that holds data is removed with `docker rm -fv`; a log gets only psql's ERROR line; a key is checked (`age -r KEY < /dev/null`) before the dump, and a bad key falls back to the plain copy with a message.
