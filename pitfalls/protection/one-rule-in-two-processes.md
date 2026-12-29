# A rule stood in the bot and in the dashboard, and they moved apart

When: Bot and dashboard, or several features, need the same rule.
Do: Write it once in `brim_core` and call it from each.
Why: A copy was quicker.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: moderation, permits.

## Cases

### Four checks for a "new" serious problem used three rules

A push compared the ids of the Overview rows, so a role that got one more dangerous permission was not new. A save in Edit in Discord and a setup compared the text too, so a role with one dangerous permission less was new and was refused. *Avoid:* compare what a row names: `push::layout::Problems::new_since` takes a problem as new when its id is new or it names a role, channel or permission more. Tests: `a_problem_is_new_only_when_it_names_something_more`, `a_serious_row_names_its_permissions_roles_and_channels`.

### Four features had four copies of the rule "may Brim give this role", and they disagreed.

Reaction roles refused a role with a dangerous channel overwrite, a quarantine, warned or verification role; forms and the giveaway winner role checked only permits and dangerous role permissions; verification did not check Brim's role order; the dashboard save and the Overview had their own copies; the bot and the dashboard tied the main roles to verification under two conditions. So a form or giveaway could hand out the quarantine role or a role that manages a channel. *Avoid:* every give asks `brim_core::give_role::refusal` (bot `give_role::allowed`, dashboard `give_role::Know`); a feature that may give its own tied roles says so with `For`. A new feature that gives roles uses the same rule and the bar `bars::GIVES_ROLE`.

### The owner notice read Panic Mode by its account count only.

Panic Mode also runs on heat with a count of 0. A save that turned the heat trigger off sent the owner no "protection was turned off" notice, and a count of 0 with the heat trigger on sent a false one. *Avoid:* ask `brim_core::sections::part_on` whether a part is on. Test: `what_turned_off`.

### The same rule written twice drifts.

The dashboard's Report button had its own copy of the bot's report checks and missed some: permit holders, a quarantined moderator's saved roles, a server that opted out, and putting a rejected entry back to pending. The permit rule drifted the same way: the bot used the member's highest-ranked permit only, the dashboard the union of all their permits. *Avoid:* a rule both processes enforce lives once in `brim_core` (`raiders::report`, `raiders::not_collectable`, `raiders::allow`); each side only looks up what only it can reach (Discord) and passes it in. Both sides read `permits::top_permit` (ties: the oldest permit). The appeal rules live only in the dashboard.
