# Emptying a text box stopped the page

The editor showed the text above the embed only while it had text. When a person deleted the last character, the page removed the box inside its own input event, and the page stopped with `unreachable`.

*Avoid:* do not tie a text box to its own content. The box stays until another message is opened (`above` in `message_live`, `crates/dashboard/ui/src/embeds.rs`).

*Check:* in a browser, open a message with this box, empty the box with the keyboard, and look for page errors.
