# Facts about the live and browser tests

When: You run a live test, or prepare one.
Do: Use a separate test bot and server. Switch on what the scenario tests. Buttons, appeals, reports, Join Gate and DM tickets need a second human account. Do not poll hard.
Why: The live test uses real Discord.
Check: none, because these are facts and not mistakes.
Seen: tests.

## Cases

### `tests/e2e/deep.js`

**`tests/e2e/deep.js`** checks every write route for seven access levels, every page as every level, the owner's number fields, toggles, save and cancel, the server switcher, 2FA, Auto Setup, toasts, theme, mobile and hover contrast.

### `tests/e2e/run.sh` needs root Postgres, trunk and Playwright

**`tests/e2e/run.sh` needs root Postgres, trunk and Playwright**; the gateway is not covered by the Discord mock.

### Bots are exempt from a lot.

Webhooks owned by Brim or a verified bot are exempt, bot-authored commands are ignored and bots cannot press buttons. Coordinated spam, confirm buttons, appeals, reports, Join Gate and DM tickets need a second human account.

### Defaults are off on new servers.

Heat filters and anti-nuke start off, so a live scenario must turn on what it tests.

### Every bug from the deep test of 2026-11-10

**Every bug from the deep test of 2026-11-10** is listed with its cause in `tests/e2e/dashboard-deep-test-2026-11-10.md` of the archived old repository thomkr01/TommyBot. The UI ones (hover contrast, double page load, copy button, null number fields, `.row label` on the Import button) are in `crates/dashboard/ui/pitfalls/`.

### The live script shares the bot's token

**The live script shares the bot's token** and its rate limits. Cache channel and role lookups and wait longer instead of polling hard.

### The live test must not use the hosted bot's token or server.

The cloud env had the VPS bot's `DISCORD_TOKEN` and its only guild as `TEST_GUILD_ID`, so `live.sh` and the VPS bot both react to every attack. *Avoid:* a separate test bot (own Discord application) on a separate test server, or stop the VPS bot (`docker compose stop bot`) for the run.
