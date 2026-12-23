# A failed lock job locked the server again after staff unlocked it

A lock that Discord cut off had two owners: its own `finish` job and the next try of the job that asked for it. `finish` completed the lock, staff unlocked the server, and then the next try found no lock and made a new one. In the same way the time of a raid went on a cut off lock that staff had made without an end.

*Avoid:* once the state of a piece of work is saved, one job owns the rest. A job that locks calls `lock_job`: it is done when its snapshot is saved, or when it meets a lock that is cut off. The timer is saved in the same transaction as the snapshot, and a caller's time never goes on a lock that this caller did not make.

*Check:* `a_lock_job_that_failed_halfway_never_locks_again`, `a_raid_gives_no_end_to_the_lock_of_staff`.
