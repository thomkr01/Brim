# Settings in `.env`

[Back to the README](../README.md)

Settings are environment variables in the file `.env`. `.env.example` lists all of them with a comment. Per-server settings are in the dashboard, not here. The dashboard access rules are in `crates/dashboard/README.md`.

## You must set

| Variable | Purpose |
|---|---|
| `DISCORD_TOKEN` | The bot token |
| `DISCORD_CLIENT_ID`, `DISCORD_CLIENT_SECRET` | Dashboard login |
| `DASHBOARD_URL` | The public address of the dashboard. It must start with `https://` on a server. |
| `POSTGRES_PASSWORD` | The password of the bundled database (Docker) |
| `DASHBOARD_DB_PASSWORD`, `BOT_DB_PASSWORD` | The passwords of the database roles of the dashboard and the bot (Docker) |
| `FORMS_KEY` | The key for anonymous form answers. Never change it. |
| `DATABASE_URL` | The database connection (without Docker, instead of the passwords) |

## Optional

| Variable | Purpose |
|---|---|
| `DASHBOARD_PORT` | The host port of the dashboard in Docker. Default 8080. |
| `SUPPORT_URL` | The link behind the Support buttons |
| `TURNSTILE_SITE_KEY`, `TURNSTILE_SECRET_KEY` | Web verification with a Cloudflare Turnstile check |
| `NSFW_THREADS` | CPU threads for the NSFW image scan, 1 to 8 |
| `RUST_LOG` | How much the bot logs. Default `info`. |

Server settings (tunnel, AI connector, backups, image tag) are in [DEPLOY.md](../DEPLOY.md).

Next: [Build and test](development.md)
