# What the Staff role is and is not

When: You change the Staff role or where staff roles are read.
Do: Only `staff_role.rs` writes its row. It opens staff channels beside the permit roles and is not a member list group. Switching it off first gives View to the permit roles.
Why: It looks like a permit role and is not one.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: permits.

## Cases

### Do not replace the permit role overwrites with the Staff role.

A deleted Staff role (a nuke action) would lock every staff member out of the logs during the attack. *Avoid:* the Staff role opens a Staff channel next to the permit roles (`Ctx::staff_role` in Channel Setup, `all_staff_roles` for the Logs and Staff categories), never an Admins or Owner channel. Off takes its overwrites first, then the row, then the role, so no step closes a channel to staff.

### Off locked staff out where only the Staff role opened a channel.

Members can hold a permit by user ID with no permit role, so the delete left no role with View. *Avoid:* off gives View to the live permit staff roles first, and refuses when the role opens a channel and no such role exists. Off takes the draft lock alone, and Auto Setup holds it shared over its channel steps, so neither writes the Staff role's overwrites while the other runs.

### The optional Staff role: A rollback would have turned the Staff role off with no channel steps.

- **A rollback would have turned the Staff role off with no channel steps.** `store::write_levels` deleted every `level_roles` row and wrote back only Trusted Admin and Owner, so a rollback or Auto Setup run dropped the `staff` row, and Brim took the role from everyone while its channel overwrites stayed. *Avoid:* only `staff_role.rs` writes the `staff` row (on, off, and the Overview Fix); `write_levels` keeps it, and the rollback's owner check compares the levels without it. A new level that has steps of its own gets its own route, not a key in `permits.levels`.

### The Staff role is no member list group.

`all_staff_roles` holds it (security score, anti-nuke Mention @everyone rule); the hoist pass and its Overview row read `grouped_staff_roles`, which leaves it out.
