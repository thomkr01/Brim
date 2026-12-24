# 98 calls reached Discord in one second

Discord takes 50 calls of a bot in a second. The limiter counted 50 calls from the first one and then started again at zero. So the end of one count and the start of the next let almost 100 calls go within a second. The time from Brim to Discord is not the same for each call, so an exact second between two groups is also too short. All kinds of calls had the same right to the 50 places: with many log lines on their way, a ban waited for the next second.

*Avoid:* `vendor/twilight-http-ratelimiting/src/actor.rs` keeps the time of each call of the last 1.1 seconds (`recent`) and lets a call go only when there is room. `pace::share` leaves 15 of the 50 places free for button answers and for what protects a server. A new kind of protection call goes in `pace::turn`.

*Check:* `no_second_has_more_than_the_limit` and `normal_work_leaves_room_for_protection` in `crates/bot/tests/discord_limits.rs` measure what arrives at the stand-in.
