# A message held a typed emoji, or an icon file held hidden text

When: A Brim message or icon needs an emoji.
Do: Use a constant from `crates/logging/src/emoji.rs`. Write the picture as plain SVG text.
Why: A typed emoji looks different on each device.
Check: `tools/emojis.mjs check` for the picture files; none for a typed emoji in Rust text.
Seen: Message Builder, message limits and logs.

## Cases

### A tag named an icon that does not exist

`{e:x}` stood on the withdrawn line of a form and on the Withdraw button, and there is no `x.svg`: the line had no icon and the button no emoji, with no error. *Avoid:* name an icon that is in `assets/icons`. Test: `every_emoji_tag_in_the_code_has_an_icon`.

### An icon file held a hidden `<metadata>` block.

The program that saved `join_gate.svg` added a signed manifest with its own name in it, so the file grew to 8 KB and named the tool that wrote it. The emoji check failed it only by chance (on decimals and size). *Avoid:* `tools/emojis.mjs check` now fails any `<metadata>` element and any extra `xmlns:` name. Write a picture as plain SVG text and run the check before the commit.

### An icon with a link passed the emoji check and failed the dashboard test

The new brim icon drew its cap shape once and used it again with `<use href="#...">`. `tools/emojis.mjs check` passed it, but `crates/dashboard/tests/icons.rs` refuses every `href` in an icon file, because the dashboard puts the icon text into the page with `inner_html`. The two checks had different lists, so the fault showed only in CI.

*Avoid:* an icon holds each shape in full; repeat a path instead of a reference to it.

*Check:* `tools/emojis.mjs check` now fails an icon that holds `href`, the same word the dashboard test refuses.

### Stock emoji in bot messages: The "Ticket Closed" DM showed a stock mailbox next to Brim's own emojis.

**The "Ticket Closed" DM showed a stock mailbox next to Brim's own emojis.** The title used `TICKET_CLOSE`, but the first line had the Unicode `📪` typed in. A typed Unicode emoji never turns into a Brim emoji, so it shows the system look. The same was true for the first line of every punishment DM, the verify and appeal DMs, the verify panel and captcha titles, the join raid and voice raid log titles, the Bot check logs, the lockdown update lines, the note title, and the dashboard owner alerts (MCP token, Secure my account, update, "Not you?"). *Avoid:* a message Brim posts never has a typed emoji. Use a constant from `crates/logging/src/emoji.rs` (its fallback is the Unicode emoji, so tests and self-hosted bots still work) in a `format!` (`{{server}}` for a placeholder). The dashboard loads the ids too, so its owner alerts use the constants the same way. `emoji::fill` (`{e:name}` tags) drops an emoji that is not uploaded and has no fallback: use it only for server owners' own text. A new emoji needs its icon in `assets/icons` first. Left on purpose: the sample values in the editor variable lists, and test strings. The giveaway Enter default is the Brim ticket (`{e:giveaway_enter}`): a server owner's own button emoji stays, but the default is never a typed Unicode emoji.
