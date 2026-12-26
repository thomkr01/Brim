# A permit sync stopped, was too slow or was not started

When: You change permits, ranks or permit roles.
Do: One role that fails does not stop the rest. Read only the members that are named. Each field that a reader depends on queues `permit_sync`. Keep role rows after a role is deleted.
Why: The sync was written for a small server.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: permits.

## Cases

### A permit's rank decides who gets the Staff role, but a rank change queued no sync.

`store::held` compared names, roles and members only. *Avoid:* the rank is in `held`. When a new reader depends on a permit field, check that a change to that field queues `permit_sync`.

### Enforce permits stopped at the first role it could not remove.

The loop used `?` on each removal, so one 5xx left the other dangerous roles on with no log. *Avoid:* a loop over independent items logs a failed one and goes on; the log names what was not removed (`outcome`).

### Permit role rows outlived their Discord role.

Admins and Moderators each listed an old and a new role id, the old pair deleted. Auto Setup and the Overview Fix never make permit roles; a person deleting one by hand, or a restore that was not relinked, leaves the row. *Avoid:* do not drop the row when the role is deleted, because an anti-nuke restore makes the role again with a new id and `relink` needs the old row to point it there. `deadroles::sweep` (hourly, in `data_purge::purge_left`) starts `permit_roles.missing_since` (migration 4049) when it sees the role missing, clears it when the role is back, and drops the row after `DEAD_ROLE_DAYS` (7, one constant). Readers skip missing roles at once (`tickets::live_roles`, also the `ticket config` view). A saved permits copy from the dashboard rewrites the rows and so restarts the clock (a server that saves permits every week never drops a dead row; harmless, readers skip it). `relink` clears `missing_since` when it points a row at the restored role, or a sweep that read the roles just before the restore could drop the fixed row. A backup loaded more than 7 days after the role was deleted finds no row to relink: the permit has no role until staff set one. Not done: stored config lists (`tickets.ping_roles`, panel `ping_roles`, feed `ping_role`) keep a dead id until edited, readers skip it; `level_roles` rows are not swept (the owner sync would have to make the role again first).

### Permit sync paged every member after each save and at each start

`permit_sync::sync` listed all members (100 requests for 100,000) to find who holds a permit role without being listed. *Avoid:* `lean` looks up only the named ids (listed, level members, `permit_strip` ids that a delete trigger fills when a list loses someone), compares each permit role's holder count (`role_member_counts`) with the holders found, then reads the audit log since `permit_audit_seen`, then pages the members only up to the last missing holder, skipping those already looked up. `walk` stays for a server never paged, a server where paging is cheaper, and the one-time move to user ids. Never repeat work that is checked: a failure inside `lean` fails the job to retry, it does not start `walk`. The count is the safety net: a missed audit entry never hides a holder, it only costs paging.

### The first permit migration ran one query per member under the config lock.

`migrate_members` ran a SELECT per member inside `settings::locked`, so on a big server every config save waited. *Avoid:* read the permit roles once and query only members who hold one. Keep work under `settings::locked` small.
