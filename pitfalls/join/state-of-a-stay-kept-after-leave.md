# State about a member did not follow a leave and a rejoin

When: You store something about a member's stay, or a job acts on a member later.
Do: Forget it on `MemberRemove`, before the first await. Put a hold back on `MemberAdd`. A delayed add checks that `joined_at` is still the same. Use `http_err::member`: another Discord error does not mean that the member left.
Why: The row or cache did not know that the member left.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: joins and verification, moderation.

## Cases

### A goodbye went to a member who never passed verification

"Still unverified" was read from the join quarantine or the time limit job. A server with no action at the time limit has neither, so a joiner who left got a goodbye with no greeting before it. *Avoid:* keep the state itself (`verify_waiting`), not a side effect of one setting, and read it before the leave deletes it. Test: `a_joiner_with_no_time_limit_counts_as_unverified`.

### A reaction role press lost its join time in the queue.

The job kept only the roles of the press, so `flags()` read the join time as the epoch and judged every member as old. *Avoid:* the job carries the joined and timeout values of the press (`Pressed`).

### A verified-member cache outlived the membership.

`verify::given` remembered a verified member for 10 minutes, also across a leave and rejoin, so a bot's role grant to the rejoined unverified member was not taken back. *Avoid:* state about a member's stay is forgotten on `MemberRemove` (`given::forget_member`, before the event's first await).

### Leaving and rejoining ended a quarantine.

The `quarantines` row survived a leave, but no join code read it, so a quarantined member who left and came back was a normal member again. (Timeouts survive a rejoin in Discord itself, strikes and warn points are stored per user, and join lock and join raid act on every join.)
*Avoid:* state that holds a member back must be re-applied on `MemberAdd`, not only while they stay. `antinuke::requarantine_rejoin` runs first in `joingate::on_join` and goes through `contain`, so a re-added bot loses its managed role's permissions too.
A rejoin while the bot was down sent no `MemberAdd`, so the member stayed free. *Avoid:* an event-driven re-apply needs a catch-up at startup. `joingate::requarantine_missed` runs at GuildCreate: a member with a row who joined after the row and after the bot's last `quarantine` record goes through `requarantine_rejoin`; one who joined before is the same membership (held, or released by hand as `still_contained` allows) and is left alone. It reads GuildCreate's member list when complete; otherwise it reads up to 10 members by ID or pages the member list (see "A startup catch-up read one member per row").

### Main roles that a timeout took were gone after a rejoin

The timeout keeps the main roles in a job for this membership, and the sticky roles were saved without them. After a leave and a rejoin the job ended with nothing and no saved list named the roles. *Avoid:* what a job holds for a stay goes into the lists that a rejoin gives back when the member leaves (`timeout_roles::on_leave`). Test: `main_roles_of_a_timeout_stay_saved_when_the_member_leaves`.

### Membership was checked when roles were claimed, not when they were added.

Sticky roles checked the member once, at the claim, then added roles later (a job a minute on, after verification, when a timeout ended). By then the member could have left and rejoined, been banned, quarantined or sent back to verification, and still got the old roles. Errors after the claim (a failed read, a refused add) dropped the claimed list, and a join where any step acted (even a Log hit) froze the row, so the next rejoin got roles from two memberships ago. `timeout_roles::restore` had the same gap and gave main roles back to a quarantined member.
*Avoid:* every delayed add carries the membership it was claimed for (`joined_at`) and checks again right before the add: same `joined_at`, setting on, no quarantine row, not pending (`sticky::due`). Do fallible reads before a claim, and put whatever a claim took and could not finish into a job. A ban leaves a tombstone row instead of deleting, so a late event of the old membership cannot write it back.

### Verification jobs treated any Discord error as "member left".

`verify::deadline` and `verify::web_grant` began with `let Ok(member) = guild_member(..) else { return Ok() }`, so a 5xx or timeout ended the job: an unverified member never removed, or a web-verified member never given roles. *Avoid:* use `http_err::member`: `None` only for a member who is gone, an error (the job retries) otherwise. (`purge.rs` and `nsfw.rs` use the old form only for best-effort details.)
