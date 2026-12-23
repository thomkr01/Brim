# A write to a category hid the verification channel in it

Discord calls a channel synced when it has the same overwrites as its category, and it changes them with each change of the category. A lock with hidden channels left the verification channel alone because it had an allow for @everyone, and then denied @everyone the sight of its category: the channel was hidden too, and new members ran out of time.

*Avoid:* before a write to a category, ask which synced channel must stay different. Write that channel after its category, with every overwrite that the category gets in the saved state, or the unlock leaves some behind (`There::synced`, `hide_allowed`). When a category write is tried again, the channel is written again after it (`on_door`).

*Check:* the servers of `every_lock_holds_on_every_kind_of_server` have the verification channel in a synced category, made before or after it. The test Discord changes synced channels too.
