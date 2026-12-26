# Each check read links and text in its own way

When: A filter reads a link, a host, an invite, a word or any part of a message.
Do: Use `filters::host_of`, `filters::urls`, `filters::word_forms` and `filter_text`. When Discord adds a place for text, add it there. Fold only what Discord folds.
Why: A second parser forgets a case that the first one learned.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod filters, Auto Mod links.

## Cases

### A compare folded more than Discord folds.

`rule_matches` lowercased regex patterns too, but Discord keeps their case, so a changed `(?i)` or letter case was not seen; repeats were not deduped. *Avoid:* fold only what Discord folds (keywords); sort and dedupe lists before comparing.

### A trailing dot in a link host skipped every domain check.

`evil.com.` is `evil.com` to a browser, but missed the phishing, NSFW, blacklisted domain and shortener checks. *Avoid:* `filters::hosts` and `sites::host_of` trim trailing dots; `SiteList::parse` trims them from entries too.

### decancer breaks `String += &String`.

Its `AddAssign` impl makes `s += &other` ambiguous once decancer is in scope. *Avoid:* use `push_str`.

### Each check read a link host in its own way.

The link blacklist, the bad-site list, the NSFW list and the invite check each split the URL by hand. `evil.com,` kept the comma, `ev%69l.com` and full-width letters were not decoded, and `evil.com\@good.com` was read as `good.com`. A browser opens all of them as `evil.com`. *Avoid:* every check reads hosts through `filters::host_of` (WHATWG URL rules, sentence punctuation cut). Invites go through `filters::invites`, which folds full-width letters, the ideographic full stop and invisible characters first.

### Filters only saw plain text.

Links in `[x](https://..)`, `||spoilers||` or `**bold**`, lookalike letters, zero-width characters, spaced letters (`f u c k`), forwards, polls, user-installed app replies, display names and voice-channel prefixes got past the filters. *Avoid:* filter on `filters::urls` (finds links anywhere) and `filters::word_forms` (cured text). When Discord adds a new place for user text, run it through the instant filters too.

### Some content arrives after the post.

Discord adds link and GIF previews in a `MESSAGE_UPDATE` without `edited_timestamp`, and `events.rs` skipped those, so an image filter that only looked at new posts missed every linked image. *Avoid:* a filter on images or embeds also reads preview updates (only that filter, not the whole automod run), and is idempotent per message (a unique key), because the same message arrives again as an update, an edit and through the catch-up sweep.

### Text and images in places the filters did not read.

The link, invite, scam and word filters read only content, forwarded content and polls, so a webhook or user-installed app could post a phishing link in an embed or link button with empty content. The NSFW scan, image heat and QR check skipped forwarded images, and a user-installed app's reply lost its attachments because it runs as an edit. Thread and reaction names were checked on raw text, and thread renames not at all. Root cause: each filter collected its own input, and a new carrier was added to some only.
*Avoid:* the instant filters read `filter_text` plus `app_text` (embed text and URLs, link buttons and text blocks of webhook and app posts, skipping Discord's previews of links already in the content; a poster's embed is always `rich`, so never taken for a preview); heat still counts only `filter_text`, so a feed's long embed is no spam. Images come from `automod::attachments` (own plus forwarded). Forwards add their `rich` embeds and components (a forward does not say who wrote the original). Files can be new when `automod::files_can_be_new`: a member's post, or any webhook or app message (a deferred app reply too), since those can add files in an edit. A setting that exempts a source from automod (Monitor Webhooks) also stops the image scan, its row and its hit log. Names go through `filters::word_forms` like messages. A thread rename deletes the thread only when the audit log shows its owner renamed it to that name within the last minute (`activity::owner_renamed`); otherwise it is only logged: a `ThreadUpdate` names no actor and also comes for a lock, tags or pins. An edit of a webhook or app message reads only files not seen before (`automod::Seen`, one per check, keyed by (message, attachment) because a forward keeps the attachment ids). A file is marked only once its scan row is saved or its QR image decoded, so a dropped or stopped job is read again. Every webhook or app update (not Brim's own) goes through `on_edit` when its filtered text (content plus `app_text`) or its file list is new for that message (`automod::new_text`, a bounded map keyed by a per-process random hash, since a fixed-key hash can be collided to pass a bad edit), so an image-only fill gets its scan and QR read; otherwise only the preview image scan runs; a LOADING mark misses button updates and races the create. A server-installed app's reply stays exempt from punishment, but its image hit is logged under `interaction_metadata.user`, and the raider hold checks that user too. A message caused by a button click (`automod::clicked`, user- or server-installed app) punishes nobody: the clicker did not write it, so the filters only delete and log it, and the raider hold and the NSFW credit skip it. The NSFW "has new files" check counts only files the scan would queue (`nsfw::scannable`). A flagged rename is logged once per (thread, name).

### The NSFW catch-up sweep skipped threads and forum posts.

`sweep_guild` listed only text and announcement channels. An image posted in a thread while Brim was offline was never scanned. *Avoid:* the sweep also reads the active threads (one call per server) and skips a thread whose parent is marked NSFW.
