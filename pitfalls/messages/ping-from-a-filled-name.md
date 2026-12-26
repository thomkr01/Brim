# A filled value could ping people

When: You build the allowed mentions of a message.
Do: Take them only from the author's own template.
Why: A member can have the name `@everyone`.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Message Builder.

## Cases

### "Allow @everyone" let a filled-in name ping everyone.

`allowed_mentions.parse = ["everyone"]` applies to the text after variables are filled, so a server or display name containing "@everyone" pinged the whole server. *Avoid:* build pings only from what the author's own template contains; add "everyone" only when the template itself has @everyone or @here.
