# Two new databases changed the same role at the same time

Some tests make a database of their own and run every migration in it. Migration 2700 changes a database role, and all databases of a Postgres server share the roles. When two such tests started together, Postgres refused one with "tuple concurrently updated", and that test failed now and then. The migration lock did not help, as it is one lock per database.

*Avoid:* a test connects through `connect_alone` (crates/bot/src/test_support.rs), which lets one connect at a time.

*Check:* `two_new_databases_at_once` (crates/bot/src/left_tests.rs).
