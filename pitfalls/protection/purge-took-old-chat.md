# A purge after a punishment deleted old chat

When: A punishment ends with a purge of the member's messages.
Do: Use `purge_user`; it deletes only the last 5 minutes (`PURGE_RECENT_SECS`).
Why: "The last N messages" reaches far back for a quiet member.
Check: none, because it is one function; each caller of `purge_user` gets the limit.
Seen: Auto Mod links.

## Cases

### A purge after a punishment deleted old chat.

"Purge last 100" deleted the member's last 100 messages, also ones from weeks ago. *Avoid:* `purge_user` deletes only messages from the last 5 minutes (`PURGE_RECENT_SECS`).
