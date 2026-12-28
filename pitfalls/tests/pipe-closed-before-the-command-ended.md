# A script said that a command failed, though its output was right

When: You read the output of a command through a pipe in a shell script with `pipefail`.
Do: Write `command | grep 'text' > /dev/null`, or save the output in a variable first. Keep `grep -q` for text that `printf` gives.
Why: `grep -q` stops at the first match and closes the pipe. A command that still writes then ends with an error, and `pipefail` makes the whole line fail.
Check: `tools/pipe-check.mjs` fails on `grep -q` and `head` behind a command in a script or a workflow step with `pipefail`.
Seen: CI and release, tests.

## Cases

### `tests/updater-images.sh` failed about one run in fourteen.

`docker compose config --images bot` writes one line per image, and Postgres is the first. `grep -q` closed the pipe before the next line, and the test said that the bot no longer depends on Postgres. The check of the off-site copy in `scripts/backup.sh` read the list of `rclone` in the same way.
