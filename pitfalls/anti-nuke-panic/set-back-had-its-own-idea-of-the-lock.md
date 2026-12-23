# The set-back of a changed lock had its own idea of the lock

When someone changed a locked role or channel, anti-nuke worked out the locked value again by a rule of its own. It knew nothing of hidden channels, of what a staff role got for the lock, nor that a combined lock takes only the dangerous permissions from a staff role. So a hidden channel opened again and a staff role lost its writing.

*Avoid:* the snapshot says for each role and overwrite what the lock took (`masks`, `denied`) and gave (`given`, `shown`). The lock, its resume, the set-back and the unlock all read that through `locked_role`, `locked_overwrite` and `unlocked_role`. Nobody works it out from the kind of the lock.

*Check:* `changes_to_locked_targets_are_found`; `held_as_written` in the lock tests compares the set-back value with what stands on Discord after every lock.
