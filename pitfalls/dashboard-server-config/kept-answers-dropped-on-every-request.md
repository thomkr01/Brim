# Every page request asked Discord again

After Brim is invited, the "not found" answers of Discord from before must go. They were dropped at every access request, so each page view of a person who is not in the server cost a call to Discord.

*Avoid:* drop a kept answer when the thing that made it wrong happens, once: the page waited for Brim (`api.rs::WAITED`) and Brim came in.

*Check:* the end of `a_server_the_bot_has_not_seen_yet_waits`.
