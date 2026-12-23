# A new gateway session is like a restart

The checks of joins that Brim missed ran once per process. When Discord does not resume a session, it sends nothing of the gap again, so the joins of that time were never checked while the process ran on.
*Avoid:* work that catches up after a restart runs for a new session too. `gap::Watch` reads each shard's events and names the start of the gap; a resume brings its events again and needs only the time.
*Check:* `a_new_session_names_the_gap`, `a_new_session_looks_at_the_joins_of_the_gap`.
