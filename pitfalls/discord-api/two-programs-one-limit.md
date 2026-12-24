# Two programs used one limit without each other

The bot and the dashboard use the same bot token, so Discord counts their calls together. Each counted only its own, so one could use up the calls of the other, and it saw a wait of the other only after a refusal.
*Avoid:* a program that calls Discord with the bot token takes its limiter from `brim_automod::waits` and runs `waits::share`. The numbers of all programs together stay at 50 calls a second or less.
*Check:* `both_together_stay_under_the_limit_of_all_calls`, `a_wait_of_one_program_holds_the_other`.
