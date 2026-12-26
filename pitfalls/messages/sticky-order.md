# A sticky lost its place, its copy or did not know its own post

When: You change how a sticky is posted again or removed.
Do: Hold the lock of the channel for a repost. Ask the database if a post is Brim's own. Show a copy that could not be deleted.
Why: A new webhook and a second repost came between.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: other modules, tickets.

## Cases

### A bot-kept message took over messages staff posted.

`public::sync_post` edited every `ticket_panel_posts` row in #open-a-ticket, so a Publish (a chosen subset, or a menu) into that channel was rewritten to the bot's message on the next save, and with every panel off the old buttons stayed. *Avoid:* code that keeps its own message in sync touches only the rows it posted (`posted_by = app.me`), and removes its message when there is nothing left to show.

### A sticky copy that could not be deleted was forgotten.

Moving or switching off a sticky cleared its stored copy id before the delete, so a failed delete left a copy nobody tracked. *Avoid:* a failed delete of a copy Brim posted is shown on the sticky (or in the answer) with "delete it by hand"; Brim only deletes copies by the id it stored.

### A sticky's own new webhook counted as another bot.

The bot's cached list of Brim webhooks did not know a webhook made by the first send, so the copy it posted moved the sticky down again, in a loop, until the bot streak paused it. *Avoid:* a cache that decides "is this our own post" falls back to the database for an id it does not know (`message_webhooks`), and Brim's own user id never counts.

### Two reposts of one channel mixed the sticky order.

Two dashboards during an update could repost one channel at once. *Avoid:* a repost holds `pg_try_advisory_lock` per channel on its own connection (released at the end, or with the connection if the process dies); a run that finds it taken goes back in the queue. A run caused only by bots reposts from the first sticky that follows bots and every one after it, so the order holds.
