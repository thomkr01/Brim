# Checks ran twice for one commit, or were skipped where they count

When: You change when a workflow runs, or what may be skipped.
Do: One run per commit: a push run for this repository, `fork-ci.yml` for forks. A `join/*` head carries its own e2e result. A tag uses the jobs that passed on the commit (`proved`).
Why: Two events start the same workflow, and a path filter compared with the wrong commit.
Check: none, because the rules of the workflow are read by no test. Look at the list of checks of the head commit.
Seen: CI and release.

## Cases

### A flaky repeat on the tag could stop a release.

The tag run tested the commit again, though the join had already passed every job on that same commit. A fail of the repeat alone (a slow runner, for example) stopped the images. *Avoid:* the `proved` job runs on a push to `main` and on a tag. It lists the jobs that already passed on the commit, and those jobs do not run again. The `images.yml` gate takes a skipped `e2e` or `e2e-updater` as passed only when a run of that job passed on the same commit before. *Check:* the gate reads the check runs of the commit and stops the release when neither the tag run nor an earlier run passed.

### A landing showed 29 checks for one change.

One commit got three CI runs: the work branch push, the join push and a `pull_request` run when the landing's pull request opened. The `pull_request` run skipped all nine jobs by their `if`, but each skipped job still showed as a line. The push to `main` then ran `check`, `clippy`, `supply-chain` and `dashboard-ui` a third time on a commit that the join had already tested (about 9 runner minutes, no new result). *Avoid:* a pull request from this repository starts no CI run: `pull_request` is only in `fork-ci.yml`, which calls `ci.yml` for a fork and stops at one job `if` otherwise. On a push to `main`, the `proved` job reads the commit's check runs and the four test jobs run only when one of them has no green run on that commit. *Check:* a push to `main` of a commit with no green `check` runs every job (the `proved` step names the missing job in its log).

### Every push to a PR branch ran the whole CI twice.

`ci.yml` had `push:` with no branch filter plus `pull_request:`, so each commit on a PR branch started every job (check, supply-chain, dashboard-ui, e2e, about 20 minutes) once per trigger. *Avoid:* `push` is limited to `branches: [main]` (the Images workflow still follows main's CI run); the PR gets its four required checks from `pull_request` under the same job names. A new workflow with both triggers needs the same filter. A branch with no PR gets no CI.

### The last push of a join showed e2e as skipped.

The `changes` job compared a push with the previous push, so a late push with only test changes skipped e2e although the join changed the dashboard. *Avoid:* on a `join/*` branch the comparison is with main, so the head that lands carries its own e2e result; `land-check.sh` refuses a join that touches the dashboard and has no green e2e on its head.
