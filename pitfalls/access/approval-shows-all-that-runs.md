# An approval showed less than it approved

When: A person approves a change that the MCP or another person made.
Do: Show everything that runs, or refuse and ask for smaller parts. Drop input that is not used.
Why: The text was cut to fit.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP, web app.

## Cases

### A Rename approved an unreviewed AutoMod rule

The pencil sent the whole rule through `PUT`, and the server approves the rule on every save, so one click approved a change made in Discord without review. Bulk Activate/Deactivate fired all requests at once, each with its own reload, and a refused switch (already changed in Discord) reloaded nothing.
*Avoid:* a paused rule is renamed only through "Review and approve". Bulk actions run one after another, then reload once whatever the answers were, and show every error.

### An approval showed less than it approved.

The MCP code DM cut the change at 1500 characters, so the end of a long change was approved unseen. Same class: `embed_post`'s DM showed only `{repost}` and not the embed it posts; a rollback's preview diffed the permits copy in the last config version instead of the live tables (a rescue-claimed Extra Owner was removed without showing); the embed could be edited between the DM and the code; a `target` on an action without `{t}` in its path was never checked but went into the DM's inline code, so backticks and a fake block could reshape it. *Avoid:* an approval shows all of what runs or refuses (propose says "split it"). Drop input an action does not use before it reaches the approval. Preview what the action really reads (the stored embed, live permits). Store a hash of what was shown and refuse at confirm (`stale`) when a fresh preview differs (migration 3100 `preview_hash`).
