# An Overview row, its Fix and the feature disagreed

When: You add or change an Overview row or its Fix, a feature a row checks, or show its score.
Do: Send the row through `rowmodel::finish`. The row, the Fix and the feature ask the same function. A part that needs a setting on another page gets a row that says so.
Why: The row had its own copy of the rule.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server, web app.

## Cases

### "Make it again" made nothing and kept the row

The row counted the channel of an event sign-up log, which Brim never makes again. The Fix cleared the dead id, made nothing, and answered ok without a save.
*Avoid:* a Fix saves when the settings changed, not only when it made something.
*Check:* `a_deleted_event_sign_up_log_channel_leaves_the_settings` (crates/dashboard/src/ops.rs).

### A feature needed a setting on another page, and nothing said so.

Reports need a channel set on the Logging page. Without it, members were told "Reports are not set up" and staff saw only "No reports.". Root cause: the need lived in the bot's code only. *Avoid:* a part that cannot work without a setting elsewhere gets an Overview row (`overview_on.rs`) with the same rule as the bot, a Fix where Brim can make the missing thing, and an empty state that names the setting with a link.

### A row offered a Fix that could not do its work.

"Make it again" stood for every deleted channel of a section, but the Fix makes only some of them, so it answered ok and the row stayed. "Post it again" stood also when the channel of the post was gone, so it was always refused. *Avoid:* offer a Fix only when it can do all that the row says (`sections::remade`). Tests: `a_deleted_panel_category_has_no_fix`, `a_reaction_post_without_a_channel_offers_no_repost`.

### Overview rows and their Fixes drifted from the features they check.

Each row was written next to its feature with its own copy of the rule and its own words, and the page held the level, the confirm text and the done text in a match of its own. So the ticket log and voice rows showed with their module off (B52), reaction role rows ignored their switch, the lock check skipped what the page shows, the Channel Setup draft row read only channel items, failing schedules and paused triggers were not counted, an ended giveaway counted as a dead button, Owner-only Fixes looked active to a Trusted Admin and ran in Fix all, the quarantine Fix said "done" when it could not read the channels (B53), the standard access rows were made unique before they were sorted, so the same channel came twice (B54), a full Voice category got a Fix that could not help (B51), "Remove dangerous roles" did nothing for members who already held a role when it went on (B21), and work the bot gave up on left no trace (B34). The root cause: no one place said what a row needs, says and does, and rows did not call the feature's own rule. *Avoid:* every row goes through `rowmodel::finish` (level `need`, `does`, `done`, `line`, `all`, Keep), and `ops::fix` checks `rowmodel::need` first; a row is shown only while its part runs (`overview::on`, the page's own switch) and uses the feature's own check (the push `check`, `lockdown::problems_of`, `roles::unfit`); a Fix that cannot do its work answers an error, never `ok`; sort before `dedup`; a switch that changes who is allowed queues the same sweep the bot runs (`enforce_permits_sweep`). Found also in: the profile row repeated four module rows and the Suspicious account filter row (the score dropped twice), and the NSFW heat field showed on two cards.

### The security command scored fewer parts than the Overview.

The command built the score input by hand, and it had 5 of the 8 module rows. *Avoid:* build the input with `push::live::live_from`, as the Overview does. Test: `security_scores_every_module_of_the_overview`.
