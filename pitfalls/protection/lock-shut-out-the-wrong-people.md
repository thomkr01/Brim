# A lock or setup hid a channel from Brim, staff or members it needs

When: A step denies something to @everyone or a main role, or writes to a category.
Do: Work out what each side has with all its roles together. First allow Brim, staff and the verification channel, then deny. Write a synced channel again after its category.
Why: A deny for all also hits those who had access through @everyone only.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server, joins and verification, panic mode and lockdown.

## Cases

### A lock silenced staff who wrote through the members' role

The lock gave a staff role back only what it took from @everyone. After the setup @everyone has nothing: staff see and write through the members' role that they wear too. So each lock of the server, of one channel or with hidden channels stopped every staff member without Administrator.

*Avoid:* what staff had is @everyone, the main roles and their own role together, with the overwrites of the channel (`There::staff_may`). Writing comes back on the staff role itself. View Channel of the main role comes back there only when that opens no channel they did not see, else channel by channel (`hide_allowed`).

*Check:* `every_lock_holds_on_every_kind_of_server` runs every lock on every kind of server and compares what each kind of person can do. A test world that was made before a setup change proves nothing about a server after it: put the setup's own result in the table.

### A lock stopped the staff and hid the door

A lock took writing from @everyone, and staff whose role has no Send Messages of its own wrote through @everyone: they could not write in the locked server. In a locked channel the deny of @everyone and of the main roles reached them too. The blind lock kept the verification channel open only when it had an allow for @everyone; one that was visible through the server permissions went away, and new members ran out of time.

*Avoid:* what a role can do is @everyone's permissions together with its own. Before a step takes something from @everyone, name who must keep it and give it to them first: staff roles (`Snapshot::given`, `show_staff`) and @everyone in the verification channel (`Snapshot::shown`). All of it is in the snapshot, so the unlock takes it back. A second rule for who is locked is wrong at the next change: panic asks `lockdown::locked_roles` too.

*Check:* `staff_keep_writing_while_everyone_is_locked`, `locks_leave_staff_writing_and_the_server_as_it_was` (every role and overwrite as before, with two locks at once) and `a_cut_lock_goes_on_and_is_undone_exactly`.

### A Muted role left the channels open to everyone

A channel with an entry for a role that is not Brim's counted as one with its own access, so setup did not close it. Most servers have a Muted role with such an entry in each channel, and all of them stayed open to people who did not verify.

*Avoid:* an entry that only denies lets nobody in, so it is no access of its own. The exception is a role that may not see the channel: the allow of the main role beats the deny of another role, so that channel stays as it is. Name each channel that stays open.

*Check:* the test `a_muted_role_leaves_no_channel_open`.

### A write to a category hid the verification channel in it

Discord calls a channel synced when it has the same overwrites as its category, and it changes them with each change of the category. A lock with hidden channels left the verification channel alone because it had an allow for @everyone, and then denied @everyone the sight of its category: the channel was hidden too, and new members ran out of time.

*Avoid:* before a write to a category, ask which synced channel must stay different. Write that channel after its category, with every overwrite that the category gets in the saved state, or the unlock leaves some behind (`There::synced`, `hide_allowed`). When a category write is tried again, the channel is written again after it (`on_door`).

*Check:* the servers of `every_lock_holds_on_every_kind_of_server` have the verification channel in a synced category, made before or after it. The test Discord changes synced channels too.

### Brim hid a channel from itself

A lock with hidden channels denies @everyone the sight of a channel that has an allow for @everyone. A Brim without Administrator is stopped by that deny too, and Discord lets nobody change a channel that they cannot see: the unlock was refused and the channel stayed hidden.

*Avoid:* before a deny for @everyone, or for a role that Brim wears, give Brim's own role its allow there (`hide_allowed`), and at the unlock take the denies away first and that allow last (`lift`).

*Check:* the tests of whole locks also run with a Brim without Administrator, and the test Discord refuses a change of a channel that Brim does not see.

### New members did not see the verification channel

Setup and the Overview Fix took every permission from @everyone. A verification channel the server picked itself was visible only through those permissions, so new members no longer saw it and were removed at their time limit. The check before a removal looked for the button, not for who sees it.

*Avoid:* a step that empties @everyone first gives it View Channel and Read Message History in the verification channel (`channel_access::open_door`), and stops when Discord refuses that. The check before a removal asks what the member needs, by Discord's rule: the role, the button and the sight of the channel (`verify/panel.rs::in_sight`).

*Check:* `a_picked_verification_channel_stays_open_to_new_members` (runs.rs), `a_channel_new_members_do_not_see_removes_nobody` (way_in_tests.rs).
