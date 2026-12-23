# An outage used up the tries of an unlock

The scheduler counted each call that Discord did not answer as a failed try, and `lift` counted it as a refusal. After about 21 minutes the timed unlock, the end of panic mode and the `finish` job were given up, and the saved permissions were deleted: members stayed muted for good. The invite pause and #server-locked were not kept at all after a failed unlock.

*Avoid:* work that puts something back is given up only for a refusal. `scheduler::lifts` names the jobs that an outage never ends, and `lift` counts only what Discord refused. All that an unlock could not put back goes into `left_of`, `is_empty` and `take_over`: a new field of `Snapshot` that the unlock undoes must be in all three.

*Check:* `an_outage_never_ends_an_unlock`, `an_unlock_tries_the_invites_and_the_notice_again`.
