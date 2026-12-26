# A public address was open for misuse

When: You add a route that the internet can call.
Do: Limit by address before the signature, and by feed only after it. Do not trust a proxy header unless DEPLOY.md names that proxy.
Why: A limit before the proof helps the attacker.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP, other modules.

## Cases

### A header was trusted behind any proxy.

Web verification reads the visitor's IP from `CF-Connecting-IP`, which only Cloudflare's tunnel sets for us; behind another proxy, or with the port open, a visitor sends their own and skips the alt and VPN checks. *Avoid:* DEPLOY.md states that only Cloudflare Tunnel is supported for web verification. A new header-based check names the one deployment it trusts.

### A public endpoint takes GitHub and GitLab events from the whole internet.

`POST /hooks/feed/<id>` needs no login. *Avoid:* only the address limit comes before the signature (a per-feed limit there lets anyone without the secret use up a feed's turns, and GitHub does not retry a refused delivery), the per-feed limit after it. Body stops at 1 MB; the signature is checked over the raw body before anything is parsed (GitHub: HMAC-SHA256 with `verify_slice`; GitLab: the token, compared in constant time). Unknown, paused or stopped feeds and a wrong or missing signature all answer a bare 404, so nobody learns which feeds exist. The secret is 32 random bytes, never in a list, log or error, shown once (add and "Make new secret", which kills the old one at once). A repeated delivery id, or the same signed body under a new id (the signature does not cover the id), is ignored for 7 days (`feed_events` unique keys). The bot posts queued events every 5 s, but a failure for now counts once a minute, so a short Discord outage does not stop the feed after 25 s. GitLab's confidential issues and notes never post. Event text is untrusted: the same checks as RSS items (scam, NSFW, the server's invite, link and word filters), and only the ping role is allowed as mention. GitHub's default webhook content type is a form: refused with a 400 saying to pick application/json, after the signature.
