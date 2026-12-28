# Automod

[Back to the README](../README.md)

Auto Mod is a module with four parts: General, Filters, Discord and Allow lists.

## Heat

Brim gives every message a heat score. Spam, mentions, links, invites, capital letters, emojis and more add heat. At 100, Brim acts: the member gets a strike, and strikes give timeouts. Heat cools down each second. You can change the limit and the cooling on the Auto Mod page.

- Strikes grow with each repeat. The punishment grows with the strikes.
- Brim finds spam that many accounts send together.
- Brim reads QR codes in images. This stops fake login codes that steal accounts.

## Filters

Spam, invite links, malicious links, NSFW links, and your own word and link blacklists.

## Discord AutoMod

You can control the rules of Discord's own AutoMod from the same page.

## Test mode

Turn on "Test mode" on the General page to try your settings first. Brim then logs what Auto Mod would do. It deletes no messages, gives no strikes and punishes nobody. It also holds back Brim's own actions on Discord AutoMod rules, but Discord still blocks what those rules match. The Overview shows a row while test mode is on. The "Turn off" button in the row ends it.

A Trusted Admin or higher can change test mode, with 2FA.

## What the member hears

When Auto Mod warns, times out, kicks or bans a member, Brim sends the member a DM with the reason. This is also so for Brim's own actions on Discord AutoMod rules. After a ban, or a timeout longer than 5 minutes, the DM also tells how to appeal, when appeals are on. The switch for punishment DMs and the switch for the reason are on the Settings page of the Moderation module. You can change the texts on the Default messages page.

## Allow lists

The Allow lists name the members, channels, categories and webhooks that Auto Mod leaves alone. Staff get the Automod Immunity flag on a permit instead.

## Panic mode

When many members get a punishment in a short time, Panic Mode can start. You set it on the Panic Mode page under Protection. See [Protection](protection.md).

Next: [Messages](messages.md)
