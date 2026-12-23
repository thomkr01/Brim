# Brim asked again before Discord allowed it

`discord_api::exchange` cut a wait of 10 minutes to 30 seconds, sent the call again, was refused again, and gave up after four such calls. Each early call makes Discord's hold longer, and the job line then counted a failed try. The bot's twilight client waits by itself; only this second client did not.
*Avoid:* a wait over 30 seconds ends the call with `Limited` and the time. A job runs again at that time and no try is counted (`scheduler::settle`); a person reads how long to wait. Never sleep less than Discord said.
*Check:* `a_long_wait_ends_the_call_with_its_time`, and the last part of the keyword rule sync test.
