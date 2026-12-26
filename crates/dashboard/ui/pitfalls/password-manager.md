# The browser or a password manager changed a field

When: You add an input or a place for the app in `index.html`.
Do: Do nothing per field: `quiet` in `index.html` handles all of them.
Why: A password manager reads names and places.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### Fields that a password manager takes for a login

1Password (and LastPass, Bitwarden, Dashlane) guess a login form from field names, search boxes and code fields, even with no password field. It offered "Sign in" on most pages (Bot Profile has a "Bot name" field and a search box). The dashboard has no login form: sign-in is Discord OAuth.

*Avoid:* do nothing per field. `index.html` `quiet` gives every mounted `input` and `textarea` `autocomplete="off"` (unless it sets its own) plus `data-1p-ignore`, `data-lpignore`, `data-bwignore` and `data-form-type="other"`. The authenticator code field keeps `autocomplete="one-time-code"`. Never add a `type="password"` field. The Rescue Key is shown as text and claimed in Discord, so no dashboard field holds it. The e2e sweep fails on any field without those attributes; the real test is a person with the manager installed.
