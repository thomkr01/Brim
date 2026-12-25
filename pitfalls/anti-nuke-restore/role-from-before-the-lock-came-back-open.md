# A role from before the lock came back open

A main role was deleted, then the server was locked, and then a restore made the role again. The lock did not know the role, so the role came back with the backup's permissions and members with it could write. `relink_roles` moved only the entries that a lock already had. A staff role that came back in the same way could not write during the lock.

*Avoid:* `relink_roles` also plans each new role that a lock does not know (`plan`), with the permissions as they are without the locks, and saves it in the snapshot before it changes the role. The unlock then gives it back.

*Check:* the test `a_role_made_again_during_a_lock_is_locked_too` (crates/bot/src/lockdown/exact_tests.rs).
