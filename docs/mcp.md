# AI connector (MCP)

[Back to the README](../README.md)

The AI connector is optional. It runs as the `mcp` service. It lets the bot owner ask an AI client about Brim: cases, settings, logs, appeals, notes, jobs and backups. Brim masks secrets and member names in the log lines.

- A client that sends a token uses a token from the dashboard page **MCP tokens**. It can read and propose changes.
- A client that logs in with OAuth goes through Discord. Only the user in `MCP_OWNER_ID` gets in. It can only read.

## A change takes two steps

1. The client proposes the change. Nothing changes yet. Brim sends the bot owner a DM with what will change and a 6-digit code.
2. The owner reads the DM and types the code to the client. Sensitive changes also need a code from the authenticator app.

Every read is listed on the History page. You can revoke a token at any time. Keep a token out of chats, screenshots and repositories.

The steps to turn it on and keep it safe are in [DEPLOY.md](../DEPLOY.md), section 6.
