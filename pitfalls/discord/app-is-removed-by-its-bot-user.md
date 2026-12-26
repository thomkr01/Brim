# An app could not be removed through its integration

When: Code removes an app or a bot that somebody added.
Do: Use `brim_antinuke::app_removal`: it kicks the bot user of the app.
Why: A bot may not delete the integration of another app.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Discord calls.

## Cases

### A bot cannot delete another app's integration.

`DELETE /guilds/{id}/integrations/{id}` with a bot token answers 403 Missing Access (50001), even with Administrator. The anti-nuke undo "Remove the new app" never worked.
*Avoid:* `brim_antinuke::app_removal` looks the integration up and kicks the app's bot user, which removes the app. An app already gone counts as undone. An app with no bot user can only be removed by a person; the report says where (Server Settings > Integrations). Only `antinuke::remove_app` and the dashboard `ops::run_inverse` remove an app.
