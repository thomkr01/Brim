# A test measured the machine and not the code

Four tests failed only when the machine was busy. Two gave a flood a number of seconds. One read a result after a fixed sleep and held a list back longer than the code waits for it. One opened its database connections inside a flood of 100 tasks: a new connection hashes the password in about 800 small steps, and each step waits behind all tasks, so it took longer than the 30 seconds the pool waits. The flood also ran in tasks whose panics nobody read, so the test showed a wrong count and not the error.

*Avoid:* count what the code does (calls, rows) and not seconds. Give the time to the code when it has a limit per minute (`msgmenu::pressed`). Wait for a sign that the work is done, with a limit far above every machine. Call `T::open_connections` before a flood, and unwrap each result of a `JoinSet`.

*Check:* run the test beside 24 busy loops on 4 cores.
