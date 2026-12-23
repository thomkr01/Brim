# A set-back ran at the same time as an unlock

Anti-nuke read the active locks, asked who made the change, and then wrote the locked value. An unlock in between had opened the channel already, so the set-back closed it with no lock left to open it. In the same way `lock_new_channels` marked a lock that was cut off as done, and the rest of the server stayed open.

*Avoid:* a write that depends on a lock holds `lockdown::exclusive` and reads the locks again under it. Only the run that did all steps of a lock marks it done: a part of the steps uses `run_ops`, not `apply`.

*Check:* `a_set_back_never_closes_what_an_unlock_opened`, `new_channels_do_not_finish_a_cut_lock`.
