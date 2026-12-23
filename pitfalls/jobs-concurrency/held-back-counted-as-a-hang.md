# Work that Discord held back was dropped as a hang

The bot's Discord client waits inside the call until a limit ends (two renames of a channel in 10 minutes, new roles in 48 hours), with no end of its own. A light job is stopped after 15 minutes, and that counted as a failed try: after five the work was dropped, though Discord had refused nothing.
*Avoid:* `scheduler::Overran` (a light job stopped at its time) is no counted try for a day, and the next one waits 5 minutes, so the server's other jobs go first. The day ends a job that really hangs.
*Check:* `a_job_held_back_by_discord_is_not_given_up`.
