# Data of a server could be deleted, kept or found wrongly

When: You delete or read rows by server.
Do: Ask Discord before a purge. A row found by its own id also names its server. The column is called `guild_id`. One server that fails does not stop the rest.
Why: An event or an id was trusted alone.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: database, Discord calls.

## Cases

### A READY of one shard would have marked every other shard's server as left.

`welcome::on_ready` marked each configured server missing from READY as left (purged 30 days later) and took the whole audit catch-up floor. With more than one shard, each READY names only its own shard's servers. *Avoid:* everything a READY decides is limited to that shard's servers (`welcome::on_shard`: `(guild >> 22) % total == number`), in Rust and in SQL. Test `a_ready_of_one_shard_leaves_the_other_shards_servers_alone`.

### A row was found by its id alone, without its server.

Many statements read or changed a row only by a global id (ticket channel, appeal, report, sticky, message rule, webhook, slowmode channel, raid code, confirm nonce). Every id came from a server-scoped step, so nothing leaked, but one later change (an unchecked id from a button, job payload or event) would let one server touch another's row. Root cause: the server was checked once, earlier and often in another function. *Avoid:* a statement keyed by an id that arrives from outside the function (parameter, job payload, button id, event) also says `guild_id = $n`; pass the server down (event `guild_id`, the job's `guild_id`, the handler's path). Not needed when the same function just read, locked or inserted that row with its server, or for sweeps over all servers (retention, the job queue, the message-rule tick).

### A wrong "left" mark would have purged a server the bot is still in.

`on_ready` marks every server missing from READY as left, and the hourly purge deleted its data 30 days later without asking Discord. A sharded bot's READY does not list every server. *Avoid:* `data_purge::purge_removed` asks Discord (GET guild) about every marked server each hour: an answer clears the mark, 404 or 403 with code 50001 purges once due, any other error (Cloudflare 403, 5xx) waits an hour (test: `a_wrongly_marked_server_is_not_purged`).

### One server whose purge failed stopped the purge of every server after it.

`db::purge_left` used `?` in its loop, so a lock timeout on one server kept the others' data. *Avoid:* a loop over independent items logs a failed one and goes on.
