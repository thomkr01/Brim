# Pages showed a Brim message in different ways

When: A page shows a message that Brim sends.
Do: Use `MessagePreview` from `discord.rs`, with its Edit button.
Why: Each page drew its own copy.
Check: `tools/ui-sizes.mjs` fails on a page that draws a message itself.
Seen: web app.

## Cases

### Pages showed a message Brim sends in four different ways.

Tickets used a preview with a link, Forms and the wizard built their own blocks with their own notice, the form DM question had a button and no preview, and some pages sent a message but showed none. Only the Tickets editor had a way back. Root cause: each page built its preview when it was added, from the parts at hand. *Avoid:* a page outside the Messages module shows a message only through `MessagePreview` (`discord.rs`), and its Edit this message links to `.../bot_messages/<key>/from/<page>`. *Check:* `tools/ui-sizes.mjs` fails on a page that draws a message preview itself; the e2e sweep opens Edit this message on Tickets and Join Gate and returns with Back.
