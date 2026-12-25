# The text above the embed showed in the preview and was not sent

The senders of the ticket messages, the verification panel, its Help answer, the lock notices and the confirm question took the first embed of an edited message (`overlay::bot_embed`). The text above it and the other embeds were dropped with no notice, and the preview showed them.

*Avoid:* send what `overlay::parts` gives: the text and every embed. `bot_embed` is only for the entries of `botmsg::one_embed`, where Brim adds to the embed or lays it over an answer. The preview, the test DM and the editor cut those by the same rule (`botmsg::as_sent`). A sentence inside a bigger reply (`reply::say_line`) sends only its text: its entry goes in `botmsg::TEXT_ONLY`. The editor offers only the parts that are sent.

*Check:* the test `a_message_is_sent_as_the_preview_shows_it` in `crates/bot/src/reply.rs` goes through every message and fails on a sender that takes one embed. `bot_embed` stops a debug build when the entry is not on the list. `say_line` does the same for an entry that is not in `TEXT_ONLY`.
