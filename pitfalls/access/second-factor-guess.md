# A code could be guessed, used twice or used for another place

When: You check a 2FA code, a DM code, a rescue key or a token.
Do: Every wrong try counts in the database, for each factor. A replaced secret resets its count. Store the used step in the same write. Bind a step-up to its server. Check what the caller must hold first, before anything that is used once.
Why: Each check was looked at alone.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP.

## Cases

### A new rescue key was refused for the wrong codes of the old one

Wrong codes are counted on the row of the key, one per server. A new key wrote over the old one but left the count, so its owner could wait up to an hour.

*Avoid:* when a secret is replaced in place, reset everything that was counted against the old one in the same statement.

*Check:* the test `the_old_rescue_key_works_7_days_after_a_handover` (crates/dashboard/src/ops.rs).

### A rescue claim from outside the server used up the key for nothing.

The claim made the claimer an Extra Owner, which `api::level_of` counts only for a member. Owner rule: a lost account must be recoverable from a new account that nobody let in, so there is no member rule, and the claim moves the Owner level itself (next entry). *Avoid:* a grant that only counts under a condition is checked against that condition before anything single-use is spent. Here the grant (bot owner) has no member condition, and `let_in` unbans the account and makes a one-use invite.

### A rescue code checked without using up the key could be replayed.

The rescue claim needs no replay guard because a right code deletes the key. The Secure my account press checks the same key and code but keeps the key, so the same code worked again within its 30 s (and in a claim). *Avoid:* any second use of a secret that is not used up stores the last code step in the write itself (`rescue_key.last_step`, migration 4050, `where last_step is null or last_step < $step`). Every path that checks the code (claim and press) refuses a step at or below it and counts it as a wrong code on the shared `code_fails`. The press also refuses a key made before the server's last change of owner, even inside the 7 days a claim allows. The press has its own limit (`PRESSES`): counting presses in the claim's per-user limit let whoever held only the Discord account (a claim needs no step-up) send 6 claims every 10 minutes and keep the owner's button refused. A new Rescue Key clears `last_step`. The alert's link is checked (https, parses, 512 characters at most), because Discord refuses the whole DM for a bad button link and the bot does not retry a 4xx.

### A second code was free to guess, it shared the dashboard's lockout, and a cut-off change was stored as failed.

After a right DM code, a wrong authenticator code put the MCP change back to pending without counting a try, so one DM code could be replayed with new authenticator guesses until the owner's 2FA locked, and that lockout was the one dashboard login uses: an AI client could lock the owner out of the dashboard. The change ran inside the request, so when the MCP server gave up after 30 s the handler could be cut off halfway, and the 15-minute sweep then wrote `failed` for a change that may have run; the AI saw "dashboard unreachable" and would propose it again. Each guard counted only the first factor, and the request that the client could drop wrote the outcome.
*Avoid:* every wrong code on a change counts a try, whichever factor (`reopen(true)` in `mcp::confirm`), and counts towards the token's 24-hour revoke; MCP authenticator misses have their own lockout in `TotpAttempts` (`mcp_fails`) with the replay guard shared; the change runs in its own task and writes its outcome there (not after awaiting the task in the dropped request); every status write after a claim needs `status = 'running'`; a cut-off or erroring run is `unknown`, and a confirm of a closed change says what became of it. `auth::attempt` has only these two callers; the bot's hourly sweep (`welcome.rs`) now writes `unknown` instead of `failed`. The DM names the server with its id first (`server_label`): a name is set by server staff and could copy another server's name and id; `plain` also strips control, bidi and zero-width characters.

### One dashboard 2FA step-up unlocked the 2FA-gated actions in every server.

`dash_session.step_up_until` had no server, so `require(.., true)` and the bot's `fresh_2fa` (whitelist save, adding a Trusted Admin, main roles, backup clear, delete and load) took a step-up done anywhere. *Avoid:* the step-up stores its server (`step_up_guild`, migration 4012). The prompt sends the server of the page it opened on. `Sess::stepped_up_for(guild)` and `fresh_2fa(app, user, gid)` accept it there only. `/api/me` returns `step_up_guild` for pages that check first (`stepped_up_here`). Account pages (profile, update, MCP tokens, Raider List review) keep `stepped_up`. An MCP confirm's code counts for the change's server. Test fixtures that set `step_up_until` also set `step_up_guild`.

### The 2FA check ran before the DM code.

`confirm` checked the TOTP code first, so anyone holding an MCP token could send wrong TOTP codes and lock the owner out of dashboard 2FA for 10 minutes. *Avoid:* when a request carries several secrets, check the one the caller must already hold (the DM code) first, and touch shared lockout counters only after it passes.
