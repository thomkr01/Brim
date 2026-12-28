# A preview or test send was not what the bot sends

When: You change a default message, its buttons, or the preview.
Do: Preview, test send and bot use the same fill function and the same button table.
Why: The preview was drawn by hand.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Message Builder, message limits and logs.

## Cases

### A message preview showed the example of another message

The preview of "You were timed out" read "You were timed out by automodThe open temporary channels are at the cap". The list of variable examples had three rows for `{why}`, two for `{note}` and two for `{text}`. Only the first row of a name is read, so a new row for the voice messages hid the row of the automod message.

*Avoid:* a name in `VAR_INFO` has one row. When a variable means another thing in one message, its example goes in `KEY_VARS` with the key of that message.

*Check:* the test `each_variable_has_one_row` in `crates/logging/src/botmsg.rs`.

### Emoji tags with underscores showed as italics in the preview

The CONGRATS word is eight tags in a row (`{e:congrats_1}{e:congrats_2}`). The dashboard preview read the underscores between two tags as an emphasis pair, so the word showed as raw text with slanted parts, because `md::inline` set emphasis before `icons::fill_tags` drew the tags. *Avoid:* `inline` keeps a `{e:name}` tag whole, like a code span. A name a default uses must also be in the `icons!` list in `icons.rs`, or the preview shows the tag as text. A default that opens a text with an emoji word has an empty first line when the emojis are not uploaded (`emoji::fill` drops the tags); Discord trims it.

### The posted panel showed `{e:name}` in embed fields

The ticket and form panels filled title, description and footer, and the preview filled the fields too. Each place had its own copy of the fill. *Avoid:* `brim_logging::emoji::fill_embeds`. The test `the_default_panel_message_is_the_text_and_one_button`.

### The preview of a default message missed the buttons Brim adds

Default messages can carry buttons that code adds (`giveaway.running`, `ticket.confirm`, link buttons under logs). The editor and preview drew only the stored message. The bot now saves the real button rows with its samples (`previews.rs`, `added_buttons`, key to rows); `added_buttons_belong_to_real_messages` fails when a key is not a message. Label and emoji come from the same builders and constants the bot posts with (`enter_row`, `claim_row`, `link_row`, `GO_MESSAGE`, `GO_POLL`, `GO_CHANNEL`).
Form replies had the same gap: `form.sent`, `form.updated` and `form.page_saved` carry Withdraw or page buttons but had no rows in the table (found when the DM way added `form.dm_question` and `form.dm_summary`).
*Avoid:* a new button under a default message is added to that table in the same change. The preview must never show an example that the bot cannot post (a running giveaway shows a count of winners).

### The test DM of a giveaway message ignored the server's pictures

The list and the preview took the banner and the sponsor picture from the server's settings, and the test DM took the fixed examples, so it showed pictures that the server had turned off. *Avoid:* one function, `examples` in `botmsgs.rs`, takes the settings. *Test:* `a_test_dm_follows_the_server_giveaway_pictures`.

### The test send of a default message posted raw emoji tags

"Send test to me" posted `{e:trophy}` and the CONGRATS tags as text in winners, reroll and every other message whose text sits above the embeds, because `fill_emoji` fills only the title, description, footer and fields of embeds. *Avoid:* the test send fills every text of the message with `fill_all` (all strings, like the bot's own `fill_tags`), so it matches the real post.

### The text above the embed showed in the preview and was not sent

The senders of the ticket messages, the verification panel, its Help answer, the lock notices and the confirm question took the first embed of an edited message (`overlay::bot_embed`). The text above it and the other embeds were dropped with no notice, and the preview showed them.

*Avoid:* send what `overlay::parts` gives: the text and every embed. `bot_embed` is only for the entries of `botmsg::one_embed`, where Brim adds to the embed or lays it over an answer. The preview, the test DM and the editor cut those by the same rule (`botmsg::as_sent`). A sentence inside a bigger reply (`reply::say_line`) sends only its text: its entry goes in `botmsg::TEXT_ONLY`. The editor offers only the parts that are sent.

*Check:* the test `a_message_is_sent_as_the_preview_shows_it` in `crates/bot/src/reply.rs` goes through every message and fails on a sender that takes one embed. `bot_embed` stops a debug build when the entry is not on the list. `say_line` does the same for an entry that is not in `TEXT_ONLY`.
