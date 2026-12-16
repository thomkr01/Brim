# Auto Mod: links, invites and who is exempt

Index and rules: [PITFALLS.md](../PITFALLS.md). Newer entries are one file each in [automod-links/](automod-links/).

**Each check read a link host in its own way.**
The link blacklist, the bad-site list, the NSFW list and the invite check each split the URL by hand. `evil.com,` kept the comma, `ev%69l.com` and full-width letters were not decoded, and `evil.com\@good.com` was read as `good.com`. A browser opens all of them as `evil.com`. *Avoid:* every check reads hosts through `filters::host_of` (WHATWG URL rules, sentence punctuation cut). Invites go through `filters::invites`, which folds full-width letters, the ideographic full stop and invisible characters first.

**Short links were followed one by one and only for some checks.**
`unshorten` ran per link, in series, on every message, and only the NSFW check saw the landing page. A `bit.ly` link to a blacklisted site passed the link blacklist. *Avoid:* `Sites::unroll` reads every short link of a message at the same time, keeps each result for 60 s only (the owner of a short link can point it elsewhere later) and gives back the landing URLs. A chain still on a shortener after the last hop counts as unread, and a full stop after the link is not sent. Bad sites, NSFW, the link blacklist, invites and the scam check all read them. A short link Brim could not read, with nothing else found, is deleted and logged.

**An instant filter did nothing at weight 0.**
Invites, scam links, bad sites, NSFW and blacklist hits only acted when their heat weight was above 0, and only when the member's heat passed the max. *Avoid:* `Breakdown::instant` records an instant part whatever its weight. The weight only adds heat toward the Auto Timeouts.

**The Automod Immunity permit and other bots skipped the scam check.**
The permit skipped every Auto Mod part, and messages of other bots and of webhooks with "monitor webhooks" off were never read. A taken-over bot or webhook could post scam links. *Avoid:* the permit covers spam heat only (owner decision). Scam and bad-site checks run for other bots and every webhook, as delete-and-log, with no heat (`Pass::OtherBot`, `delete_only`). Another bot's edit with new text is checked again, so a harmless post cannot turn into a scam later.

**The Nitro/Steam word check sent innocent members to the Raider List.**
The word check matched "freenitro" inside other words and fed the Raider List as scam proof. *Avoid:* the words count only as whole words, with a bait word and an unofficial host. Only a bad site or a login QR code counts as Raider List proof.

**Discord's spammer flag never reached message heat.**
The flag was read on member events only. *Avoid:* `spam_flag` also reads the author of MESSAGE_CREATE; the flag adds suspicious-account heat.

**The golden channel used the stored level, and an error let the message through.**
*Avoid:* the catch reads the level with the message's own roles (`cached_level`). An error deletes the message and logs it.

**New webhooks of a verified bot were trusted.**
`delete_new_webhooks` trusted any verified bot. *Avoid:* only the "automod" whitelist flag exempts a webhook maker. Verified is a Discord flag, not a permit.

**A purge after a punishment deleted old chat.**
"Purge last 100" deleted the member's last 100 messages, also ones from weeks ago. *Avoid:* `purge_user` deletes only messages from the last 5 minutes (`PURGE_RECENT_SECS`).

**A reply counted as a mention.**
The mention filter counted the replied-to author, so a reply in a busy chat could trip mention spam. *Avoid:* count only the users written in the text (`pinged_users`).

**Two warns at the same time read the same count.**
Auto Mod and Discord AutoMod warns read and wrote the warn count without a lock, so a burst skipped a warn action. *Avoid:* every warn path holds `WARNS` (one lock per server and member): Auto Mod, Discord AutoMod, Join Gate and `?warn`.

**A Discord AutoMod timeout left no case.**
`native.rs` only timed out. *Avoid:* the timeout DMs, makes a case with feature `discord_automod`, saves proof and logs the filter.

**A timeout over 28 days was cut.**
*Avoid:* `commands::timeout` calls `timeout_until` for a longer time, so it is renewed.

**Exempt roles were cleared after a failed move.**
*Avoid:* the old roles are cleared only when every member was moved.

**A thread name skipped per-filter permits.**
*Avoid:* `thread_refused` asks each filter that hits (`name_hits`) on its own; an exemption from one filter does not let another filter's hit pass.

**The dashboard could edit or turn off Brim's own keyword rule.**
*Avoid:* the rules list hides it; create and update refuse its name; update and delete read the rule first (`not_ours`). The switch reads first and approves only when nothing else changed, and only when Discord's answer is the rule it read with just the switch changed.

**A failed step returned early with `?`.**
`keep_top` and the webhook checks stopped the rest of the handler on one error. *Avoid:* log the error and go on.

**The instant filter cards said the action waits for heat.**
The help text was written when every filter waited for the heat max. *Avoid:* the schema marks instant filters (`INSTANT_FILTERS`, `instant`), and the form text follows it.

**The NSFW catch-up sweep skipped threads and forum posts.**
`sweep_guild` listed only text and announcement channels. An image posted in a thread while Brim was offline was never scanned. *Avoid:* the sweep also reads the active threads (one call per server) and skips a thread whose parent is marked NSFW.

**Each new thread or forum post counted as a quiet channel.**
The "inactive channel" check counted messages per channel id. A new thread has no messages, so the first posts there got the quiet-channel heat, even in a busy forum. *Avoid:* a thread counts the activity of its parent channel (`parent` from `channel_scope`).
