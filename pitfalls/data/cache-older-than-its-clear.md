# A cache kept a value that was already cleared

When: You fill a cache after an await, or drop entries when something changes.
Do: Use a generation number that each clear raises, and store only under the generation at which the read began. A failed read never replaces a good entry. A command gate reads `app.level` fresh.
Why: The read began before the change and ended after it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: database, jobs.

## Cases

### A cache filled after an await kept an older value than the NOTIFY that cleared it.

`App::cfg` read the newest config, awaited, then inserted it. A save whose NOTIFY removed the entry between the read and the insert left the older config cached until the next save. *Avoid:* the config cache has a generation that every forget moves, and a load caches only under the generation it started with (`CfgCache`). Any lazy cache with an external invalidation needs the same.

### A failed look-up replaced a good cached value with an empty one.

The sponsor picture is cached in memory for hours. *Avoid:* never store the result of a failed fetch over a good cache entry. On a Discord error (5xx, 429, timeout) keep the old picture and ask again in a few minutes. Only a first look-up that fails stays empty.

### A guild_info refill put back what an invalidation removed.

A cache miss made four REST reads and inserted with no check, so an owner transfer or role edit that invalidated during the reads was lost for 5 minutes. *Avoid:* generation rule as `lockdown::LOCKS`, per guild: invalidations bump that guild's entry in `hierarchy::GENERATION` under the `guilds` lock, and a fill is kept only when it did not change. A global counter made one server's events discard the fills of all others.

### A kept permit level must not gate a command.

`App::cached_level` lives 5 s in the bot's memory and is dropped on member events, but the dashboard (another process) and the owner commands change permits without telling it. A moderator whose permit was just removed could still run `ban` for up to 5 s. The cache saved only 2 statements per command. *Avoid:* command gates read `app.level` fresh; only paths that are not a permit gate (log filters, anti-nuke immunity) use `cached_level`.
