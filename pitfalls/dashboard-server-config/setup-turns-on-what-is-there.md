# Verification was on before its channel and role were there

The page saved verification as on, then the run made the Member role, the bot made the channel at the next join, and the channels were hidden from everyone without the role. When one of them failed, members could not get in.

*Avoid:* the run saves all settings once, after the roles and channels are made (`Run::save`). `auto_setup::settings` puts a part back to what it was when its channel or role was not made. Channels that were there already are hidden from @everyone only after that save (`Changes::sort_late`), and not at all while verification gives no role: until the save the bot gives nobody the Member role. The picked settings go through `api::section_into`, the same checks as a save of one page.

*Check:* the tests `a_refused_call_hurts_only_its_step` and `picked_settings_get_the_checks_of_a_save` (crates/dashboard/src/auto_setup/runs.rs).
