# A restore deleted what setup had just made

Panic mode loads the newest backup and deletes the roles and channels that are not in it. The staff chats, #announcements, the categories and the Member role of a setup run were newer than the backup and on no list of things to keep. The 10 minute round could also save the server in the middle of a run and make that half server the newest backup.
*Avoid:* `sections::restore_keep` keeps what `setup_run::made` names (also of a run that goes on) and the main roles. `auto_job` takes no backup while `setup_run::going`.
*Check:* `a_setup_run_holds_the_backup_back_and_a_restore_keeps_what_it_made`, `a_restore_keeps_only_the_named_config_ids`.
