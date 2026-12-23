# A few long walks held every heavy place

There are four places for heavy work. Four big servers that gave a role to everyone held them for as long as their walks took, hours on the biggest, and no other server's backup, giveaway end or Channel Setup push ran.
*Avoid:* a walk that saves its place ends its turn after two minutes when other work waits (`scheduler.rs::Walk::turn`, `jobs::others_wait`) and goes on a few seconds later from that place. It is not a failed try. A walk that keeps counts saves them with the place (`Walk::keep`, `Walk::count`).
*Check:* `a_long_walk_lets_others_go_first`.
