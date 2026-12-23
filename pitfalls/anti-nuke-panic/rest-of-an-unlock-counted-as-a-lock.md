# The rest of a refused unlock counted as a lock

An unlock that Discord partly refused kept the rest in the snapshot, with its kind. For about 15 minutes everything that reads the kind saw a lock: joins were still kicked or banned, and a new raid lock was refused. The later try named only the kind, so it would also have lifted a new lock.

*Avoid:* a record that changes its meaning says so. `Snapshot::is_left` is true for the rest of an unlock; `holding`, `join_lock` and the anti-nuke set-back leave it out. A new lock takes over the saved values of what it changes (`Snapshot::take_over`) in the same database step, and the later try (`unlock_left`) touches only a rest.

*Check:* `a_new_lock_after_a_refused_unlock_is_whole`, `a_new_lock_takes_over_the_rest_of_a_refused_unlock`.
