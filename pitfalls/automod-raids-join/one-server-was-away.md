# One server was away while the connection stood

Discord can say that one server is not available (`GuildDelete` with `unavailable: true`) while the shard stays connected. Members of that server could not press Verify, but only a lost connection stopped the time limits, so they were removed for time they did not have. Nobody looked at who joined meanwhile.

*Avoid:* a server counts as there only from its own `GuildCreate`. `gap::lost` answers for the shard and for the server, also between the start of a session and the server's event. When it is back, `limit::server_back` starts its limits again and `joingate::queue_missed_joins` looks at the joins.

*Check:* `one_server_is_away` (gap.rs) and the `Unavailable` rows of the table in `verify/limit_tests.rs`.
