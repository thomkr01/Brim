# A button of the web app led to a route that does not exist

"Add to server" on the server list opened `/auth/invite`, but the route is `/invite`, so the person got "Not found". The web app routes by `#/`, so neither the compiler nor the page sweep looks at a link to the server.
*Avoid:* a link of the web app that starts with `/` uses an address from `router` in `crates/dashboard/src/main.rs`.
*Check:* `crates/dashboard/tests/links.rs` fails on a link in `ui/src` with no route.
