# A second verification channel was made

When: Code makes the verification channel, or handles a failure to save it.
Do: `ensure_channel` is the one maker. It deletes a channel it could not save and waits 10 minutes before the next try.
Why: Each joiner started a new try, and a dead route was a second maker.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup, joins and verification.

## Cases

### A dead route made a second verification channel.

The dashboard had its own `verify-channel` route, with other overwrites than the bot's channel. *Avoid:* the bot's verification (`ensure_channel`) is the one maker of that channel. The route is removed.

### An unsaved verification channel was made again for every joiner.

`adopt` only logged a refused save and posted the panel anyway, so `channel` stayed empty and each joiner made another channel, up to the cap in a raid. *Avoid:* `ensure_channel` deletes a channel it could not save, waits 10 minutes per server before it tries again, and tells the owner why.
