# A part was switched on before it could work

When: A setup or switch turns on a part that shuts people out or needs a channel, role or module.
Do: Make the things first and switch on last. Ask first if a person can get in (`ops::may_verify`). Turn on its module, and fill all recommended values (`fill`). "On" in the result needs proof of the last step.
Why: The switch was the easy first step.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server.

## Cases

### "Turn on" gave a part its switch and nothing else

The Overview's "Turn on" saved only `enabled`. Join Gate was then on with no filter, so it stopped nobody, and the next Overview row said that the setup differs from the Setup wizard. The wizard had the same gap: it filled the recommended values only for a part whose switch was never saved.

*Avoid:* everything that turns a protection on with recommended values uses `fill` (`crates/dashboard/ui/src/wizard.rs`, included by the server). It fills only what nobody saved. A Fix that adds a punishment says so in its row (`security_setup::explain`).

*Check:* the tests `turn_on_saves_the_switch_as_a_version` (ops.rs), `an_off_row_says_which_punishments_turn_on_adds` (security_setup.rs), and the UI tests `fill_keeps_every_saved_value` and `the_recommended_draft_fills_a_part_that_is_on`.

### "Use Setup wizard values" was refused each time with Website

Website needs the Action Nothing. The recommended Action is Kick. With Website kept, the Fix still wrote Kick, and the save was refused. "Turn on" of Verification had the same fault.

*Avoid:* a recommended value that depends on another setting is judged with the value that setting ends up with. Every code that fills verification calls `security_setup::website` after it.

*Check:* the tests `a_kept_website_keeps_its_action` (security_setup.rs) and `the_fix_turns_on_a_verification_with_website` (auto_setup/runs.rs).

### A page saved a verification role that Brim may not give

A main or verification role with a dangerous permission, or above Brim's role, was saved without a word. Brim then gave it to nobody, and hiding the channels shut every new member out.

