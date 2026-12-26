# Tests used up the database connections

When: A test starts many worlds or pools.
Do: Give the connections of an ended world to the next one (`World::on`).
Why: Each pool looks small.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: tests.

## Cases

### A test took all connections of the database

A test ran a setup in some 30 worlds, six at a time, and each world opened a pool of up to 10 connections that stayed for a while after it. With other tests beside it the database had no connection left. sqlx tries again until its time is over, so it looks like a slow machine: "pool timed out while waiting for an open connection".

*Avoid:* a test with many worlds gives the connections of a world that ended to the next one (`World::on`).

*Check:* look for "too many clients" in the log of the database after a run beside 24 busy loops.
