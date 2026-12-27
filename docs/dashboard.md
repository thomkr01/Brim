# Dashboard

[Back to the README](../README.md)

You log in to the dashboard with Discord. Two-factor login protects the settings that matter most. Each staff member sees only the pages that their permits allow. A page they may only read has a grey link and tab, and its note names who may change it. A protection they may turn on but not turn off says so on its page. A settings field that you empty goes back to Brim's default. An empty field shows a grey hint that tells what Brim does then.

## Set up a server

- **Invite.** The "Invite bot" and "Add to server" buttons bring you back from Discord to the setup of the server you picked, already logged in. If the login fails, "Log in again" still brings you to that setup. Brim also sends the server owner a message with a button to the setup. When the owner's DMs are closed, the message goes to a channel of the server.
- **Setup wizard.** Set up in one click with the recommended settings, or choose them yourself in four short steps. Auto Setup builds the log channels, the roles and a safe channel layout in the background, so you can close the page. When something in Discord is in the way, such as a missing permission, the setup shows the one thing to do and goes on by itself when it is done. A lock on a channel is in the way too: unlock that channel first. Before the start, the setup shows a list of what changes for your members, as the server is at that moment. Setup first makes the verification channel and has Brim post the Verify button there. Only then does Verification go on. When the button is not there, or new members do not see the channel, Verification stays off, nobody gets a time limit and no channel is hidden; the result says so. On a server that has members already, Brim then gives them the Member role and shows how far it is. No channel is hidden before that, so on a big server it takes longer. The list before the start says about how many people get the role. On a server with only you, bots and people with Administrator, nobody is given a role. The result names what is on, and each thing that is left with a button for it. Staff below Trusted Admin can turn protections on here, but not off. The result says which parts only a higher level can turn on, and which parts are on but do not work yet.
- **Overview.** The first page of a server. It has a card for each module, and shortcuts to the Setup wizard and the pages you open most. It lists what is off, wrong or not working, with a Fix for each row and a Fix all. A part that you turned off is your choice: Fix all leaves it off, and Keep hides its row until you turn the part on again. One case is always a red row: Verification is off, but your channels are open only to the Member role. New members then see no channels, because nothing gives them that role. Verification that is on and lets nobody in has a red row too: the Member role has a dangerous permission or no permissions, or the role that Verification gives opens no channel. Its Fix repairs the role that Brim made, makes the channel, has the Verify button posted, and gives another role only the channels that Brim opened for the one before. The Fix that turns Verification on goes in the same order as setup. Auto Mod, the Raider List and Panic Mode have such a row too. While a setup runs, the Overview offers no Fix. The Overview also shows a security score. One row follows the daily database backup on the server: it shows the time of the last off-site copy, and warns when that copy is late, the last run failed, or no off-site copy is set up. The steps are in [DEPLOY.md](../DEPLOY.md), section 8.

## Channels

- **Channel Setup.** You edit channels and categories as a draft. For each one you pick who can see it and who can write in it. Under "Advanced", switches turn off what members can do there, such as Attach Files or Create Threads. All are on by default, as in Discord, and staff keep them. Brim checks the draft and sends it to Discord in one queue.
- **Edit in Discord.** A Trusted Admin, or a member with the permit "Edit Channels in Discord", can make, rename and move channels in Discord for 1 to 60 minutes. Brim makes a backup first and gives that person a temporary role. Anti-nuke leaves their channel work alone. At the end, Save sets who can see and write in the new channels, and Discard puts the saved layout back.
- **Layout Guard.** Brim puts its own channels back if someone changes them.

## Staff

- **Permits.** Owner, Extra Owner and Trusted Admin are the top levels. You add your own permits for staff groups and give them to Discord user IDs. A permit higher in the list outranks the ones below it.
- **Staff role.** An optional role that Brim gives to all staff.

## Recovery

- **Backups.** Browse a backup as a channel tree and load it. Export the settings to a file, or import them from one. The Owner and Extra Owners can export the server layout to a file: every role, channel and category with all their settings and permissions, the server settings and the pictures. The file leaves out members, bot roles and ticket and temporary channels. Load a layout file on another server to make it the same. Brim shows every change first, makes a backup before it starts, and then checks that the server matches the file. With the switch on it also deletes what the file does not have. Switches on the export add the server's emojis, stickers and soundboard sounds. A load adds the ones this server does not have under the same name, while it has room at its boost level, and forum tags and sounds then use the new emojis. Brim settings in the file are laid over this server's own, or over Brim's defaults on a new server, with the new channels and roles.
- **Revert Center.** Revert the actions of a member.
- **History.** Who changed what, and when: the settings, with a roll back, and everything else that staff did on the dashboard or with Brim in Discord, such as giveaways and form decisions. Brim makes no log channel for this. Only changes that can weaken the protection of your server, such as a part turned off, a new Trusted Admin or a deleted backup, also go to Discord: to the Config changes channel you picked on the Logging page, or else to the Brim logs channel.

## Tools

- **Bot settings.** The command prefix, slash commands, Brim's replies, message buttons and how long Brim keeps data.
- **Bot Profile.** The server owner and the Extra Owners give Brim its own nickname, bio, avatar and banner in that server. The bot owner sets the global status and activity.
- **Commands.** See [Commands](commands.md).
- **Motion.** In the account menu, each person sets the motion of the dashboard to On, Off or Follow system. Follow system is the start value: the dashboard moves less when the device asks for less motion. The choice is kept in the browser.
- **Update.** The bot owner installs a new release here. While the images of a new release are not ready, the page says where they are: checked, being built, or not built. The steps for the server are in [DEPLOY.md](../DEPLOY.md).
- **Servers badge.** `https://<your dashboard>/api/badge/servers` gives the number of servers your Brim is in, for a [shields.io](https://shields.io/badges/endpoint-badge) badge: `https://img.shields.io/endpoint?url=https://<your dashboard>/api/badge/servers`. It needs no login and holds only the number. The number changes once an hour.

Next: [Commands](commands.md)
