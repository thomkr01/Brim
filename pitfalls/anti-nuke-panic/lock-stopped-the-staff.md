# A lock stopped the staff and hid the door

A lock took writing from @everyone, and staff whose role has no Send Messages of its own wrote through @everyone: they could not write in the locked server. In a locked channel the deny of @everyone and of the main roles reached them too. The blind lock kept the verification channel open only when it had an allow for @everyone; one that was visible through the server permissions went away, and new members ran out of time.

*Avoid:* what a role can do is @everyone's permissions together with its own. Before a step takes something from @everyone, name who must keep it and give it to them first: staff roles (`Snapshot::given`, `show_staff`) and @everyone in the verification channel (`Snapshot::shown`). All of it is in the snapshot, so the unlock takes it back. A second rule for who is locked is wrong at the next change: panic asks `lockdown::locked_roles` too.

*Check:* `staff_keep_writing_while_everyone_is_locked`, `locks_leave_staff_writing_and_the_server_as_it_was` (every role and overwrite as before, with two locks at once) and `a_cut_lock_goes_on_and_is_undone_exactly`.
