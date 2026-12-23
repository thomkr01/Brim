# A test took all connections of the database

A test ran a setup in some 30 worlds, six at a time, and each world opened a pool of up to 10 connections that stayed for a while after it. With other tests beside it the database had no connection left. sqlx tries again until its time is over, so it looks like a slow machine: "pool timed out while waiting for an open connection".

*Avoid:* a test with many worlds gives the connections of a world that ended to the next one (`World::on`).

*Check:* look for "too many clients" in the log of the database after a run beside 24 busy loops.
