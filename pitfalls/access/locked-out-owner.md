# An owner could not get back in without the server

When: You change login, 2FA or the rescue way.
Do: Try the way back: lost phone, lost account. Two codes on one phone have two names. Every text says what to do, in English.
Why: Only the normal login was tried.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP.

## Cases

### A lost authenticator needed SSH.

The only way back from a lost phone was the SQL of DEPLOY.md section 9. A reset on the dashboard must not open a gap: a stolen session alone must not change the 2FA, and the account must never be without 2FA. *Avoid:* the reset needs the Rescue Key and its own authenticator code (`use_key`, the same check as Secure my account). The new secret is sealed in `dash_totp_reset` for that session only and for 10 minutes; the old 2FA stays until a code of the new secret is right, and the confirm takes only the secret it checked, so a second start in between is never confirmed. A reset logs out the other logins, DMs the account and the bot owner and posts a log line; 3 resets a day. A deleted person's held reset goes with `forget_logins`. *Check:* `a_reset_needs_the_key_and_a_new_code_and_never_leaves_no_2fa` in `secure.rs`; `every_secret_column_is_listed` and the person data list test catch a new column.

### The MCP login pages were in Norwegian.

The OAuth callback's error pages (`oauth.rs`, "timed out", "cancelled", "not the bot owner") were written in Norwegian, so an owner or a self-hoster could not read why a login failed. Root cause: text in early code was not checked against the English-only rule. *Avoid:* every text a person reads is English, also on pages that show only when something fails; grep a new crate for non-English words (`æ`, `ø`, `å`, `ikke`) before it lands. Checked: the dashboard and the bot have no other such text.

### Two authenticator entries with one name.

The login 2FA and the rescue key QR both used the issuer "Brim", so the app showed two "Brim" entries; the owner typed the rescue code at step-up and got "code rejected" and then the lockout. *Avoid:* each secret a person scans gets its own issuer name ("Brim" and "Brim Rescue"), and the code prompt says which entry to use.
