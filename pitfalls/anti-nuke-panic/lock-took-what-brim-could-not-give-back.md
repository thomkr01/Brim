# A lock took a permission that Brim could not give back

Discord lets a bot give a role only the permissions the bot has. On a server where Brim had Send Messages only through @everyone, the lock took it from @everyone and so from Brim, and Discord refused the unlock. The snapshot was dropped after that one try, so members stayed locked.

*Avoid:* before a step takes something that a later step must give back, look if Brim has it then. `lockdown::own` is what Brim has itself while the lock is on; the lock takes nothing else from any role, nor denies it in any channel (`Plan::kept`, told in the log). The rule was first only for @everyone and the roles Brim wears, and a members' role lost Send Messages in Threads for good. An undo that Discord refused keeps what is left in its record (`left_of`) and is tried again a limited number of times.

*Check:* `a_lock_leaves_what_brim_could_not_give_back`, `a_lock_says_what_it_had_to_leave`, `a_refused_unlock_is_tried_again`. The mock Discord of the bot tests refuses such a call too.
