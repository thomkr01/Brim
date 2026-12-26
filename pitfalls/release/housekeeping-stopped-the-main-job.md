# A clean-up step or one failed item stopped the whole run

When: A script or workflow has a clean-up step, a trap, or a list of items.
Do: End a clean-up with `|| true` or `continue-on-error`. One failed item is tried again alone. Do not call a function that sets state inside `$( )`.
Why: The shell treats each failed line in the same way.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: CI and release.

## Cases

### A clean-up step in an EXIT trap failed the test.

With `set -e`, a `docker volume rm` of a volume that was already gone ended the trap with status 1, after the test printed PASS. *Avoid:* every clean-up step in a trap ends in `|| true`.

### A failed cleanup of old image versions blocked every new image.

The `delete-package-versions` step in each image job failed with "delete version API failed. Package not found" after it had deleted some old versions (most likely a child manifest GHCR had already removed with its index, left from builds before `provenance: false`). The updater job failed, the matrix cancelled the other three, `latest` was skipped, and the Update button had nothing new for hours. *Avoid:* housekeeping steps in the Images workflow run with `continue-on-error: true`; only build, push, attest and the `latest` move may fail a run. After a merge, check the Images run's jobs, not only that `latest` has not moved yet.

### A shell function called in `$( )` lost the state it set.

`why=$(move_files ...)` ran the function in a subshell, so `MOVED` was empty and the rollback left the folder on the new commit. *Avoid:* call a function that sets state directly and send its message to a file. *Check:* the rollback case of `tests/e2e/updater.sh` reads the folder's commit and `release.txt`.

### One Discord 502 left the emoji set half replaced.

The old upload tool deleted an emoji, then created it, and retried only 429. One 502 on a create stopped the run after some emojis were new and one was deleted. *Avoid:* a failure of one item must not stop the run, and a failed item is tried again by itself. The bot's `app_emojis::sync` does each emoji on its own, notes the failed ones (Overview row) and runs again an hour later; Discord's rate limits are waited out by its client.
