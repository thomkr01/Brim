# A one-click action left the page on old settings

When: A button changes settings on the server outside the normal save.
Do: Send it through `common::post_fresh`, which reads the settings again.
Why: The menu and the notes keep their own copy.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A one-click setup left the menu and the off note on the old state.

The ticket setup saved the config on the server and reloaded only its own form; the menu switch and the "Tickets is off" note read the one config signal (`modules::Cfg`), which a save from the page updates but a server-side change did not. *Avoid:* every one-click setup goes through `common::post_fresh`, which reads the config again into that signal (`Cfg::reload`) after a change. A new server-side change of the config from the dashboard uses `post_fresh` or calls `Cfg::reload`.
