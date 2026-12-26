# A login forgot where the person was going

When: You change an end of the login, also a failed one.
Do: Every end goes through `auth::login_failed` or the normal end, which keep the page.
Why: Only the good end kept it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP.

## Cases

### "Log in again" forgot where the person was going

Discord sends the person back with an error, for example after Cancel or an old login. The error page linked to the start of the dashboard. After an invite this meant: Brim was in the server, and the person stood on the start page with no setup.

*Avoid:* every end of a login goes through `auth::login_failed`. Its button keeps the page the person was going to, or the setup of the server that Discord names, and `login` checks that address again.

*Check:* the invite test in auth.rs, which also tries addresses of other sites.
