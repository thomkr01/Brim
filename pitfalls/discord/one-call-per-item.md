# Code made one Discord call per item, message or press

When: A loop, a message, a press or a page load calls Discord.
Do: Read a list once, use the cache, keep an answer for a minute, and read a few at a time.
Why: It was tried with three items.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Discord calls.

## Cases

### A click or a DM paid REST calls per server or per member page with no cache.

The DM server menu asked Discord about every ticket server on each open and each "Other server" press, and a message menu's `role.member_count` paged up to 10 000 members on every click. *Avoid:* cache such answers per user or per server for a minute (`dm::shared`, `msgmenu::role_counts`), give every button that starts the work the same cooldown (`tk:other`), and never cache an answer built while a lookup failed. Do not cap the lookups (a cap of 50 servers locked out members of every newer server).

### Every prefixed message fetched its channel from Discord.

`commands::ignored` asked for the channel kind over HTTP on each message, and a bad body skipped automod. *Avoid:* `GuildInfo.voice` holds the cached voice and stage channels; HTTP only for a channel the cache does not know (not a known thread), and any failure counts as not voice.

### Lookups ran once per item.

`unban a b c` read the whole ban list (up to 50 pages) for each name, and a purge with `role`/`norole` read one member at a time, also for webhook authors. *Avoid:* read a list once per command (`targets::ban_names`) and read members a few at a time (`buffer_unordered(5)`), once each. An author who left counts as having no role, so `norole` matches them; a failed read is unknown and matches no role filter (`purge::known_roles`).
