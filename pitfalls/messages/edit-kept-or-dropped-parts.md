# An edit kept a part that should go, or broke the older version

When: You edit a posted message, or add a key to a saved row.
Do: Name each part that can be cleared (`content: ""`). Write a new key only when it holds something. A list whose key is missing keeps its stored value.
Why: Discord and the older image read a missing part in their own way.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: message limits and logs, permits.

## Cases

### A compact lock refusal was empty after an embed-only edit.

The editor saves an embed without text, and compact replies send only the text, so Discord refused the message. *Avoid:* when a saved copy has no text, take `reply::default_line`. Test: `an_embed_only_refusal_keeps_its_sentence`.

### A copy with only {text} dropped the fields of a log.

A copy of a facts entry replaced the log's fields, so `{text}` (only the description) lost "Status:", "Reason:" and others.
*Avoid:* a copy that shows `{text}` keeps the fields; test `a_text_frame_keeps_the_fields_of_the_log`.

### A missing key wiped data.

`write_permits` read a custom permit without `members` as "no members", so an old UI tab or older MCP client that saved a permit cleared everyone listed. *Avoid:* a new list field on a saved object keeps its stored value when the key is missing or `null`; only an explicit list, `[]` too, changes it.

### A new key in a saved row broke the previous image.

Saving `"components": []` on every message made the previous image (after a rollback) refuse to save or duplicate any of them; its check allowed only `content` and `embeds`.
*Avoid:* write a new key only when it holds something. Only messages that use a new feature (buttons, "when sent" footer time) are ones a rollback cannot handle; the PR says so.

### An edit in place keeps the text it does not name.

The post sent no `content` when the text was empty, so editing a message posted with text left the old text on Discord while the dashboard said "edited".
*Avoid:* a PATCH of a message names every part the saved version can clear (`content: ""`); a new post may leave empty parts out. The appeal log edit keeps the text on purpose; other dashboard PATCH calls edit channels, roles, rules, not messages.
