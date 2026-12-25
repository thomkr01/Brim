# Moderation

[Back to the README](../README.md)

## Punishments

Ban, kick, timeout, warn and quarantine work by mention, name, tag or ID. A raw ID or a name asks Yes or No first. The member gets a DM before the punishment. One switch turns the DM off. Each result shows what worked, what failed and whether the DM arrived.

`clearstrikes` makes Brim forget the Auto Mod strikes of a member.

On the dashboard, an open ban case has an Unban button and an open quarantine case has a Release button. The Quarantined page under Protection lists every member in quarantine now, each with Release. Both ask for your 2FA code and do the same as the `unban` and `unquarantine` commands: the same permit, case, DM and mod log. If Brim cannot do it, the mod log says why.

## Cases and notes

- Every punishment is a case. You can search the case history. A search for a member also shows their Auto Mod strikes and their warn points.
- A case can hold several proofs. A proof can be a link, a short text or a file.
- Staff notes keep their full edit history. A sweep of a whole server always asks first.

## Appeals and reports

- A member can appeal a ban or a timeout.
- A report button lets a member tell staff about a message or a member.

## Tickets

A member sends a DM to Brim to open a ticket with any server they share with Brim. Staff answer in a private channel. Tickets have anonymous replies, snippets, greeting and closing messages, a blacklist and full transcripts. Staff can also build ticket panels on the dashboard.

## Purge, invites and statistics

- Purge recent messages by user, type, role or text.
- Invite tracking shows who invited whom. `/invites` shows a leaderboard and your own invite links.
- The Statistics page has three tabs: graphs of the whole server, what each staff member did, and the newest actions.

The moderation settings are on the Settings page of the Moderation module: how moderation commands work and DM members, the default timeout, warn points and their actions, invites and the ban appeal message.

## Who may do what

Staff work with permits, not with Discord permissions. A permit comes from the Permits page and goes to Discord user IDs. A page on the dashboard shows only what the permits of the member allow. See [Dashboard](dashboard.md).

Next: [Automod](automod.md)
