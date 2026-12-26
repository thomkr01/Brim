# A check was made in the browser, or too late in the handler

When: You add a confirmation, a permission bar or a limit to a dashboard action.
Do: Check it on the server too, access first, then the body. A check that must come before the body is a `route_layer`. The bar is that of the bot's own command.
Why: The page looked safe, and the route trusted it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server.

## Cases

### A body extractor answers before the handler's own check.

The "not through the tunnel" check sat inside the handler, after `Json(..)`, so a request without a JSON body got 415 instead of 404 and the route showed it exists. *Avoid:* a check that must refuse before anything else is a `route_layer` middleware, not the first line of the handler.

### A filter meant for display also weakened the check.

Member overwrites were left out of the issue list so they would not make rows pulse, which also let a dangerous member overwrite through Push. *Avoid:* filter for display where it is shown. The list that decides keeps every row.

### A Trusted Admin could write a never-saved owner section.

To let a Fix set the first quarantine role, a null section counted as `{}` in `bars::only_keys_changed`. So a write of `{}` over null looked like "only the quarantine role changed" (nothing changed) and got the Trusted Admin bar instead of the section's own bar; the e2e matrix caught it. *Avoid:* "nothing changed" includes null to `{}` and returns the section's own bar first (`bars::change`); a lower bar is only for a write that really changes the named keys.

### Check access before you look at the body.

`put_section` and `import` validated the input before the level check, so someone without access learned the shape of a section from the error. *Avoid:* call `require` first, then validate. Import needs the bar of the sections it changes, which it knows only after validation, so a file that fails shows its error only after `named_bar` (the bar of every section the file names) is met.

### Dashboard twins of bot actions were weaker: appeal blacklist and pinging messages.

The appeal blacklist add and remove routes needed only an Editor, with no `appeals` permit and no panic mod lock, while the bot's Deny + Blacklist button needs both. Send and Edit of a built message checked only the webhook case, so an Editor could send a Trusted Admin's @everyone message again and again. Appeal answers went into the staff log as raw markdown. *Avoid:* a route uses its bot twin's checks (`reviewer` and `mod_lock_guard`; the page access follows the route). Send and Edit refuse below Admin when the allowed mentions name anyone (`pings_members`: `parse`, `users` or `roles` not empty), the same bar as saving. User text in an embed goes through `msgvars::escape`.

### Only the browser checked the typed server name before a delete.

`purge` checked Owner level, 2FA and the physical owner, but a direct call skipped the name PRIVACY.md promises. *Avoid:* a confirmation that the notice or the UI names (a typed name, a code) is also checked on the server, after the access checks so a refused user still gets 403.
