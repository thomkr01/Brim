# A lock waited for the jobs that were claimed before it

The light worker took protection jobs first, but only among the jobs of one claim. A server's jobs run one after the other, and its next claim comes when they are done. So a lock, a timed unlock or the end of panic mode waited for up to 50 slow jobs that were claimed a moment before it.

*Avoid:* the kinds in `jobs::PROTECT` have a worker of their own (`Lane::Protect`, `scheduler::run_protect`). An order within a claim does not help a job that comes after the claim. Raid punishments run beside each other on tasks of their own, so a lock does not wait for them.

*Check:* `protection_does_not_wait_for_the_servers_other_jobs` (job_line_tests.rs) and `protection_has_its_own_lane` (jobs.rs).
