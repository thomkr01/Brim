# The setup finished with what was true hours before

A setup plans once, saves, and then waits until the members have their role, which can take hours. After that it hid the channels and emptied @everyone as planned, also when verification was turned off meanwhile, when the person who started it had lost their access, or when the call that gives those permissions to the Member role had failed. Members then lost what nobody gave them back.

*Avoid:* right before a change that takes something from members, look again: the access of the starter, the settings, and what @everyone may do now (`auto_setup.rs::fits`). @everyone loses only the difference the plan made (`plan.rs::everyone_loses`), and nothing when a role edit of the plan failed. Other bots get what @everyone gave them on their own role first.

*Check:* the tests `a_change_of_mind_during_the_wait_leaves_the_channels_open`, `everyone_keeps_its_permissions_when_a_role_did_not_get_them` and `other_bots_keep_what_everyone_gave_them`.
