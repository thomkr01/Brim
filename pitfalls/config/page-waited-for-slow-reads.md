# A page load waited for data it could show later

When: A dashboard page load reads Discord or builds data that seldom changes.
Do: Build fixed data once (`OnceLock`). Read together what does not depend on each other. Load counts and names after the page.
Why: Each new part added its read to the front.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server.

## Cases

### A page load paid for work that never changes, and for Discord reads one after another.

The Overview built the whole settings form (`schema::schema`) again for every setting the security setup row lists: about 240 ms of CPU per load, the most of the route's time on the owner's server. The `/discord` route sent its member count read only after the server read, and `ops::read` read the bot's own user again on every read before its member read: one Discord round trip (about 200 ms) more than needed. *Avoid:* data that is the same for the whole process is built once (`OnceLock`) and handed out by reference; reads that do not depend on each other go out together (`tokio::join!`), through the same `Discord` client, so the shared rate limit and the memo still hold. A read for a check or a view may run beside others; a read that a write acts on stays fresh. Check: `schema::tests::the_form_is_built_once`.

### The Overview waited on Discord for things it could show later.

One load walked the member list twice (up to 40 pages), looked up to 10 users one by one and read the AutoMod rule list with no memo and no time cap, so a held rate limit kept the page loading for seconds; Home ignored "not fresh". *Avoid:* the Overview reads no member list on the load (the count is read when the button is pressed, `ops::lose`); names go out as `<@id>` and the page fills them in after the rows show; a Discord read on the load uses the memo and a short cap, and a slower read goes on in the background; a page that gets `fresh: false` asks again a few times. Numbers: `speed_tests::overview_load_discord_waits`.
