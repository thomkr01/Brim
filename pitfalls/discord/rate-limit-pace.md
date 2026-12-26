# Brim asked too fast, too early or cut a wait

When: You change how calls wait, or add a program that uses the bot token.
Do: Keep the time that Discord names. A long wait ends the call with `Limited`, and the job runs at that time with no try counted. Every program shares waits through `waits::share`.
Why: A wait was treated as a failure of the call.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Discord calls, jobs.

## Cases

### 98 calls reached Discord in one second

Discord takes 50 calls of a bot in a second. The limiter counted 50 calls from the first one and then started again at zero. So the end of one count and the start of the next let almost 100 calls go within a second. The time from Brim to Discord is not the same for each call, so an exact second between two groups is also too short. All kinds of calls had the same right to the 50 places: with many log lines on their way, a ban waited for the next second.

*Avoid:* `vendor/twilight-http-ratelimiting/src/actor.rs` keeps the time of each call of the last 1.1 seconds (`recent`) and lets a call go only when there is room. `pace::share` leaves 15 of the 50 places free for button answers and for what protects a server. A new kind of protection call goes in `pace::turn`.

*Check:* `no_second_has_more_than_the_limit` and `normal_work_leaves_room_for_protection` in `crates/bot/tests/discord_limits.rs` measure what arrives at the stand-in.

### A wait of hours was cut to one hour

Discord can hold a kind of call for many hours, for example new channels. Brim kept at most one hour of it, called again too early, and the page could not say when the setup goes on.

*Avoid:* keep the time that Discord names (up to two days), and say it: `auto_setup::heartbeat` writes the time of a wait over one hour as text.

*Check:* the test `a_long_wait_names_its_end` (crates/dashboard/src/auto_setup/runs.rs).

### Brim asked again before Discord allowed it

`discord_api::exchange` cut a wait of 10 minutes to 30 seconds, sent the call again, was refused again, and gave up after four such calls. Each early call makes Discord's hold longer, and the job line then counted a failed try. The bot's twilight client waits by itself; only this second client did not.
*Avoid:* a wait over 30 seconds ends the call with `Limited` and the time. A job runs again at that time and no try is counted (`scheduler::settle`); a person reads how long to wait. Never sleep less than Discord said.
*Check:* `a_long_wait_ends_the_call_with_its_time`, and the last part of the keyword rule sync test.

### Brim slowed down only after Discord had refused a call

Each answer of Discord says how many calls of its kind are left. twilight-http 0.18.0 reads that only from an answer that has `X-RateLimit-Scope`, and Discord sends the scope only with a 429. So Brim ran into each limit at full speed. The limiter also took each member and each message as a new kind of call: 30 bans at once got 29 refusals. It gave all button answers of the bot one line, so in a rush the last ones came after the 3 seconds Discord allows. After a wait of the whole bot, or a block page, it asked again at once. Discord blocks the address after 10,000 refusals in 10 minutes, and Brim did not count the ones the client tried again.

The mock server of the tests sent the scope only with a 429, as Discord does, but no test counted the refusals of a burst.

*Avoid:* both twilight crates are vendored with a recorded patch. `vendor/twilight-http-ratelimiting/src/pace.rs` reads every answer (`Answer::read`, used by both clients of the bot), names the kind of a call (`kind`), gives the order after a wait of the whole bot (`turn`) and reports each refusal (`ON_INVALID`, counted by `discord_health`). A call that must not stand still for minutes runs inside `pace::hand_back`; its caller reads the time with `http_err::held` and must try again then. A call in it that nothing sends again (a log line, a role taken back) runs inside its own `hand_back(Duration::MAX, ..)`. A refused call that no queue of the limiter holds waits by itself (`own_wait`), or it asks again at full speed. On a twilight upgrade, first look if upstream reads a normal answer, then re-apply the rest.

*Check:* `crates/bot/tests/discord_limits.rs` runs the clients of the bot against a stand-in with Discord's headers and counts the refusals. The test `a_long_wait_of_discord_gives_the_place_back` (channel_push_tests.rs) covers a long wait in a job, `what_nothing_repeats_waits_for_discord` the calls that must not come back.

### Two programs used one limit without each other

The bot and the dashboard use the same bot token, so Discord counts their calls together. Each counted only its own, so one could use up the calls of the other, and it saw a wait of the other only after a refusal.
*Avoid:* a program that calls Discord with the bot token takes its limiter from `brim_automod::waits` and runs `waits::share`. The numbers of all programs together stay at 50 calls a second or less.
*Check:* `both_together_stay_under_the_limit_of_all_calls`, `a_wait_of_one_program_holds_the_other`.

### Work that Discord held back was dropped as a hang

The bot's Discord client waits inside the call until a limit ends (two renames of a channel in 10 minutes, new roles in 48 hours), with no end of its own. A light job is stopped after 15 minutes, and that counted as a failed try: after five the work was dropped, though Discord had refused nothing.
*Avoid:* `scheduler::Overran` (a light job stopped at its time) is no counted try for a day, and the next one waits 5 minutes, so the server's other jobs go first. The day ends a job that really hangs.
*Check:* `a_job_held_back_by_discord_is_not_given_up`.
