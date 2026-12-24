# A browser test passed alone and failed after the other checks

The command window check added its command list with `on conflict do nothing`. It passed alone on a fresh database. In `run.sh` an earlier seed had made the `bot_previews` row, so the list was never added. A local script that called the scripts one by one left out that seed, so it showed other failures than CI.

*Avoid:* a seed for a row that other steps also write merges into it (`do update set ... || excluded...`). For a local run of a browser check, use `tests/e2e/run.sh`, not a copy of some of its steps.
*Check:* `tests/e2e/run.sh` on a fresh database before the push.