*Avoid:* a save that adds such a role is refused with the one thing to do (`give_role::unfit`, the bot's own rule). A role that is saved already does not stop another change of the section. The setup says it before its first change (`blocks`, kind `role`), and the standard set does not hide channels while no role can be given (`channel_access::blocked`).

*Check:* the test `a_role_brim_may_not_give_is_refused_before_it_shuts_anyone_out` (crates/dashboard/src/auto_setup/runs.rs).

### After setup a lockdown stopped nobody

A lock took writing from the main roles alone. While @everyone may write too, or nobody holds the main role yet, every member could still write. The Overview showed it only after the setup.

*Avoid:* a lock takes writing from the main roles and from @everyone while it has it, and the unlock puts both back (`lockdown::locked_roles`, for the server, blind and channel lock and the check). A lock of one channel denies @everyone only where it may write, because that deny reaches staff and bots too. Setup still moves what @everyone may do to the Member role that Brim made (`ops::everyone_to_main`), and takes it from @everyone last, after the members have the role. Mention @everyone goes to nobody; a role that only copied it loses it too. A main role the owner picked is not changed.

*Check:* the tests `a_lock_takes_writing_from_everyone_beside_the_main_roles` (crates/automod/src/lockdown.rs) and `after_setup_a_lock_stops_members` (crates/dashboard/src/auto_setup/runs.rs), which counts by Discord's rule who can write.

### Auto Setup made log channels while Logging was off

Auto Setup turned on only the Protection module. With the Logging module off it still made the log channels, and they stayed empty of message, member, channel and role logs. The Overview had no row for it, and none for a golden channel that was off.

*Avoid:* Auto Setup turns on the module of each part it builds (`auto_setup::turn_on`). A part of the setup that can be off has an Overview row with Keep, so the two never disagree in silence.

*Check:* the tests `auto_setup_turns_its_modules_on` (auto_setup.rs) and `a_golden_channel_or_logging_that_is_off_has_one_row` (overview_on.rs).

### The result of a setup said Verification was on while every channel was open

"Not known yet" counted as "works". After Stop during the wait for the members, or a refused last step, Verification stood on the list of what is on.

*Avoid:* a part counts as on only with proof that its last step is done (`auto_setup::verifies`).

*Check:* the test `verification_is_on_only_when_the_channels_are_closed` (crates/dashboard/src/auto_setup/runs.rs).

### Verification off after a setup shut every new member out

Setup closes the channels to everyone without the Member role, and only verification gives that role. With verification off, new members saw nothing. The texts said they get full access, a Keep made the row of the part green, and "Move to main roles" was offered and did the same harm.

*Avoid:* a part that others lean on is not only "off by choice": what its absence breaks has a row of its own that a Keep of the part does not hide (`channel_access::shut_out`, row `members_shut`). A change that closes something to people without a main role asks `security::gate` first, in the row and in the route.

*Check:* the test `closed_channels_with_verification_off_are_a_fault` (crates/dashboard/src/auto_setup/runs.rs).

### Verification was on before its channel and role were there

The page saved verification as on, then the run made the Member role, the bot made the channel at the next join, and the channels were hidden from everyone without the role. When one of them failed, members could not get in.

*Avoid:* the run saves all settings once, after the roles and channels are made (`Run::save`). `auto_setup::settings` puts a part back to what it was when its channel or role was not made. Channels that were there already are hidden from @everyone only after that save (`Changes::sort_late`), and not at all while verification gives no role: until the save the bot gives nobody the Member role. The picked settings go through `api::section_into`, the same checks as a save of one page.

*Check:* the tests `a_refused_call_hurts_only_its_step` and `picked_settings_get_the_checks_of_a_save` (crates/dashboard/src/auto_setup/runs.rs).

### Verification went on before anyone could verify

Setup saved verification as on together with everything else. The bot posted the Verify button after that, and only when verification was on. When the channel or the button then failed, new members had a time limit and nothing to press.

*Avoid:* the switch is the last write, not part of the first save. The order is one function chain in `crates/dashboard/src/way_in.rs`: role, channel that people without the role see, button (`button`, which the bot also posts with verification off when it is asked), then `turn_on`. A setup and the Overview's Fixes both use it. A part that fails leaves verification as it was.

*Check:* the tests `verification_waits_for_its_button` and `the_fix_turns_verification_on_after_its_button` (crates/dashboard/src/auto_setup/runs.rs), and `the_button_is_there_before_verification_goes_on` (crates/bot/src/verify/way_in_tests.rs).

### Verification went on with no role to give

The Overview's "Turn on" for verification only set the switch. With no main role, or one that Brim may not give, new members solved the captcha and still could not get in. The other way round, a server without verification got a red row for its missing main role, and the Fix made a Member role that nobody needed.

*Avoid:* a switch that shuts people out asks first whether they can get in. `ops::may_verify` decides with the same rule as the bot (`give_role::Know`); without a role the row leads to the setup, and the route refuses. The main role row is a fault only while something needs the role (`security::main_roles`).

*Check:* the tests `verification_is_not_turned_on_without_a_role_to_give` (runs.rs), `with_verification_off_no_member_role_is_made` (ops.rs) and `setup_rows_follow_permits_whitelist_and_bot_role` (security.rs).

### Website was offered where nobody can verify there

Website needs captcha keys on the machine that runs Brim. Without them the setup still offered it, turned it on, and nobody could get in. The recommended Action Kick was also refused with Website, so the verification settings were not saved at all.

*Avoid:* the schema leaves Website out while `verify::keys()` has nothing, but for a server that has it saved (`sections::no_website`), and a setup with it is blocked. One function sets its Action to Nothing for the page and the server (`wizard::website`).

*Check:* the tests `website_is_not_offered_without_captcha_keys` and `picked_settings_get_the_checks_of_a_save` (crates/dashboard/src/auto_setup/runs.rs), `website_has_no_action` (ui/src/wizard.rs), and "Website" in `tests/e2e/setup.js`.
