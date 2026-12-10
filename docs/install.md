# Install and set up

[Back to the README](../README.md)

This page takes you from nothing to a running Brim on your own computer. To run Brim on a server with a domain, use [DEPLOY.md](../DEPLOY.md).

You need Docker with the Compose plugin and a Discord account. On Windows, run `docker` in PowerShell, from the repo folder.

## 1. Create the Discord app

Open the [Developer Portal](https://discord.com/developers/applications).

1. Select **New Application**. Copy the Application ID and the Client Secret.
2. Under **OAuth2 > Redirects**, add `<DASHBOARD_URL>/auth/callback`. For a local run, this is `http://localhost:8080/auth/callback`.
3. Under **Bot**, reset the token and copy it.
4. Under **Bot**, turn on **Server Members Intent** and **Message Content Intent**.

## 2. Add the bot to your server

Open this address. Replace `CLIENT_ID` with the Application ID.

```text
https://discord.com/oauth2/authorize?client_id=CLIENT_ID&scope=bot+applications.commands&permissions=8
```

Then move the role of the bot to the top of the role list.

## 3. Get the code and set it up

```sh
git clone https://github.com/thomkr01/Brim.git brim
cd brim
cp .env.example .env
```

Open `.env` and fill in the values below. Never share this file.

| Variable | What to put |
|---|---|
| `DISCORD_TOKEN` | The bot token |
| `DISCORD_CLIENT_ID`, `DISCORD_CLIENT_SECRET` | The Application ID and the Client Secret |
| `DASHBOARD_URL` | `http://localhost:8080` for a local run |
| `POSTGRES_PASSWORD` | A password for the database. Use letters and digits. |
| `DASHBOARD_DB_PASSWORD` | A password for the database role of the dashboard. Use letters and digits. |
| `BOT_DB_PASSWORD` | A password for the database role of the bot. Use letters and digits. |
| `FORMS_KEY` | A key of at least 32 characters. It is needed for anonymous forms. Never change it later. |

`.env.example` lists every other setting with a comment. All of them are optional. See [Settings](configuration.md).

## 4. Start Brim

```sh
docker compose up -d --build
```

Open `http://localhost:8080` and log in with Discord. The setup wizard starts from there.

## Daily use

```sh
docker compose logs -f bot     # follow the bot output
docker compose ps              # check that the services run
docker compose down            # stop (add -v to also delete the database)
```

## Next

- [Run Brim on a server](../DEPLOY.md)
- [Commands](commands.md)
- [Build without Docker and run the tests](development.md)
