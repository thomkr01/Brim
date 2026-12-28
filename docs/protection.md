# Protection

[Back to the README](../README.md)

This page lists what Brim does to keep a server safe. You change every setting in the dashboard. The Protection group in the dashboard menu holds Lockdown, Panic Mode, the Golden Channel and the Quarantined list. Its switch is on by default. When you turn it off, Panic Mode does not start and the golden channel punishes nobody. Lockdown, the lock and unlock commands and the Quarantined list still work. Auto Setup and the Overview fix turn it on again. Auto Setup also turns the Logging switch on again, because it makes the log channels.

## Anti-nuke

A nuke is a mass ban, a mass kick, or many changes to channels, roles or webhooks. Brim counts these actions. It reacts when a count passes its limit.

- The account that did it goes into quarantine.
- A bot that nukes stays in the server. Brim empties its role and puts it in quarantine.
- Brim reverts what was deleted. A role that comes back gets its channels back too. Brim cleans the channels the attacker made.
- Optional: one quarantine channel, where quarantined members send plain text to staff, with a 2 minute slowmode. It is read only during a lockdown, panic mode or a raid.

## Panic mode

Panic mode starts when many accounts go into quarantine, or when Auto Mod punishes many members, in a short time. It locks the server for a short time, unless you turn that off. The categories you whitelist stay open for members, also when Brim can lock only later. If Discord does not answer, Brim says so in the log and tries the lock again until panic mode ends or staff unlock the server. At the end, Brim sends one report. It tells you who it contained and what it restored. One page holds both triggers and the response.

## Join gate and join raid

The join gate checks new accounts and bots. Brim logs each punishment with the reason. For a bot, the log shows who added it. When a raid starts, Brim can also lock the server: turn on "Lock the server during a raid" on the Join Raid page. The card "Accounts made close together" finds joiners whose accounts were made at about the same time. It has its own switch on the same page and one choice: Strict, Normal or Loose. The numbers behind the choice are under Advanced. Other numbers there show as Custom. The setup turns on "Suspicious accounts only": then only accounts that a flag finds count towards a raid, the same accounts that get the raid action, so ten friends who join together start none. Accounts that only look suspicious, such as those with no profile picture, count only when "Lock the server during a raid" is on or no flag is on. For accounts made close together, a group must hold the minimum matches plus 8% of the joins in the join history, so the young accounts of a busy server are no raid. With Normal, Brim looks for accounts made on the same day, also when that took many hours, and narrows to the hour only when the hour still finds nearly all of them. An account that joins more than once counts as one. During a raid, each new join makes Brim look at the earlier joins again, so the first accounts of a second group get the raid action too. The two parts are on the Server Joins page.

The join gate has a test mode. Brim then logs what the join gate would do and punishes nobody. Join raid, verification and the Raider List still work. The Overview shows a row while test mode is on. The "Turn off" button in the row ends it.

The join raid action "Log" is its test mode. Brim then logs the raid and punishes nobody. The Overview shows a row while it is on. The "Turn off" button in the row sets the action to "Ban", the default. A finished setup does the same.

## Golden channel

The golden channel is a trap. A hacked account writes in every channel. Whoever writes in the golden channel gets a punishment. The notice in the channel shows how many members it caught. Brim edits the notice after catches, at most once every 30 seconds. The golden channel has its own switch, and it runs while the Protection switch is on. The Moderation switch does not stop it.

The action "Log" is the test mode of the golden channel. Brim then logs who writes in it and punishes nobody. The Overview shows a row while it is on. The "Turn off" button in the row sets the action to "Softban", the default. While the golden channel is off, the Overview shows a row with "Turn on" and "Keep".

## Lockdown

Lock one channel or the whole server. A lock takes writing from your main roles and from @everyone. You can set a timer. Unlock puts back exactly what the lock changed.

