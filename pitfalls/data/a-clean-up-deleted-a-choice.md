# A clean-up deleted a decision that a person made

When: You add or change a sweep, a trim or a clean-up of rows.
Do: Leave out rows that hold a person's decision or work that is left. Mark a sweep done only after it worked.
Why: The age of a row was the only question.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: joins and verification.

## Cases

### Automod, NSFW scan, invites and raiders: eight small gaps.

"Not NSFW" was allowed "from now on", but the 30-day sweep (and the failed-punishment cleanup in `act`) deleted its `feedback = 'fp'` row, the only memory of it. A failed NSFW catch-up sweep marked the server swept and never retried, one unreadable config ended the pass for all servers, and the enabled-servers query read every stored config version. The raid detector redid the ID-farm analysis per joiner per bucket under a blocking mutex, with no cap on the window. `is_public` let 192.0.0.0/24, 198.18.0.0/15, 240.0.0.0/4, NAT64, 6to4 and 2001:db8::/32 through. Any non-Brim unban counted as staff allowing a raider, a bot's too. `LockKind::mask` always held View Channel, so unlocking a plain Server lock gave it back although only Blind takes it. The invite tracker credited a code that was one use short and also expired. *Avoid:* a row that is a user decision is exempt from every retention sweep and cleanup; a "done" set is filled only after the work succeeds; a trust record from an audit actor needs the actor's permit and a human check (`has("ban")` covers Owner, EO, TA); an unlock mask lists only what the lock took; a per-joiner analysis is computed per bucket and its window capped (`MAX_JOINS`). Not fixed: a code deleted by the invite-delete event while one use short still counts as a last use, since Discord sends that event for a last use too.
