# A new punishment ended or shortened one that was there

When: A command or filter bans, softbans or times out a person who can already be punished.
Do: Read the member first. An automatic timeout leaves a longer one; the `/timeout` of a moderator sets what was typed. Refuse a softban of a person who is not here. Do not use a reason as proof of who made a ban.
Why: The person was thought to be free.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: moderation.

## Cases

### A second ban keeps the first ban's reason, so a reason cannot prove who owns a ban.

Ban Sync laid a copy over a shorter local temp ban and took the ban's reason as proof the copy was its own. Discord keeps the first reason and writes no audit entry when a banned user is banned again, so the copy still read as the temp ban: the source's lift called it "banned again by hand" and left it (the temp ban became permanent), and a retry skipped it as "already banned". A staff ban over a plain copy looked like the copy too. Root cause: ownership read from a field Discord does not overwrite.
*Avoid:* a copy laid over a local temp ban records the reason Discord shows and the temp ban's end on its row before the ban (`over_reason`, `temp_end`, migration 3902), and `bansync::owned` counts that ban as the copy once the temp ban's unban job is gone, at `lift`, `banned_by_us` and the copy's retry. A lift before `temp_end` keeps the ban and queues its unban at the old end (then drops the copy's own unban job); after it, the copy is unbanned as usual (option B, pending the owner's answer). A staff ban over a done copy also leaves the old reason, so `owned` first asks `hand_ban_since`: a ban or tempban case by someone other than the bot newer than the row's `done_at` means banned again by hand, for plain copies too (a Discord-app ban cannot be made on an already banned user, and an unban first lifts the row). `temp_end` counts leased unban jobs, a copy fails and retries while the temp ban's unban is due or running (`temp_ending`), and the lift's new unban job, the drop of the copy's job and the row mark run in one transaction. Ban here goes through `banned_by_us`; nothing else reads a copy's ban reason. The copy path deletes the temp ban's unban job itself with `?` before the row becomes banned (`drop_temp_job` in `finish_ban`), since the ban's own `forget_jobs` is best effort and a leftover job would disown the copy and lift it at the old end.

### A softban of an id that was already banned unbanned it.

A softban is a ban and an unban, with no check that the target is in the server. *Avoid:* `apply_dm` refuses a softban of someone who is not a member ("use ban").

### A timeout set in the Discord app was made long again by an older renewal

A timeout longer than 28 days is renewed by a job. Only a lift in the Discord app ended that job, so a new, shorter timeout set there was renewed for the time of the old one. *Avoid:* the newest punishment counts: a new timeout in the audit log drops the older renewal as a lift does (`modstats::drop_older_jobs`). Test: `a_lift_in_discord_drops_the_older_job`.

### An automatic timeout shortened a longer one.

Automod, warn thresholds, Join Gate and heat panic set `communication_disabled_until` to now plus their own length, so a 5-minute strike timeout replaced a 7-day staff timeout, and a long timeout's renewal lost to the next spam message. Root cause: "time out for X" was written as "the timeout ends in X", whatever ran before.
*Avoid:* every automatic timeout goes through `commands::timeout`, which reads the member first and leaves a timeout that ends later (`outlasts`); a failed read times out as before. A mod's own `/timeout` still sets exactly what they typed, shorter too.
