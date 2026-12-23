# A kept "unknown server" stayed after Brim was in

The dashboard keeps Discord's answers for a short time, also a 404. Someone who opened the setup before Brim had joined got that 404 kept, and the waiting page said "not in this server" while Brim was in. One failed answer ended the wait too, and a server whose bot was offline looked like one without Brim.

*Avoid:* a kept refusal goes away with the event that ends it. When the bot's own table has the server, `api::forget_missing` drops the kept 404. After the wait the page asks Discord once with the bot's token (`?look=true`), so "offline" and "not there" are two answers, and a failed answer is no answer (`joining` in main.rs of the web app).

*Check:* the tests `a_server_the_bot_has_not_seen_yet_waits` (api.rs) and `the_wait_for_brim_ends_only_with_an_answer` (main.rs of the web app).
