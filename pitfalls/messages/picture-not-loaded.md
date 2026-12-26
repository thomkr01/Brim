# A picture was reported wrong

When: Code checks if Discord loaded a picture.
Do: Read the answer after a send. Width 0 at first means "not yet": read again after 2 s and 3 s.
Why: Discord loads pictures after the answer.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Message Builder.

## Cases

### A picture Discord showed was reported as not loaded.

Discord answers a send before its image proxy has fetched a link it has not seen, so the answer had width 0 and the Sent log said "Discord could not load the big image" while Discord showed it seconds later (bot and webhook alike). *Avoid:* width 0 in the first answer is "not yet", not "failed": read the message again (after 2 s, then 3 s) before warning; keep the first answer only when it cannot be read back.

### A picture showed in the preview but not in Discord.

The browser loads a link that Discord's image proxy cannot (a site that answers Discord's fetch with 403), so the preview looked right and Discord silently showed nothing. The preview also drew the thumbnail top left (a `float` inside a flex column), not top right. *Avoid:* after a send or edit, read Discord's answer: an image slot with width 0 was not loaded, so say which slot and why. The preview uses the same layout classes as the editor (`.embed.th` + `.thumbslot`), never its own copy.
