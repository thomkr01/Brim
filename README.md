<p align="center"><img src="assets/banner/readme-header.png" alt="Brim, a smirking orange-capped mushroom. Sleep. Brim doesn’t." width="800"></p>

<p align="center">
  <b>The Discord security and moderation bot that reacts in seconds.</b><br>
  Stops raids, nukes and spam. Puts back what an attacker broke. Free, with every feature.
</p>

<p align="center">
  <a href="https://github.com/thomkr01/Brim/releases/latest"><img alt="Latest release" src="https://img.shields.io/github/v/release/thomkr01/Brim?label=release&labelColor=232326&color=ff6a1a"></a>
  <a href="https://github.com/thomkr01/Brim/actions/workflows/ci.yml"><img alt="Checks" src="https://img.shields.io/github/actions/workflow/status/thomkr01/Brim/ci.yml?branch=main&label=checks&labelColor=232326"></a>
  <a href="LICENSE"><img alt="Apache License 2.0" src="https://img.shields.io/badge/license-Apache_2.0-3d3d44?labelColor=232326"></a>
  <img alt="Written in Rust" src="https://img.shields.io/badge/written_in-Rust-3d3d44?labelColor=232326">
  <img alt="Self-hosted with Docker" src="https://img.shields.io/badge/self--hosted-Docker-3d3d44?labelColor=232326">
  <img alt="Free, every feature" src="https://img.shields.io/badge/free-every_feature-3d3d44?labelColor=232326">
</p>

<p align="center">
  <a href="docs/install.md"><img alt="Install Brim" src="https://img.shields.io/badge/INSTALL_BRIM-FF6A1A?style=for-the-badge"></a>
  <a href="DEPLOY.md"><img alt="Run Brim on a server" src="https://img.shields.io/badge/RUN_ON_A_SERVER-232326?style=for-the-badge"></a>
  <br>
  <a href="https://brim.thomkr.com"><img alt="Brim website" src="https://img.shields.io/badge/brim.thomkr.com-232326?style=flat-square"></a>
  <a href="https://discord.gg/tWnpKSZxPA"><img alt="Join the Brim Discord server" src="https://img.shields.io/badge/Discord-5865F2?style=flat-square&logo=discord&logoColor=white"></a>
</p>

<p align="center"><img src="docs/images/front.png" alt="The Brim website front page" width="100%"></p>

[Brim](https://brim.thomkr.com) is a Discord bot written in [Rust](https://rust-lang.org/). It is one small program that reacts while an attack is still going on. You change every setting in a web dashboard, so you do not have to learn commands.

- **Stops attacks.** Anti-nuke, panic mode, join raid detection, lockdown and automod.
- **Undoes damage.** Backups, automatic revert of deleted channels and roles, and a log of every action.
- **Limits staff.** Moderators work with permits, not with dangerous Discord permissions. A hacked staff account can do little.
- **Survives restarts.** Timed locks, temp bans and half-finished reverts continue where they stopped.
- **Costs nothing.** No premium tier. Every feature works on every server.

## See it

<table>
  <tr>
    <td width="50%"><img src="docs/images/overview.png" alt="Overview page"><br><b>Overview.</b> Brim shows what is off or wrong. One click fixes it.</td>
    <td width="50%"><img src="docs/images/messages.png" alt="Message builder"><br><b>Message builder.</b> Edit on the left. See the Discord message on the right.</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/permits.png" alt="Permits page"><br><b>Permits.</b> Staff get only the rights you give them.</td>
    <td width="50%"><img src="docs/images/automod.png" alt="Auto Mod page"><br><b>Auto Mod.</b> A heat score for spam, mentions and links, with strikes.</td>
  </tr>
  <tr>
    <td width="50%"><img src="docs/images/channel-setup.png" alt="Channel Setup page"><br><b>Channel Setup.</b> Edit channels as a draft. Brim checks it before it reaches Discord.</td>
    <td width="50%"><img src="docs/images/phone-overview.png" alt="The dashboard on a phone" width="260"><br><b>On a phone.</b> The dashboard works on a small screen too.</td>
  </tr>
</table>

## Features

| Area | What it holds |
|---|---|
| [Protection](docs/protection.md) | Anti-nuke, panic mode, join gate, join raid, golden channel, lockdown, verification, protected log channels |
| [Moderation](docs/moderation.md) | Ban, kick, timeout, warn and quarantine, cases, notes, appeals, reports, tickets |
| [Automod](docs/automod.md) | A heat score, strikes, QR code reading, Discord AutoMod rules |
| [Messages](docs/messages.md) | Bot messages with live preview, buttons, schedules, sticky messages, feeds |
| [Community](docs/community.md) | Greetings, giveaways, forms, reaction roles, sticky roles, temporary voice channels, invite tracking, logging |
| [Dashboard](docs/dashboard.md) | Setup wizard, Overview with Fix and Fix all, Auto Setup, Channel Setup, Edit in Discord, Layout Guard, permits, two-factor login |
| [Commands](docs/commands.md) | Slash commands and the `t!` prefix, and what you can change for each command |
| [AI connector (MCP)](docs/mcp.md) | Optional. The bot owner asks an AI client about cases, settings and logs |

## Install

Brim runs in Docker. You need Docker with the Compose plugin and a Discord application.

```sh
git clone https://github.com/thomkr01/Brim.git brim
cd brim
cp .env.example .env
docker compose up -d --build
```

Fill in `.env` before the last line. [docs/install.md](docs/install.md) shows how, step by step. To run Brim on a server with a domain, read [DEPLOY.md](DEPLOY.md).

## Learn more

- [Install and set up](docs/install.md)
- [Run on a server](DEPLOY.md)
- [Settings in `.env`](docs/configuration.md)
- [Build and test](docs/development.md)
- [Changelog](CHANGELOG.md)
- [Privacy](PRIVACY.md) and [Terms](TERMS.md)

## License

Brim's source code is open source under the [Apache License 2.0](LICENSE). Any use of this code must keep the [NOTICE](NOTICE) and give credit to the Brim project with a link to this repository. The Brim name, mascot and artwork are not under that licence: use them only with an unchanged copy of Brim that you host yourself (see NOTICE).

## Support

Ask a question on the [Brim Discord server](https://discord.gg/tWnpKSZxPA). Report a bug, send an idea or open another issue with a [form](https://github.com/thomkr01/Brim/issues/new/choose). To help with the code, read [CONTRIBUTING.md](CONTRIBUTING.md). To report a security problem, read [SECURITY.md](SECURITY.md).
