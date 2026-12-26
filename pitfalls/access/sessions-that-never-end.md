# A login, token or cookie lived too long

When: You add or renew a login, a refresh token, a cookie or a logout.
Do: Carry the first login time through each renewal and cap it. A removal cookie has the same path. A dead Discord token ends the session with 401. "Secure my account" ends every kind of login.
Why: A renewal looks like a new login.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP.

## Cases

### A refresh token that issues a fresh one with a full lifetime never expires.

Each MCP refresh gave a new 30-day refresh token, so a stolen one could be renewed forever (only rotating `MCP_OAUTH_SECRET` stopped it). *Avoid:* carry the login time (`auth`) through every refresh and cap the new token at login time plus the limit.

### A refused Discord login token gave a 500.

When Discord refused a session's OAuth token (authorization removed, or token expired), `/api/guilds` and the verify page's submit answered 500 "internal error", and the dashboard showed "Could not load servers" with no way back except logging out by hand. `Discord::user_guilds` turned every HTTP error into the generic internal error. *Avoid:* every call that uses the session's own token goes through `auth::user_guilds`, which deletes the session and answers 401 on a Discord 401. The UI and the verify page send a 401 to `/auth/login`.

### Logout left the `sid` cookie in the browser.

`jar.remove(Cookie::from("sid"))` sends `sid=; Max-Age=0` with no path, so the browser applied it to `/auth` and kept the cookie set with `Path=/`. Same at the login callback for `oauth_state` and `login_next`, and at Secure my account. The session row was deleted, so no access remained. *Avoid:* a removal cookie must carry the same path as the cookie it removes: `jar.remove(auth::cookie(name, String::new(), st.secure))`, the same builder that set it; a test checks the `Set-Cookie` of a removal.

### Secure my account left AI logins working, and the logins had more holes.

MCP OAuth tokens are signed, not stored, so the press could not revoke them: whoever took the Discord account kept reading every server for up to 30 days. Root cause: a stateless token had no point where a revoke could reach it. Codes were stateless too, so one could be exchanged more than once. The database held session ids and dashboard 2FA secrets as plain text, so a copy of it (a dump) logged in as anyone with an open session. The rate limit map was emptied whenever it held over 10,000 keys, so a flood of new keys (easy with IPv6) refilled every used-up bucket. `/mcp` had no address limit, and each authenticator setup sent a DM with no cap. Web verification gave every member a full 7-day dashboard login, and the Turnstile check sent no address and did not check the site name.
*Avoid:* every OAuth token carries its Discord login time (`auth`); `oauth::login_live` refuses a login from before `mcp_logout.at` (migration 4180), which the press and DEPLOY.md step 2 set; a failed read refuses a call and asks a token request to try again (it must not end the login). A code works once (`first_use`, in memory, as long as the code lives). The press cannot stop a new OAuth login while the thief still holds the Discord account (DEPLOY.md says to stop `mcp` until then). The session row id is `auth::sid_hash` of the cookie; the cookie itself opens the sealed Discord token. 2FA secrets go through `auth::seal`/`open` (client secret, nonce, purpose, tag); plain old rows are sealed at their next use; a new client secret makes every 2FA unreadable (DEPLOY.md step 4 removes them all). Each bucket keeps the time it is full again, and only full buckets are dropped (the map mixes sizes); an IPv6 address counts by its /64 (`ratelimit::ip_key`); a failed lookup of the tunnel container is logged. `/mcp` has its own address bucket; authenticator setups are capped (`SETUP_DMS`). A login started from `/verify/` is `verify_only` (migration 4181): one hour, that page only, deleted after the pass. Turnstile gets `remoteip` and its `hostname` must be this dashboard's.

### Sessions, public links and the edge trusted too much.

- A session lasted 7 days whether used or not, kept the same id through a 2FA step-up, and stored the Discord OAuth token as plain text. *Avoid:* `dash_session.last_seen_at` (migration 4032) ends a login after 24 hours without use (refreshed at most every 5 minutes). A step-up moves the session to a new id and leaves the old id 30 s without the step-up (`totp_verify`), so a copied cookie never gains it. The token is stored with `auth::seal_token` (key stream from the client secret and the session id). The cookie is always Secure: the dashboard refuses to start with an `http://` URL other than localhost. On https the cookies are `__Host-sid`, `__Host-oauth_state` and `__Host-login_next` (`auth::name`), so a sibling subdomain cannot plant a session or a login state; build every cookie with `auth::cookie` and read it with `auth::name` or `sid_of`, never by a literal name. The old name `sid` is read only for sessions from before the move (`dash_session.old_cookie`, migration 4270), so a login open at the update stays open and a newer session planted as `sid` is refused.
- `CF-Connecting-IP` was believed from any sender: a container or a host process could pass web verification's alt-account and VPN checks with a made-up address. *Avoid:* `auth::edge_only` keeps the header only on a connection from the `cloudflared` container (DNS name, looked up again after 30 s). New dashboard code that needs the visitor's address reads that header after this layer. The MCP server reads it raw, for its login rate limit only.
- The rate limiter keyed only on the `sid` cookie, so no cookie or a random one per request was never limited. *Avoid:* every route also takes from a per-address bucket (4x the session budget), `brim_core::ratelimit`. The MCP login routes have their own (`limit_login`).
- Rescue claims: 5 per user in memory only, a key without an authenticator worked alone, and every failed claim posted a log line. *Avoid:* wrong codes count on the key row (10 an hour, then the key waits; a wrong key cannot raise it, so nobody without the key can lock the owner out; no per-server lockout, by owner rule). Keys without a secret are refused and the owner is asked for a new one. Failed claims post once per server per hour with the count of the hour before (`claim_failed`).
- Viewers read every holder of Extra Owner, Trusted Admin and each permit, also in history diffs, and could export it. *Avoid:* `api::hide_holders` on every route that returns permits to a Viewer (`get_config`, `diff_versions`). The Overview score leaves out the ownership-change rows for Viewers (they name paused and kept holders). Check any new route that names permit holders. Export is for Editor and up. Session and address buckets share one map, so their keys carry a prefix (`sid:`, `ip:`): a cookie `sid=ip:<address>` drained another address's bucket.
- The MCP login limit (first 20 at once) failed `crates/mcp/tests/oauth.rs`: test requests carry no `CF-Connecting-IP`, so they all share one bucket, and the local run's output filter hid the failure. *Avoid:* check a new limit on a route with tests against the number of requests those tests send. Read the whole `test result` list of every crate, not the first failure only.
- Raid links never expired and uploaded pictures were served by their hash from any server. *Avoid:* raid pages and `raid_log` rows end after 30 days (hourly sweep). A new upload gets a random link (`media.token`). Older uploads keep their hash link so posted messages keep their picture.

### The page of a login that was never finished stayed for the next login

`login` set the cookie `login_next` when the address named a page, and never removed it when it did not. A person who left a login for web verification half way, and then logged in from the front page, came to the verification page with the one hour session that opens nothing else.
*Avoid:* every trip to Discord starts with `auth::start`, which sets or removes both cookies.
*Check:* `an_invite_comes_back_to_the_setup_of_the_added_server` in `crates/dashboard/src/auth.rs` starts with an old `login_next`.
