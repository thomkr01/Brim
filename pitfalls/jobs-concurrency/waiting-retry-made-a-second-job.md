# A job that waited for its retry did not count as pending

`locked_until` holds two things: the lease of a running job and the wait of a failed one. `enqueue_once` read both as "running" and made a second job, so the same work ran twice. A person who fixed the cause and saved also waited up to 15 minutes for the retry, or its saved place let it skip the members before that place.
*Avoid:* `scheduled_jobs.waiting` is true only between a failed try and the next claim. A new ask takes over the waiting job: from its first page, with all its tries, at the earlier of the two times. A query that asks "is it running" uses `NOT waiting` too.
*Check:* `a_waiting_retry_is_the_pending_job`.
