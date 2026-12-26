# An address that staff typed is fetched by the server

When: Code fetches an address that a person typed.
Do: Use `feed::client` (public addresses only, no proxy). Compare host and path of a parsed address, never the start of a text.
Why: The server stands inside the network.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP, other modules.

## Cases

### A fetch of an address staff typed is a request into the internal network.

A plain client would fetch `https://169.254.169.254/` or a name that resolves to 10.x. *Avoid:* `feed::client` resolves through `PublicOnly` (each DNS answer checked by `is_public`), has no proxy (a proxy resolves the name itself, past that check), allows https on port 443 only, no IP literals and no user name in the address, checks every redirect hop with the same rules (`feed::safe`, at most 3), and stops at 10 s and 2 MB. Errors name the cause in plain words, never the inner address.

### A host allow list let any page on that host catch an OAuth code.

MCP OAuth took any path on a known client host, and a client id signed under that rule stays valid for 10 years. *Avoid:* compare host and path exactly (`REDIRECTS`), no query or port, and check the redirect again at `/authorize`, not only at registration.

### A URL checked by prefix lets look-alike hosts through.

MCP OAuth registration took any `https://` redirect and checked localhost with `starts_with("http://localhost")`, which `http://localhost.evil.com` passes. A stranger could register their site, send the owner a login link and get a token for everything the MCP reads. *Avoid:* parse the URL (`reqwest::Url`) and compare scheme and host exactly against an allow list. OAuth redirects go only to the exact callbacks in `MCP_OAUTH_REDIRECTS` or the owner's own computer.