- **Staff keep writing.** Roles with a staff permit write on during a lock of the server or of one channel, where they could write before it, also when they wrote through the members' role. A staff role above Brim's role is the exception: Brim cannot change it, so the server log and the lockdown check name it. While the channels are hidden, they see what they saw before. The unlock takes back what the lock gave them.
- **New members can verify.** The verification channel stays visible to @everyone, also while the other channels are hidden.
- **One channel.** The Lockdown page lists each locked channel with its own Unlock. The lock of a deleted channel ends by itself.
- **A channel you locked before stays visible.** When you lock one channel and then hide the whole server, members can still read that channel, but not write there. The server log names it. To hide it too, unlock the server and that channel, then lock again.
- **What Brim cannot give back stays.** Discord lets Brim give only a permission that Brim's own role has. The lock leaves the others, and the server log says which ones ("Lock Incomplete"). The Overview names them before a lock too. Give Brim's role Administrator to lock everything.
- **One refused role stops nothing.** Brim locks the rest, and the server log names each role and channel it could not lock. When Discord does not answer, Brim finishes the lock later. When you unlock before that, the server stays unlocked. This also holds for a lock that Auto Mod or a Discord AutoMod rule starts.
- **An unlock that Discord refuses is tried again.** Brim tries for about 15 minutes, and the log asks you to fix by hand what is left after that. The Lockdown page shows "Unlock not finished" meanwhile. When Discord does not answer at all, Brim goes on until it does, also at the end of a timed lock. New members are let in meanwhile, and you can start a new lock.
- **An unlock that stops halfway goes on.** Brim notes each part it has put back, so it does nothing twice. What you change in a locked channel in that time stays.
- **Discord pauses invites for 24 hours at most.** The kick lock goes on after that. The Lockdown page shows the pause only while it lasts.

## Verification

Members solve a captcha in Discord or on the web. Brim removes only members who could verify for the whole time limit without a break. After a timeout, a quarantine or a server-wide lock, and when Brim was offline or Discord had an outage in the server, the whole limit starts again. Brim makes a deleted verification channel again, and posts a deleted Verify button again. When members cannot verify (Brim may not give the role, there is no button, new members do not see the channel, a lock is on, or setup is still running), nobody is removed, and the Overview shows why. The time limit begins again when they can. A role that another bot gives at the join may show the channel too. Then the limit counts only for members who see the channel. The time when Brim is not connected to Discord does not count. A member who the web check put on hold waits for staff, with no time limit, also when verification is off for a while. When they press Verify or open the verify page again, they read that they are on hold and that staff will look at their account. Only they see it, and it does not say why. When you make the limit longer, the limits that run get the new length. The Verification Log tab shows each result for 30 days: who passed, who did not verify in time, who was blocked at web verification, possible alt accounts, and members whose roles could not be given.

The alt account finder works with web verification and is off by default. When it is on, Brim compares a new member's network and browser with the members of your server. The browser compare is on by default, and the verify page tells the member about it. A match goes to the Verification log as "Possible Alt Account". The log names only the new member: the other one may be a family member on the same network, so staff see who it matched on the Verification Log tab, which needs the Cases permit. "On a match" sets what Brim does: log only (the default, because families, schools and phone networks share addresses), hold the roles until staff let the member in with /verify, time out, kick or ban. It can also act on the other account. When the other member is banned in your server, that is likely ban evasion: "On a match with a banned member" sets its own action, for the new account only. Owners, Extra Owners, Trusted Admins and bots are never acted on. When two members are not alts, press "Not an alt" on the match in the Verification Log, or use /notalt: the pair never matches again. The Not an Alt tab lists the pairs, and Remove takes one off. "Also compare devices" (off by default) adds a code made from the member's device. The verify page says so above the button, and the member can verify without it. Phones of one model often give the same code, so a device match alone is only logged. Brim keeps only keyed hashes, never an address, while the member is in your server, and it never compares with other servers. A match is a hint, not proof: a shared computer, or someone who copies the browser id of another person, also gives one.

## More

- Auto slowmode for a channel that floods.
- Protected log channels. This covers the main log channel, the other log channels and the channel you picked for config changes. Brim makes them again when someone deletes them.
- Voice raid detection, and limits on mass voice disconnects and moves.
- Auto-dehoist removes symbols at the start of names.
- An NSFW image scan. It runs on Brim's own server.
- The Raider List. It is off by default. It acts on accounts that the bot owner confirmed from the reports of several servers.

## Undo

Brim can keep backups every 3 hours. You can browse a backup as a channel tree with its roles. Brim logs every action it takes. The Recovery group in the dashboard menu holds Backups, the Revert Center and History.

Next: [Moderation](moderation.md)
