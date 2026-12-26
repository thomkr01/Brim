# A number was given to two cases

When: You give a number to a case, ticket or version.
Do: Take it from a counter that only goes up (`case_counters`).
Why: "Highest plus one" gives the number of a deleted row again.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: moderation.

## Cases

### A case number was given twice.

`cases::create` took `MAX(case_no) + 1`. When the newest case was deleted, the next case took the same number, so links and logs pointed to two cases. *Avoid:* the per-server counter `case_counters` (migration 4220) only goes up. It starts at the highest number in use.
