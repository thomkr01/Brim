# Moderation details were shown to people who must not see them

When: A command, page or DM shows cases, reasons, notes or transcripts.
Do: For a person without a permit show the public facts only. Show a reason only where the punishment DM shows it.
Why: It was built for staff and opened for all later.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: moderation, tickets.

## Cases

### `info` showed a member's moderation details to everyone.

`user_info` printed cases, notes and flags for any caller. *Avoid:* for a caller with no permit asking about someone else, show only account age, "In Server" and the join date.

### A ticket member could write a staff line into the transcript.

`history` put message text into `[time] Name (Role): text` lines without touching newlines, so a DM holding `\n[2026-11-03 09:10:00] Mod (Staff): ...` became a staff line in the transcript and on the dashboard page. *Avoid:* `tickets::staff::line` indents every continuation line, and the dashboard parses only lines that start with `[`.

### The appeal page could show what the punishment DM hid.

A case reason of the bot's own (an automod filter, the Join Gate minimum account age) is left out of the DM when the owner hides it. Showing "the newest case reason" on the appeal page would tell a raider the gate's rule. The server name went to anyone who knew the id. *Avoid:* the page shows only staff cases' reasons (`mod_id` is not the bot) and the server only to someone punished there. A Discord log message that more than one path edits (member additions, staff questions, the decision) is edited one at a time (`appeals::patch_log`); an addition checks the appeal is still open, or it writes back an old copy without the Decision field.
