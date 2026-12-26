# A secret was stored or logged in plain text

When: A token, a webhook address or a code goes to a table, a log or an error text.
Do: Seal it (`brim_core::seal`). Take the address out of request errors (`without_url`).
Why: The error text of the web client holds the full address.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: database, Discord calls, Message Builder.

## Cases

### A webhook token could reach the logs through a network error.

The raw REST client kept the request URL in a reqwest error, and a webhook URL holds its token; the message runner logs its errors. *Avoid:* every client strips the URL from its errors (`reqwest::Error::without_url`), as the dashboard's client does.

### A webhook token in a logged URL.

A webhook path holds its token, and reqwest errors print the URL. *Avoid:* map request errors with `without_url` for any path that holds a secret.

### A webhook token was stored as it is.

`message_webhooks.token` held each feed webhook's token in plain text, so a copy of the database alone (a dump, a leak) let anyone post as Brim in every feed channel. *Avoid:* a secret is sealed with a key that is not in the database (`brim_core::seal`, the one copy for the dashboard and the bot) or hashed. A seal an older version cannot read cuts the way back: the bot seals webhook tokens only 10 minutes after its start and never while an update is queued or running (`msghook::seal_stored`), and an Install of an older release unseals them first (`msghook::unseal_all`). *Check:* `every_secret_column_is_listed` (`crates/core/src/seal.rs`) fails on a new column whose name says it holds a token, secret, password, key or cookie until it is in `SECRET_COLUMNS` with how it is kept.
