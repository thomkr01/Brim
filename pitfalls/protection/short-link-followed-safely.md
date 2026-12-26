# A short link was opened in a way that costs or leaks

When: Code follows a link that a member posted.
Do: Use `Sites::unroll`: HEAD to a known shortener, redirects off, read `Location` only, keep the result for 60 s.
Why: A normal fetch visits the attacker's server and takes a call per link.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod filters, Auto Mod links.

## Cases

### Short links were followed one by one and only for some checks.

`unshorten` ran per link, in series, on every message, and only the NSFW check saw the landing page. A `bit.ly` link to a blacklisted site passed the link blacklist. *Avoid:* `Sites::unroll` reads every short link of a message at the same time, keeps each result for 60 s only (the owner of a short link can point it elsewhere later) and gives back the landing URLs. A chain still on a shortener after the last hop counts as unread, and a full stop after the link is not sent. Bad sites, NSFW, the link blacklist, invites and the scam check all read them. A short link Brim could not read, with nothing else found, is deleted and logged.

### Unrolling a short link visited the attacker's server.

The shortener lookup followed redirects, so the target's server saw the bot's address (not behind Cloudflare), could answer the bot differently from members, and could hold the check for up to 12 s. It also ran only with invites or crawl on, while bad sites and NSFW links read its result. *Avoid:* a HEAD to a known shortener host with redirects off, read `Location` only, and ask again only while it points at another shortener (3 hops at most), within 12 s for the whole message; the final host is never contacted (`Sites::unshorten`). A client that does not build means no unrolling, never a default client that follows redirects. Run it for every filter that reads the target host.
