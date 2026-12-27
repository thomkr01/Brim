# A preview was not what Discord shows

When: You change a preview, an example value, or a message that has a preview.
Do: Draw from the bot's own builders, also the parts that Brim adds. Load only `https://` and `data:image/png;base64,` pictures. A pass over built HTML never reaches into attributes. Give a variable its own example per message.
Why: The preview was drawn by hand beside the bot.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### `md::inline` does not draw `{e:name}` tags.

Embed titles and field names in previews need `icons::fill_tags` too.

### A Brim emoji at the start of a preview broke the line: Bug

**Bug:** In a message preview (`white-space: pre-wrap`) a `{e:name}` tag at the start of the text showed the icon alone on one line and the text on the next. `icons::tag_html` put the icon file into the page with the newline at its end, and pre-wrap shows a newline. Every default message that starts with an emoji looked wrong.
**Fix:** `tag_html` trims the end of the icon text. A preview that puts file text into the page trims it first.

### A button replaced the whole preview draft

"Use the server's version" set the draft to the body alone and dropped the sender beside it, so the preview showed Brim as the sender. *Avoid:* change the one key (`cur.update`), not the whole draft. Test: none, it needs a browser.

### A preview drew only the part that can be edited

The preview lacked the buttons Brim adds when it posts (Enter, Claim, links under logs), and a wrong variable example (names where a running giveaway has a number) went unseen. *Avoid:* a preview shows the whole message a member gets. Parts Brim adds come from the bot's own builders (`crates/bot/src/previews.rs`, `added_buttons`), never from a copy in the page. They carry the shared notice and cannot be pressed. Give a variable the example that fits each message.

### A preview must draw the buttons from the same definition the bot uses: Bug

**Bug:** The form review post preview showed no Accept and Deny buttons, because the dashboard read them from `bot_previews`, which only a running bot fills.
**Fix:** The core builds the rows (`forms::review_buttons`, `page_buttons`, `panel_message`); the bot sends them and `botmsgs::added_buttons` draws the same ones. A new message with buttons gets its rows from the core, never only from a bot sample.

### A typed marker put link HTML into an attribute

`md::inline` stashes code spans, links and `<...>` tokens as `U+0001 n U+0001` and swaps them back in order on the whole string. `esc` leaves U+0001 alone, so an emoji named with a typed marker (`<:\u{1}1\u{1}:42>`) got the next link's HTML in its `alt`; the link's `"` closed the attribute and `onerror=` ran when an Owner opened the preview (stored XSS from Editor level).
*Avoid:* text that a stash-and-swap pass works on must not be able to hold the marker: `inline` drops U+0001 before stashing, and the server refuses control characters in saved messages. No other UI pass swaps placeholders back into HTML (`wizard::fill` fills JSON-escaped values into sample JSON, `icons::fill_tags` puts fixed svg only).

### An icon tag broke a link in the preview

`md` swaps `{e:name}` icon tags for icon HTML after the rest of the HTML is built, so a tag in a masked link's target (`[x](https://a/{e:case})`) put the icon's quotes into `href` and closed it early. The leftover attributes were fixed markup, so no script ran, but the link broke.
*Avoid:* a pass that runs on built HTML must not reach into attributes; first encode what it looks for (`{` and `}` as `%7B` / `%7D`) in every attribute value. `xss_tests.rs` fuzzes the preview renderers for this.

### An untouched default showed "{link} is missing".

`botmsgs::missing` read only the first embed's text, but the GitHub look keeps `{link}` as the title's link (`url`), which the server allows for `feed.*`. *Avoid:* the UI check follows `botmsg::missing_text` exactly; `every_default_passes_its_own_check` and `a_feed_link_may_be_the_title_link` prove it.

### One example value for a variable that means different things

`{text}` had one example ("What happened, written by Brim.") in every message; in a ticket reply it read as a member's words. *Avoid:* when messages fill a shared variable name with different things, give each its own example (`var_info` in `crates/logging/src/botmsg.rs`), taken from the server's real data where the dashboard knows it (the ticket panel lines).

### The bot's captcha picture was missing from every preview

`discord.rs::embed` loads only `https://` images (so a typed address cannot learn the viewer's IP). The bot's captcha sample is a `data:image/png;base64,` address, so the picture was silently dropped in the wizard preview (Verification showed it only through a plain `<img>` fallback).

*Avoid:* the preview's image filter also lets `data:image/png;base64,` through (it makes no request). A new sample with an embedded picture uses that form, never another `data:` type. Preview the real message: a missing part of a bot sample is a filter, not a missing sample.

### The message preview loaded any image address

The preview used thumbnail, author, footer and image URLs as they were, without the editor's `https` check, so a saved embed could make a viewer's browser call any host.
*Avoid:* a preview loads only `https://` images; other addresses are left out.
