# One refused role left a lock half done

`apply` returned at the first role that failed. The other roles stayed open, and the retry of the job found the saved snapshot, took it for a lock that is on and did nothing. Only a restart finished it. The roles that a member gets back after a timeout stopped in the same way at a role that was deleted.

*Avoid:* a run of many steps goes on past one that fails and names what Discord refused (`refused_log`). A saved snapshot is no proof that the lock is on: `store::locking` tells which ones were cut off, and a new try of the same part, the job `lock` with `finish`, and the next start all finish it (`finish_cut`), from the snapshot alone (`lock_ops`).

*Check:* `one_failed_call_leaves_no_half_lock` fails each call of a lock in turn, once by a refusal and once by no answer. `one_role_that_fails_does_not_keep_the_others_from_the_member` does it for the roles after a timeout.
