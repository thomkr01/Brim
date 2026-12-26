# Two branches changed neighbouring lines

When: Another branch in flight changes the same file, list or notes file as you do.
Do: Leave one unchanged line between the two changes, or add a file of its own. Use no union merge.
Why: Git joins by lines.
Check: `tools/pitfalls-check.mjs` in CI job `check` refuses pitfalls outside files of their own; none for other files.
Seen: CI and release.

## Cases

### Two branches that change neighbouring lines of one file do not join cleanly.

Git sees a change on the line next to another branch's change as one conflict, so a new bullet put "on its own line" right under a bullet another branch rewrote still conflicted at the rebase. *Avoid:* when two branches in flight touch one file, put the second change at least one unchanged line away from the first, or build the second branch on top of the first. *Check:* `git merge-tree` of the two branches before saying they join cleanly.

### Two new pitfalls entries stopped a join.

Two branches each added an entry at the end of `pitfalls/ci-release.md`. The second pick conflicted, although both entries had to stay. The union merge driver was tried for the pitfalls files: it took the blank line that both entries added as one line, so the second entry stuck to the first, and in `pitfalls/tests.md` an entry went under the heading of another. *Avoid:* no union merge for text with blank lines between parts. A new entry is a file of its own in the folder of its area, so two branches never change the same pitfalls file. *Check:* `tools/pitfalls-check.mjs` in the CI job `check` refuses a new entry in an area file. `land-check.sh` compares the title, files and changed line counts of each picked commit with its branch and refuses a difference.
