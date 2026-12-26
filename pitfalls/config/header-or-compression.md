# A response header or compression weakened a page

When: You change response headers, compression or an inline script.
Do: Global headers use `if_not_present`. Compress built files only, never API answers. Each inline script has its hash in the content rule.
Why: A layer acts on every route, also on the strict ones.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server.

## Cases

### A global header layer overwrote a route's stricter header.

`SetResponseHeaderLayer::overriding` for Content-Security-Policy replaced the `sandbox` policy that `/media` sets. *Avoid:* global security headers use `if_not_present` when a route may set a stricter value of its own.

### Compressed answers can leak a secret.

An answer that holds a secret (the CSRF token in `/api/me`) next to text a visitor controls must not be compressed: its size then tells an attacker how much of a guess matched. *Avoid:* only the built web app files are compressed (`packed.rs`, at start, kept in memory); API answers go out as they are. A packed file goes out compressed only when the file on disk still has the size and time it had when packed. Test: `packed::tests::web_app_files_go_out_compressed_and_unpack_to_the_same_bytes`.

### The dashboard had no script rule (Content-Security-Policy).

Only `frame-ancestors` was set; the UI writes message previews and emoji as raw HTML, so one escape gap would run a script with the viewer's session. *Avoid:* every response gets `script-src 'self' 'wasm-unsafe-eval'` plus the hash of each inline script of the built `index.html` (`script_csp`, made at start). A server-made page (verify, raid report) gives its scripts a new nonce (`nonce_csp`) and has no inline event handler (`onclick=`): set the handler from the script. A new inline script in `index.html` needs nothing more; a new script host must go in the rule.
