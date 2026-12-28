# The kind or the truth of a quarantine was guessed from other fields

When: Code asks if a member is quarantined, on join or by staff, and what they were before.
Do: Read the stored kind (`quarantines.on_join`), check on Discord that the hold still stands, and read the saved roles for the member's level.
Why: A field that happened to be empty was used as a flag.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: joins and verification.

## Cases

### "Is this held member staff" always read no for a quarantined member.

`top_permit` skips anyone in `quarantines`, so `resolve` gave no permit. A permit holder could release, or give roles to, quarantined staff whose permit came only from roles. *Avoid:* `antinuke::held_staff` reads the saved roles' permits (or the member's own permit rows once migrated) and dangerous permissions. `unquarantine`, the quarantine hold and the Raider List's release on removal all use it. Below Extra Owner, the hold's `quarantine` flag and whitelist spare the actor only for a held member who is not staff.

### "Nothing saved" was used to mean "join quarantine".

An earlier fix (see "A join quarantine counted as a nuke target") told the kinds apart by an empty `saved_roles`. But a staff, Raider List or time-limit quarantine of a member with no roles also saves nothing, so such a member could verify out of it on the web page; and an autorole landing before the join quarantine filled the list, making it a real one: the joiner could never verify and the autorole bot was punished. Verification also lifted the join quarantine only while "quarantine on join" was on, so switching it off left members held with a stale row, and a rejoin then logged an anti-nuke "rejoined while quarantined" for a joiner who had only not verified.
*Avoid:* never infer a kind from what a field happens to hold; store it. `quarantines.on_join` (migration 3900) is set only by verification (`antinuke::Kind`), a real quarantine always wins over a join one (`on_join AND EXCLUDED.on_join`), and `self_grant`, `grant`, `hold` and `requarantine_rejoin` read the flag. `grant` ends a join quarantine whatever the setting is now, and a rejoin into a join quarantine counts as verifying for sticky roles. A join raid hit that keeps the member (Log, Warn, Timeout, Rename) drops their saved sticky roles (sticky-roles plan decision): kept pending, a raider got them back by verifying (web, staff `/verify`) or by leaving and rejoining. `restore_pending` reads the member's live timeout before it claims, because web verification and staff `/verify` work during a timeout, which holds the main roles. Rows from before the column with nothing saved were marked join, as they were treated until then. The time limit's Quarantine is still a join one only when the member had no roles, until an owner decision says whether verifying should lift it.

### A quarantine counted as the Raider List's from its time alone.

The list writes its row before it acts, and a removal released a quarantine made since that time. So staff's own quarantine after a refused try was released, and a hold that the list or its alert button made real kept its older time and stayed. *Avoid:* the row needs a `case_no` (written after an action that worked), and it takes the time of the verification hold that it takes over. *Test:* `a_removal_releases_only_a_quarantine_the_list_made`.

### A quarantine row was read as "still contained".

A nuke run decided "already quarantined, only revert the late entries" from the row alone. The row stays when a Quarantine Whitelist user gives the roles back by hand, with Quarantine Hold off, or when the hold's undo fails, so a nuker released and nuking again was only reverted: no new quarantine, case or owner alert. A later quarantine also kept the old saved roles (`ON CONFLICT DO NOTHING`), so a demoted mod got the old Mod role back on release.
*Avoid:* decide from Discord whether the stored state still holds. `still_contained` needs the row and the member holding only what `role_list` leaves (`held`), and for a bot its managed role cleared; a member who left falls back to the row; a failed read counts as not contained. A new real quarantine saves today's roles and restarts `created_at` only when the member holds a role quarantine would take and joined before the row was written (a rejoin with autoroles, a member with no roles, or one missing a recreated Quarantine role keeps the valid list). The failure undo (`restore_row`) is a compare-and-set on the row version `save_row` wrote (`xmin`, new on every write; `xmax = 0` tells an insert from an update), so a quarantine written meanwhile is never deleted or downgraded; a re-applied one (rejoin, sticky roles: `Kind::Again`) keeps the saved list, and a failed role change puts the old row back. `dehoist`, `timeout_roles`, `sticky::due`, `commands` and `info` still treat any row as held, which only holds back more.
