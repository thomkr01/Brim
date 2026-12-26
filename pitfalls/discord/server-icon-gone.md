# An old server icon could not be read back

When: Code shows or restores an icon by its hash.
Do: Use `brim_antinuke::icon_url` and Brim's own copy (`guild_icons`).
Why: Discord deletes the old file.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Discord calls.

## Cases

### A server icon is downloaded from a stored hash.

The icon revert fetches the old icon by the hash in `action_log.inverse`, which anyone with database or revert access could shape into another path.
*Avoid:* build the URL only with `brim_antinuke::icon_url` (`a_` + 32 lowercase hex, fixed CDN host) and fetch through `discord_api::icon_data_uri`: client with a timeout, no token, refuse a redirect off the CDN, `image/*` only, 10 MB cap while reading. Bot and dashboard share it.

### The old server icon is gone from the CDN.

The icon revert never worked live: Discord's CDN answers 404 for an icon hash the moment the server icon changes, so the report said "Could not undo: Put the server icon back". Root cause: the design assumed the CDN keeps old hashes. *Avoid:* Brim keeps its own copy (`guild_icons`, migration 3929): `welcome::save_icon` saves the current icon at GuildCreate and on every GuildUpdate, and a backup saves the icon it names. The anti-nuke revert (bot and dashboard) and the backup restore read the copy first through `discord_api::stored_icon` and fall back to the CDN only for the live icon. Kept per server: the newest 3, every icon a backup names and every icon an anti-nuke revert row (`action_log`) names, so an attacker's many changes cannot push out the icon from before the attack; the purge removes the rest with the guild. The save runs in the background so a slow CDN does not hold up GuildCreate, and a restore whose icon copy is gone says so. A backup without an icon never removes the live one. The bot revert, the dashboard revert center and the backup restore are the only places that set a server icon.
