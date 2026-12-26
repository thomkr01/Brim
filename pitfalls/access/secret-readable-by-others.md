# A secret was readable in a table, a log or the AI connector

When: You store or log a secret, show logs through MCP, or add an MCP login.
Do: Seal it. Mask first, then filter. Log the path, never the query. Before you seal a column, find every reader of the table.
Why: The secret passed a place that was built for normal text.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP.

## Cases

### Log lines served to the AI connector kept login codes, state and session ids.

Request spans logged the full URI, so `/auth/callback?code=...&state=...` and member search text went into the files `logs_tail` reads. `redact` masked only tokens and URLs. *Avoid:* request spans log the path, never the query. A new secret kind that can reach a log line gets a pattern in `mcp::tools::SECRETS` and a case in `masks_secrets`.

### MCP `logs_tail` filtered before it masked, and read whole files.

`contains` matched the raw line and `redact` ran after, so `contains: "postgres://user:a"` revealed a masked password one character at a time. Each hourly file was read whole. *Avoid:* mask first, then filter (`tools::tail`); read at most the last 64 MB of a file (`read_end`) and say in the answer that older lines were not read. That notice is a line too, so the stop test is `>= n` plus a truncate.

### One fixed MCP token read and wrote everything, and the AI saw more than it needed.

`MCP_TOKEN` in `.env` was shared by every AI client, could only be changed on the server, and its holder read every server with no trace staff could see; the OAuth login got the write tools too; the AI read NSFW scan rows and member ids and names in log lines. Access was granted per installation, not per client, and reads were not logged.
*Avoid:* every MCP login is a dashboard token (`tbmcp_`, checked by hash through `mcp_token_name`, revoked on the dashboard and refused at once) or an OAuth login that only reads (no write tools listed, a write call refused); writes forward the caller's own token, so the dashboard checks the same login. Each read of a server writes `mcp_reads` before the answer goes out; a read the log cannot record is refused. The MCP role writes only that insert, in an explicit `SET TRANSACTION READ WRITE` (its default is read-only); the grant names only `guild_id, tool, via` (with its own `id` or `at` it could block or bury the real rows); only tools that take a `guild_id` log it, and `jobs` without one logs every server it listed. `mcp_token_name` is SECURITY DEFINER with `public.mcp_tokens` and `pg_temp` last, so a temp table cannot shadow it; a token of the wrong shape is refused before any query. A Raider List verify acts like a confirm, so it alerts too. `redact` masks member ids and names and keeps server, channel, role and message ids. The owner gets a security alert DM (a queued `raider_notify` job, so it outlives an update's restart) on Raider List confirms, updates and token changes (owner decision).

### Sealing one side of a shared table breaks the other side.

`message_webhooks` is read by the dashboard's Message Builder and by the bot's Feeds (`crates/bot/src/feeds.rs`), one row per channel. Sealing its tokens only in the dashboard would hand the bot `s1:...` as a webhook token; Discord answers 401, not Unknown Webhook, so Feeds never makes a new one. The bot has no client secret. *Avoid:* before changing how a column is stored, grep every crate for the table. These tokens stay plain until the bot can open them too.

### The rescue authenticator secret sat in plain text next to the key's hash.

A database read alone gave the second factor of a rescue claim. *Avoid:* a secret that only the key holder needs is sealed with the key (`ops::seal`, opened at claim time). The row keeps only the hash. Older rows stay plain until the owner makes a new key.
