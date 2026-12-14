# Community

[Back to the README](../README.md)

Community is one module with a switch for each part.

- **Greetings.** Brim says hi when a member joins. It waits for verification and stays silent during a raid. You can also turn on bye for a member who leaves.
- **Giveaways.** Members enter with a button or a reaction. Brim draws the winners.
- **Forms.** A member answers in a Discord pop-up, one question at a time in DMs, or on a web page after a Discord login. A form can be anonymous. Where a form allows it, banned and quarantined members can answer on the web page.
- **Reaction roles.** Members pick roles with buttons, menus or reactions. This part is off until you turn it on.
- **Sticky roles.** A member who comes back gets their safe roles again. Leaving does not remove a Muted role.
- **Temporary channels.** The dashboard has this page under Messages. A member joins a create channel and gets a private voice channel with an owner panel. The panel shows only the button that fits: Lock or Unlock, Hide or Show, Limit, Transfer, and Claim while the owner is away. The owner types `/voice invite` or `/voice remove` in the channel's chat to let members in or keep them out. The name comes from the dashboard setting. A server lock closes these channels too when "Lock voice too" is on.
- **Invite tracking.** `/invites` shows who invited whom. It is on by default; the switch is on the Miscellaneous page.

Tickets are their own module: see [Moderation](moderation.md).

## Logging

Brim logs message, member, role, channel, voice and moderation events in tidy embeds. It sends them only to private log channels. Giveaways, temporary voice channels and dashboard changes can each have their own channel.

Next: [Dashboard](dashboard.md)
