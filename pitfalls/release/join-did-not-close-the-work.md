# A landing left a branch or a pull request open

When: You join work branches, change a landed text, or change the pull request workflow.
Do: Carry the commits word for word. A change goes on the work branch first as a new commit. Compare from the base of the pull request. The text has one heading per commit.
Why: The workflow finds landed work by its exact commits and texts.
Check: none, because a join is made by hand. Compare its commits with those of the work branches.
Seen: CI and release.

## Cases

### A landed branch stayed behind when the join changed its work.

The workflow deletes a branch only when every commit on it is on main with the same title, files and changed lines. A join that folds a fix into a commit (or edits a text) leaves the branch kept, and it would stay for good. *Avoid:* a change goes on the work branch first as a new commit, and the join carries commits word for word; `land-check.sh` refuses a landing when a branch has work in the head that is not all there or changed. An old branch kept this way is named in the workflow log and deleted once by the coordinator's cleanup list.

### A rebuilt join left the pull request of the first join open.

The landing workflow matched the commits of an open pull request against the commits main got since the merge base of the two. The first join and the rebuilt join shared their first seven commits by hash, so these were before the merge base and did not count, and the first pull request was named "not all of its commits are on main". *Avoid:* the workflow compares from the base of the pull request (`.base.sha`), so a commit that the pull request shares by hash with main counts too. *Check:* the after-landing log names each closed pull request; a rebuilt join whose first pull request stays open shows as "Left #N open".

### Four pull requests stayed open after their work landed.

`close-landed` matched a pull request commit to a main commit by author time plus the full text. A join that rewrote the texts (and so the author times) matched none, and the job skipped them without a word. *Avoid:* a join carries the work commits word for word, so the text is approved before the first push of a work branch and never changed in a join; a change goes to the work branch first. The gate `land-check.sh` runs the same match against the head before main moves and refuses a changed text or a pull request left half open. The workflow now matches by title among the commits since the pull request branched and logs a pull request it leaves open.

### The text of a join's pull request did not say which text belongs to which commit, and it kept the commits of the first push.

The open job wrote the text once, as a list of bold titles, and skipped the pull request on every later push. A reader could not find the commit of a text, and commits pushed later were missing. *Avoid:* the text has one heading per commit with its short hash and title, then that commit's own text word for word; every push to the join branch writes it again. `workflow_run` runs this file as it is on main, so a change of the workflow works only from the landing that brings it to main.
