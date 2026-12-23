# A lock judged a join from before it

The joins that Brim missed run through every join step later. The join lock was read as it was at that time, so a member who joined before staff locked the server was kicked or banned by a lock that was not there yet.

*Avoid:* a step that runs late asks for the state at the time of the event. `lockdown::join_lock` takes the time of a missed join: the lock counts when it was on then, or when the raid it was made in had begun.

*Check:* `a_later_join_lock_does_not_judge_an_earlier_join`.
