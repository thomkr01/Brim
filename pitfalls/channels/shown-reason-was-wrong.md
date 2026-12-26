# A check named the wrong cause or a false fault

When: A page tells the owner why a channel or role is not usable, or how it stands.
Do: When an input is missing, show no reason. Keep "Discord said wait" apart from "refused".
Why: A default stood in for the missing input.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup.

## Cases

### A Discord rate limit (429) while listing channels showed as "Give Brim Manage Roles" on an Administrator bot.

After a long Auto Setup, `GET /guilds/{id}/channels` answered 429; `info_access(...).unwrap_or(1)` counted the failed list as one refused channel, `move_catch` said "could not read or change it", and the warnings blamed Manage Roles. No overwrite was refused (the log had no "setting a channel permission failed"). *Avoid:* a failed list is not a refused channel: `open_channels` returns `skipped` with a wait-a-minute text, and the step and Fix texts say "refused or limited", never name Manage Roles. A new count of "failed" channels must come from real `put` errors only. Wizard (`sections::steps`, `open_channels`) and Overview Fix (`ops.rs` fix, `pages.rs` `refused`) share this.

### A failed permission lookup greyed usable channels.

The channel picker used `member_roles(..).unwrap_or_default`, so a failed lookup of Brim's roles judged it by @everyone only and disabled channels it can post in. *Avoid:* when an input to a permission check is missing, skip the check (no reason shown); never compute it from a default.

### Settings the score only warns about passed the "serious problem" check.

Verification level and content filter are `Warn` rows, and `layout::blocking` keeps only `Bad` ones, so a push could set both to off and save that as the correct layout. *Avoid:* compare a change to a guarded setting with live on its own (`roles::weaker`); a `Bad`-only filter is not a safety check for everything.
