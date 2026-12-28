# A log said too little, too much or named the wrong person

When: You write a log from cached messages or link two events in a log.
Do: Use `CachedMessage::text`. Keep removals per server and user. Break every character of the delimiter in member text. Count each part toward 6000 characters. Content older than 24 hours is gone.
Why: The log was tried with one plain text message.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: message limits and logs.

## Cases

### A kick in one server hid a leave log in another, and a self-delete was blamed on a moderator.

The logger kept kick and ban audit entries by user id only, so a kick of X in server A within 10 s dropped X's "Member Leave" log in server B. It joined a message delete to a moderator's audit entry on author and channel for 60 s, so X deleting their own message was logged with that moderator as Responsible. *Avoid:* removals are kept per (guild, user); an audit delete names one gateway delete only, seen before it or within `HOLD` after, and is removed once it matched. A later delete then shows no Responsible line instead of a wrong one.

### A log embed could pass 6000 characters, and a change to a new permission showed an empty "Changes".

`Log::build` did not count the author line toward Discord's 6000 total, so the log was refused and lost. `perm_diff` used `from_bits_truncate`, so a change to only unknown bits (bit 48) gave no names. *Avoid:* every text part of an embed counts toward the total; `perm_names` names unknown bits as `Bit N`.

### A member's text closed the log's code block or spoiler.

`diff` broke a fence with `replace("```", ...)`, which leaves a real fence in a run of 4, 5 or 7 backticks, so a message could close its diff block and forge lines (a fake "Responsible") in the staff log. The report logs had the same bug with `replace("||", ...)`. *Avoid:* break every character of the delimiter (`` ` `` and `|`), not the delimiter string; the test tries runs of 3 to 8 backticks.

### A pin of an old message was logged as an edit

The logger told an edit from another update only by the cached copy. Without a copy (older than 24 hours, a restart) every pin and every late link preview became "Message Edited". *Avoid:* with no copy, an update is an edit only when it has `edited_timestamp`, or when an app or a webhook wrote the message, because those can change it without one. Test: `an_update_of_a_message_with_no_copy_is_an_edit_only_with_an_edit_time`.

### An embed-only message was logged as an empty "-" line.

The message cache kept only text and file names. *Avoid:* the cache keeps the embed count, and every log that shows cached content goes through `CachedMessage::text` (or `cache::shown` for a live message): text, then "(1 embed)". Delete, edit and bulk delete all use it.

### The message cache logged content older than 24 hours.

`MessageCache::remove` ignored `TTL` and `prune` ran only on an insert into the same guild, so a quiet guild (or one the bot left) kept text past the 24 hours PRIVACY.md promises. *Avoid:* `remove` answers like `get` (expired is missing), and `flush` (every event and the timer) runs `prune_all`, which also drops guilds with nothing left.

### The raid alert DM linked the panic log.

`alert_owner` always took `LogKind::Panic`, but join and voice raid logs go to `JoinRaid`. *Avoid:* the alert takes the kind of the log it points to.
