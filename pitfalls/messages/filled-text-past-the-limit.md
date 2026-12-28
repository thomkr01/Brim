# A filled value broke the message or its limits

When: You fill variables into a message, title, button or footer.
Do: Fill first, then cut each part to its Discord limit and remove empty parts. Never write the unfilled body over the filled one.
Why: The template was checked and not the result.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Message Builder, message limits and logs.

## Cases

### A bot message copy with an empty footer or author made Discord refuse the whole message.

`botmsg::render` dropped an all-empty embed and an empty description, but kept `{"footer": {"text": ""}}` or an author with no name. Discord answers 400 and the DM or ticket message is lost; the ticket footer code also saw "a footer" and left out the server footer. *Avoid:* after filling, `render` removes every embed part whose text is empty (description, footer, author); `render` is the only place that fills these templates (test: `tickets::msgs::tests`).

### A value filled into a message pushed it past Discord's limits.

Variables and role mentions differ in length from their tokens, so a text that passed the save check could be refused at send time, and `{guild.icon}` with no icon was sent as an image link. *Avoid:* cut every filled text to its Discord limit after filling, cut member-chosen values to 100 characters, and leave out an image slot whose filled value is not an https link.

### An edit in place sent the raw text.

The edit path of publish replaced the filled `content` with the saved text so it could clear old text, which posted `{guild.name}` as typed. *Avoid:* only default a missing key; never overwrite a filled body with the saved one.

### Case and proof lists failed with long reasons.

Ten reasons of 1000 characters, or a few long proofs, went into one message, and Discord refused it. *Avoid:* a list clips each line (`modview::LISTED_REASON`) or stops with "and N more". Test: `case_and_proof_lists_fit_one_message`.

### The nuke owner DM went over 2000 characters.

The `AddRoles` undo text named every role in a long sentence, so a big revert made the DM fail. *Avoid:* keep each undo text short, and test the DM at the list cap.
