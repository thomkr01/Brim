# A failed job told staff something useless

When: You add a job kind, or change what staff read when a job fails.
Do: Give it a line in `brim_core::job_words::WORDS`: what did not happen, what to look at, what to do. "Told once" is only for work that is one whole for the server (`Words::whole`).
Why: The text was made from the job's name.
Check: the unit test on `WORDS` for a missing line; none for the sense of the words.
Seen: jobs.

## Cases

### "Told once" hid a failure that was new

Brim kept each job it gave up on, and the same work with the same cause made no second post. Brim did not see that staff had done the first one by hand (an unban in Discord, an unlock), so the next failure of that kind was hidden, and the Overview went on to show work that was done. A post that did not go out counted as told too.

*Avoid:* only work that is one whole for the server (`Words::whole`) is told once: its next good run proves that the cause is gone. What staff can do by hand takes the kept rows away where Brim sees it done: `job_words::unbanned` (the ban event, whoever lifted it), `unlocked`, `panic_ended`. A kept row holds `untold` until its post went out (`told`).

*Check:* `work_that_staff_did_by_hand_leaves_the_overview`, `a_cause_for_staff_is_told_once_and_not_tried_again`.

### A post named the job kind and pointed at a log nobody can open

"Action: `verify_grant_all`. Error: see logs. Gave up after 5 tries, do it by hand." told a server's staff nothing. Root cause: the post took the kind and the error as the code has them, and the Overview had its own list of words, which missed most kinds.
*Avoid:* a new job kind gets its line in `brim_core::job_words::WORDS`: what did not happen and what to do. The post and the Overview both read it. A text for people never says "see logs"; `http_err::why` and `scheduler::cause` answer in plain words.
*Check:* `every_job_kind_has_everyday_words` (lifecycle_tests.rs) reads every arm of the scheduler and fails on a kind without words, and on words without a kind.

### The advice asked for work that was already done

When Brim gave up on the roles after a timeout, the post told staff to give the member their roles back. One deleted role was enough for that, and the other roles were given already.
*Avoid:* the words of a job that can fail in part (`job_words`) tell staff to look at what is missing.
*Check:* none by machine: read the `Do` text of a job against each way in which it can fail in part.
