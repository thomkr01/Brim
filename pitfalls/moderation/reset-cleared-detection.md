# A command reset more than it said

When: A command or fix clears caches or state.
Do: Clear caches only. Heat, counts and strikes stay.
Why: All of it is "memory".
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: moderation.

## Cases

### `t!tshoot` reset anti-nuke and automod heat.

Anyone with a permit could clear `nuke_heat`, `heat`, `pings` and `mentions` for the whole server, so mixed actions never reached the heat trip. *Avoid:* a cache reset clears caches only (`invalidate_guild`, `forget_cfg`); detection state is never reset by a command.
