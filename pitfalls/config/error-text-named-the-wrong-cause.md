# An error text hid or misnamed the cause

When: You write what a person reads when something fails.
Do: Give each kind of failure its own text. A refusal because of who the caller is answers 403. Log the cause with a code, and show the code. When a call has a reset time, say it.
Why: All failures went through one text.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server, login and MCP, message limits and logs.

## Cases

### A 2FA refusal showed a server state.

Pressing Verify in the "Confirm it's you" dialog before setting up an authenticator showed `totp not enrolled`; a wrong code showed `invalid code`; a second setup showed `totp already enrolled`. `ApiError::Forbidden` sends its text as is, and the dialog shows it word for word. *Avoid:* a refusal a person reads says what is wrong and what to do, in a sentence (`auth::WRONG_CODE`, `NOT_SET_UP`, `ALREADY_SET_UP`, `NOT_SET_UP_MCP`). Code that reacts to a refusal compares against the constant, never a copied string (`mcp.rs` counts a guess with `auth::WRONG_CODE`). Only the text changed: which codes pass and the lockout are the same. Checked: every `ApiError::Forbidden` in `auth.rs`, `mcp.rs`, `ops.rs` (the Rescue Key refusal "invalid rescue key or code" already says what is wrong and is kept, since `secure.rs` compares it).

### A failed one-time schedule promised a next run.

The claim had stored no next run, and the card still said "Brim will try again at the next run".
*Avoid:* a text that promises a retry reads what the claim stored; test `a_failed_one_time_run_asks_for_a_new_save`.

### A Message Builder access refusal answered 400.

The "pings members" and "sends as a webhook" refusals for staff below Trusted Admin were `BadRequest`, so the access matrix could not tell them from bad input. **Rule:** a refusal because of who the caller is answers 403 (`ApiError::Forbidden`). 400 is only for input that is wrong for everyone. The matrix in `tests/e2e/deep.js` runs in CI, and any answer other than 401/403 to a refused user fails it.

### A server error said only "internal error".

Fix All showed "Staff cannot use their channels (internal error)"; the cause (Discord 404 on a permission overwrite) was only in the dashboard log, with nothing that tied that log line to the toast. **Rule:** `ApiError::Internal` answers "Server error, code XXXXXXXX. The cause is in the dashboard log." (a Discord cause `internal_text` recognises: its plain text plus " (code XXXXXXXX)") and logs the full cause with `error_id=XXXXXXXX` inside the request span (method, path, server id), so `logs_tail` (dashboard, contains the code) finds the line. The code is random per error and carries nothing internal. Errors with a cause the user can act on keep their own text (`BadRequest`, `Forbidden`, `TooMany`, `Busy`). A log field named `code=` after `?`/`&`, or a JSON `"code"`, is masked by `logs_tail`, so the field is `error_id`.

### Error texts named the wrong cause, and two config log lines had no version.

`users_only` told an owner to "try again" for an id Discord does not know (`Ok(None)`), a failed `/users/@me` at login showed raw JSON, and every 2FA setup DM failure said "allow DMs". The Discord AutoMod rule routes and the word migration committed a version but logged without it. A second tab turning Tickets on made a second category and log channel. *Avoid:* match each failure kind (404 user, Discord 403 on a DM, others) to its own text. A route that commits a version logs it (`audit_version`). A setup that makes Discord objects before its commit holds a try-lock (`tickets_setup:`) and reads the version again under it.

### Login and captcha failures showed raw JSON or "internal error".

A cancel on Discord's consent screen (no `code`), a second login tab (state mismatch) and a reused code answered with a deserializer message, JSON or a 500. A Turnstile outage showed "internal error". *Avoid:* `auth::callback` answers these with a short page and a login link (`login_failed`). `verify::turnstile_ok` maps a send or parse failure to "The captcha check could not be reached".

### The Update page showed "Newest: Could not reach GitHub right now." and an empty release list after a release, with nothing in the log.

`update::get_json` turned every failure (no connection, the hourly limit of 60 unauthenticated calls per server address, a bad answer) into `None` with no log, and `builds` kept no list, so one failed refresh emptied the page. The limit is shared with the GitHub feeds and with the compare and pull request calls of one page load. *Avoid:* log a failed call (WARN with the url and reason) and send its reason to the page (`error`); name the limit with its reset time; keep the last good release list on a failed refresh, and do not retry a failed refresh for 30 s. `GITHUB_TOKEN` (public read only, already passed to the dashboard) is sent to api.github.com calls only, never to the registry. Every GitHub call of the dashboard is in `update.rs` (`get_json`, attestation check, which returns its own error) and `feedfollow.rs` (already names its limit).

### The verification reminder said the member is removed with every fail action.

With "If they do not verify" set to Quarantine, the reminder DM threatened removal, but the member is quarantined and stays. *Avoid:* a text about a later action takes the action from the setting, in a variable. Test: `the_reminder_names_the_fail_action`.
