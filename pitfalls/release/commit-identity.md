# A commit carried a wrong name or a signature

When: You commit, rebase or cherry-pick, or set the git identity.
Do: Set name and email as fixed text and `commit.gpgsign false` before the first commit. Read `git log --format='%an <%ae> %cn <%ce>'` before a push.
Why: A lookup failed and its error text became the value; a rebase makes the commits again.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: CI and release.

## Cases

### A rebase or cherry-pick signed the commits again

Commits made with `commit.gpgsign=false` on the command line were unsigned. A later rebase or cherry-pick wrote new commits and signed them, because that flag was not set for those commands. A branch with signed commits reached GitHub. *Avoid:* set `git config commit.gpgsign false` in the repo before any rebase, cherry-pick or merge. Before a push, check `git cat-file commit <hash>` of each new commit for a `gpgsig` line. Main must never get a signed commit.

### An identity value from a failed lookup went into a commit: A commit author email held an error text.

**A commit author email held an error text.** The email was read from a lookup that failed, and the failure text was stored as the value. It showed in the author and committer of a pushed commit and pointed to a tool. *Avoid:* set the author name and email as fixed literal values in the repo config, never from a command or an API call. Before every push, print `git log --format='%an <%ae> | %cn <%ce>'` for each commit to be pushed and read it. A wrong value in a pushed commit is not fixed by a new push: the commit stays public on its branch until the branch is deleted.
