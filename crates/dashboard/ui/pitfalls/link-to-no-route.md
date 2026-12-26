# A link in the web app led to a route that does not exist

When: You write a link that starts with `/`.
Do: Take the address from `router` in `crates/dashboard/src/main.rs`.
Why: Nothing checked the text of the link.
Check: `crates/dashboard/tests/links.rs` in CI job `check` for a link written in `href`; none for an address that is built in a variable.
Seen: dashboard server.

## Cases

### A button of the web app led to a route that does not exist

"Add to server" on the server list opened `/auth/invite`, but the route is `/invite`, so the person got "Not found". The web app routes by `#/`, so neither the compiler nor the page sweep looks at a link to the server.
*Avoid:* a link of the web app that starts with `/` uses an address from `router` in `crates/dashboard/src/main.rs`.
*Check:* `crates/dashboard/tests/links.rs` fails on a link in `ui/src` with no route.
