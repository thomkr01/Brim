# Personal data had no end, or the privacy text was wrong

When: A table, column, file or log line holds something about a person.
Do: Give it an end for each status, a line in the hourly list (`data_purge::purge_left`), a place in `persondata` and a line in PRIVACY.md, in the same change. Write the line from the query, not from memory.
Why: The end was left for later or stood in the text only.
Check: `persondata::every_person_column_is_listed` (core tests) finds columns with ids; none for the text in PRIVACY.md.
Seen: database.

## Cases

### A data deletion left the member in the history of the ticket it kept.

The newest ticket stays without its member (`user_id = 0`), but `ticket_events.actor_id` still named them as the one who opened and closed it, and the data file left these events out. Root cause: the column check `every_member_column_is_listed` looked only at known column names (`user_id`, `target_id` and so on), so `actor_id` was never asked about. *Avoid:* `persondata::every_person_column_is_listed` checks every bigint and bigint[] column: each is a person in `PLACES`, a staff column, a reasoned `NOT_ASKED` entry or a `NOT_A_PERSON` name. A person id inside a text or JSON column is not seen by it, so store ids in bigint columns (a list in a bigint[] column). The ticket rule is the trigger `ticket_forget_person` (migration 4320), so an older image obeys it too.

### A person's data deletion rule that lived only in the code.

The proofs and edit history of a case the deletion keeps (the newest, a running timed action) were deleted by two statements in `persondata::ANONYMIZE`. An older image (after a rollback) runs its own list, which does not know the new tables, so the member's message copy stayed. *Avoid:* a table that hangs on another table's row gets its deletion rule in the migration (ON DELETE CASCADE, or a trigger such as `case_forget_person`), so every image obeys it.

### A table with a `guild_id` column is purged with the server by itself.

`purge_guild` deletes from every table that has a column named `guild_id`, so `stat_layout` (migration 4106) needs no purge code, and a table that keeps a server's data under another column name (`scope`, `server`) would be left behind. The bot owner's page is `guild_id` 0 and is never purged. *Avoid:* name a per-server key `guild_id`, and test the purge (`layout_batch_and_cause_filter`).

### PRIVACY.md missed tables and said message text is never stored.

Reports (300 characters of the message), appeals, raid log, staff lists, sticky roles, lock updates, Message Builder, MCP and update records had no row; `verify_ips` (salted IP hashes, 30 days) had none; `guild_owners` said "deleted on leave" (it is the 30-day purge); optional third parties (Cloudflare, the AI connector, off-site dumps) were not named. *Avoid:* a new table with user ids, user text or anything about a user gets its row in PRIVACY.md (what, why, how long), and a new outside service its line under "Optional services", in the same change.

### PRIVACY.md promised retention the code does not do.

The Message Builder row said an unused avatar goes "after 1 day", but `msghooks::gc` runs only when that server uploads or deletes; the Yes/No row said 10 seconds where `confirm.rs` deletes rows older than 70 seconds. *Avoid:* a retention line names the trigger and the age the DELETE uses (read the query, not the constant's name).

### PRIVACY.md said staff see what their Discord permissions allow.

Only permits give access to Brim data; Discord permissions give none. *Avoid:* the notice uses the same words as the code's rules ("permit", "Discord permission"), and is read again when access rules change.

### Removed Raider List entries and their evidence were never deleted.

`expire` deleted rejected and old pending entries but not `removed` ones, so evidence (reporter ids and notes) stayed for good, while PRIVACY.md said evidence goes with its entry. *Avoid:* every status has an end; a removed entry goes after 30 days once no server has a list action left to lift (the lift reads the row).

### Rows pruned only on their next use outlived the promised time.

`verify_ips` was pruned only when someone verified on the web and `verify_timeouts` only on the next write for the same server, so a quiet server kept user ids past the 30 days and 1 day PRIVACY.md states. *Avoid:* every retention PRIVACY.md promises has a global prune in `data_purge::purge_left`'s hourly list.

### Stored rows outlived the one use they had, and a "salted" hash could be reversed.

`verify_ips` was kept 30 days while the alt check reads only the last day, and its hash was SHA-256 of the OAuth client secret, the server and the IP: the secret sits in .env and in the MCP container, and all IPv4 addresses can be tried, so the addresses could be recovered. Every NSFW scan, clean or not, kept the member, channel, message and the model's scores. Moderation records (cases, notes, reports, appeals, tickets) and config history had no time limit. Root cause: retention was picked from the feature, not from what the reading query needs, and a pseudonym was keyed with a secret that has other uses. *Avoid:* keep a row only as long as the longest window its readers use, and store only the columns they need (a clean image needs its hash, not who posted it); key a hash that must not be reversed with a key no other service, file or dump holds (`verify::ip_hash` makes one at start, in memory); a record type with no natural end gets a per-server limit (`retention` section, `bot::retention`), and a sweep never deletes an open item, a running timed action, the current config or the row a number sequence is read from (`MAX(case_no)`, `MAX(number)`).

### Tables with personal data had no cleanup.

Expired `dash_session` rows (with the Discord access token) and every `action_log` row stayed forever, while PRIVACY.md promised sessions expire and did not list `action_log`. *Avoid:* a new table that stores user ids gets a retention line in PRIVACY.md and, if time-limited, a DELETE in the hourly list in `data_purge::purge_left`. Sessions go when expired, `action_log` after 90 days (owner rule), except Brim's own `quarantine` rows of a live quarantine, which `joingate::missed` reads to spot rejoins. An action older than 90 days can no longer be undone from the dashboard.
