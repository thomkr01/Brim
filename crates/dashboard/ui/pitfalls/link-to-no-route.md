# A link in the web app led to a route that does not exist

When: You write a link that starts with `/`.
Do: Take the address from `router` in `crates/dashboard/src/main.rs`.
Why: Nothing checked the text of the link.
Check: `crates/dashboard/tests/links.rs` in CI job `check` for a link in `href` and for an address built in a variable.
Seen: dashboard server.

## Cases

### A button of the web app led to a route that does not exist

"Add to server" on the server list opened `/auth/invite`, but the route is `/invite`, so the person got "Not found". The web app routes by `#/`, so neither the compiler nor the page sweep looks at a link to the server.
*Avoid:* a link of the web app that starts with `/` uses an address from `router` in `crates/dashboard/src/main.rs`.
*Check:* `crates/dashboard/tests/links.rs` fails on a link in `ui/src` with no route.

### An address built in a variable was not checked

The link test read only addresses written in `href`. The appeal form and the sign-in step build their address in a variable (`format!("/auth/login?next=...")` in landing.rs) and go there with `set_href`, so a renamed route would have passed.
*Avoid:* the test reads every text in the web app that starts with `/`. It is an address when it stands where a page goes (`href=`, `src=`, `set_href`, `open`) or when its first part is the first part of a server route. It must match a route of the server or a file the web app ships.
*Check:* `crates/dashboard/tests/links.rs` fails on `/auth/signin` built in a variable.

