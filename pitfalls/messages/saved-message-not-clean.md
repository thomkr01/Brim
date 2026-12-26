# A saved message held a link, a character or a file that breaks later

When: You save or post a message, link or picture that a person gave.
Do: Take http(s) links only. Refuse control characters. Never store a Discord file address; keep the file on a message Brim owns. Fill link fields with link variables only.
Why: It worked on the day of the test.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: message limits and logs.

## Cases

### A Discord file link was stored, and it stopped working after about a day.

Slash punishments saved the `proof:` attachment's CDN URL in `cases.proof`. Discord signs file links and they expire after about 24 hours, so proof on cases older than a day no longer opened (dashboard Records, mod log). The ticket relay's "Attachment N" fields had the same link. A file link looks lasting, but is not.
*Avoid:* never store or post a Discord file URL as the lasting place of a file. Put the file on a message Brim owns and keep that message's jump link (`commands::send_case_log`: the proof goes onto the case's mod-log message). A file already on the same message needs no link. When a file cannot be kept (no Mod Logs channel, too large, download failed), tell the moderator the link expires; never drop it silently.

### A saved link could run script in the preview.

Drafts may hold a link still being typed, and the preview opens a link after "Open this link?". A button or title link `javascript:...` saved through the API or MCP would run with the session of whoever opens the preview (an Editor's draft acting as the Owner).
*Avoid:* the save refuses any link scheme other than http(s), even in a draft (`embeds::link_ok`); the preview opens only http(s) links (`open_link`). Preview markdown links were already http(s) only (`md::inline`); image slots show only https images.

### A saved message could hold control characters.

`embeds::limits` checked lengths and shapes, not characters, so U+0001 (the preview's placeholder marker) could be saved through the API or MCP and forge preview HTML. *Avoid:* `limits` refuses any C0 control character or DEL other than `\n`, `\r` and `\t` in every text of the message and names the path (`embeds/1/author/name`).

### An entry's link fields were never filled, and an empty one made Discord refuse the message.

`botmsg::render` fills text only, never `url` or `icon_url` (so member text cannot become a link), so a feed entry with `{image}` as its picture or `{link}` as its title link sent the literal placeholder; a template link whose variable was empty (a GitHub event with no page) sent `"url": ""`, which Discord refuses for the whole message (the feed then stops). *Avoid:* feed entries fill their link fields with the feed's link variables only (`fill_links`), and anything then not an http(s) link is emptied; `render` drops every empty embed, author, footer, image and thumbnail link for all entries.
