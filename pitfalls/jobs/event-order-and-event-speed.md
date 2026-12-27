# Events came in another order, or waited for side work

When: You handle a gateway event, or two events that belong together.
Do: Do not depend on the order of two events. Key a member's state by `joined_at`. Send logs in their own task. Heavy work goes off the async threads.
Why: Events run at the same time.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: jobs.

## Cases

### A gateway event and its audit entry run in their own tasks.

The ticket-category exemption read the category that the `ChannelCreate` task stores. When the audit task ran first, the lookup missed and a ticket bot's channels counted towards its limit.
*Avoid:* do not rely on the order of two events. `note_parent` stores every channel (also "no category"), so a miss means "not seen yet", and `parent_of` waits up to 0.5 s for it.

### A reaction was taken back before its role was given.

The remove event looked for the pick that the queued add job had not written yet, and dropped the removal. The member kept the role with no reaction. *Avoid:* queue the removal and read the pick in the worker, which runs one server's jobs in order. *Check:* `a_reaction_taken_back_at_once_leaves_no_role`.

### Join-time steps race each other.

A `MemberUpdate` (verification, another bot, the bot's own role adds) can run before or alongside the `MemberAdd` task, and a late update can come from the membership before. Saving roles "per user id" would let it overwrite the saved roles before the rejoin reads them.
*Avoid:* key per-member state by membership: `member_roles` rows carry `joined_at`, an update writes only when its `joined_at` matches the row, and the rejoin claims the older row in one statement (`sticky::claim`), so a replayed `MemberAdd` gets nothing.

### The captcha was drawn on the async threads.

`new_captcha` takes milliseconds of CPU (about 40 ms in a debug build); a raid's Verify clicks stalled event handling. Call `verify::draw_captcha`, which uses `spawn_blocking`.
