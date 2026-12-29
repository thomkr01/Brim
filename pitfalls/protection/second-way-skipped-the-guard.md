# A second way to do a staff action skipped its guards

When: You add a button, dashboard route, job or retry that does what a command already does.
Do: Call the same gate as the command (`commands::gated`, `appeals::mod_lock_guard`, `target`) before the first change, and the same work after it (counts, messages). A new route needs at least the permit perm of its page.
Why: The guard stood in the first way in, not in the action.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup, joins and verification, panic mode and lockdown, restore and undo, web app.

## Cases

### `verify` released a listed member and the list took them again.

`unquarantine` and `unban` call `raiders::lifted`; `verify` also ends a quarantine and did not. The Raider List quarantined the member again at the next join. *Avoid:* every staff release of a quarantine that is not verification's join hold calls `lifted`. *Check:* `verify_of_a_listed_member_keeps_the_list_off_them`.

### A command that can end a quarantine skipped every target check.

`t!verify` ends a quarantine but `ModCmd::target` did not list it, so the release guard (staff saved in the quarantine go free only through an owner or TA), the hierarchy check and the self check never ran: the verify permit freed any quarantine, a nuking admin's too. The guard also looked only at permit roles, so a saved role with Administrator but no permit counted as a plain member. Per-command checks hang off `target`; a new member command must be added there by hand.
*Avoid:* every command that acts on a member returns it from `target`. `verify` ends only verification's join quarantine (`on_join`); any other needs the `quarantine` permit; saved roles holding `DANGEROUS_PERMS` count as staff. The dashboard revert skips Unquarantine, the Raider List releases only its own quarantines, verification buttons lift only `on_join`.

### A dashboard action skipped panic mode's mod command lock.

Accepting an appeal unbanned during panic mode while the bot refused `t!unban`, and the dashboard's own Discord client bypassed the `commands::gated` rate limit. *Avoid:* a dashboard path that does what a mod command does checks the lock (`appeals::mod_lock`, from the pending `panic_end` job; only owners, Extra Owners and Trusted Admins pass) and runs as a bot job through the command's own code, not a copy. The accept is the bot job `appeal_accept` -> `appeals::accept_job`, which runs the log button's `decide` (permit, panic lock, rate limit (a breach quarantines), lift, undo, verdict). The dashboard keeps its checks only to answer early, and a refusal is posted in the appeal log. `panic::start` saves the job (without unlock) before its slow category calls, rewrites its payload after each opened category (`end_payload`) so a crash leaves a job that closes what was opened, and deletes it when the start is undone.

### A dashboard switch changed roles while Brim protected the server.

The Staff role switch and "New role" of a reaction roles menu did not ask the protection rule, which every other setup asks. So they changed roles and channel access during an attack or a restore. *Avoid:* a route that makes or changes a role or channel calls `sections::not_protecting` after its permit check. Tests: `the_switch_waits_while_brim_protects`, `no_role_is_made_while_brim_protects`.

### A hand verification left the sticky roles behind.

The verified role given in Discord by someone who may verify only ended the wait. The member's sticky roles stayed `pending`, so no later change was saved, and the join question roles stayed held. *Avoid:* every way to verify ends with `verify::give_held_back`. Test: `a_hand_verification_gives_the_held_roles_back`.

### A kick by a Discord AutoMod rule had no case

Warn and timeout by such a rule made a case, but kick and ban borrowed the way of the Join Gate: no case, and a log under the wrong name.

*Avoid:* an action does what the same action of its own module does, also the case and the log.

*Check:* `a_native_kick_and_ban_make_one_case_and_one_log`.

### A route read data that its page hides.

The Appeal Blacklist page is hidden without the `appeals` permit perm (`access::page`), but its list route needed only Viewer, so any Viewer could read the user ids by the API. The page rule and the route check are written apart. *Avoid:* a route needs at least what its page needs (`api::staff` with the same permit perm), for every route of a hidden page. Test: `the_blacklist_needs_the_appeals_permit_perm`.

### A staff button skipped the panic lock and the rate limit.

The Raider List alert's Allow button wrote the allow straight away, while Ban, Kick and Quarantine go through `commands::apply`/`modcmds::run`, which call `gated`. During panic mode's mod lock, or past the rate limit, a hacked staff account could still let listed raiders in.
*Avoid:* every button or command that acts for staff calls `commands::gated` with the permit it acts under before it changes anything, also when it only lifts or allows.

### A switch in the sidebar is no weaker way in

The open module's On/Off switch in the sidebar (`modules::ModuleSwitch`) saves with the same `PUT /config/<section>` as the General page, so the server's access and 2FA rules apply. It sends the module's whole stored section with `enabled` flipped, never a partial object (the PUT replaces the section).

*Avoid:* a new module switch uses `switch_section` and `ModuleSwitch`; never add a separate route. The switch sits inside the module's link, so its click calls `prevent_default` and `stop_propagation`, and the checkbox follows only the saved config. Turning off asks first (`ask` with `.danger`); the toast, busy flag and 2FA state live in `App`, because the nav is rebuilt when the config changes.

### A verification by hand did not greet or count the member.

`/verify` called `verify::grant`, which only gives the roles. A role given by hand reached `verify::self_grant` too late to see a first pass, since the member held the role already, and with no join quarantine it reached nothing. *Avoid:* every hand way ends in `verify::passed` for a member who had not passed. Test: `a_hand_verification_greets_and_counts`.

### An old `restore_roles` undo row skipped the add roles filters.

`Inverse::RestoreRoles` gave roles back with no check of dangerous or permit roles, while `AddRoles` filters them. *Avoid:* one variant. `RestoreRoles` is gone; serde reads an old `restore_roles` row as `AddRoles` (`#[serde(alias)]`), so it goes through the same filters.

### Dashboard mod actions skipped panic mode's mod command lock.

Appeal deny, dismiss and deny + blacklist, case edits, note add, edit, delete and sweep, and report dismiss and reopen ran during the lock, while their bot twins go through `commands::gated`. Only the appeal accept checked it. *Avoid:* every dashboard route whose bot twin runs `gated` calls `appeals::mod_lock_guard` (Owner, Extra Owner and Trusted Admin pass). The command rate limit of `gated` is still not mirrored (no dashboard rate limits yet).

### Panic mode started by a Trusted Admin loaded the latest backup.

A direct load needs Owner or Extra Owner (`t!backups load`, the dashboard `load`), but the dashboard's panic start needs only Admin, and panic's `LoadLatestBackup` step loaded whatever the trip settings said. *Avoid:* the `panic_start` job carries `by`; `panic::start` takes it, and `may_restore` reads that member's level when the job runs: Owner or Extra Owner loads; anyone else (or an unread level, or an old job without `by`) skips the load with a report line that says why. A trip (no person) loads as set up. A second way to reach an action asks the bar of the first, also through a queued job.

### The others in a crowd skipped the filter's own action.

The member who tripped a crowd got the "Trigger action" of "Similar message"; the others always got a strike, so Delete timed them out and Ban let them stay. *Avoid:* `punish_crowd` takes that filter's action, and never the action of another filter that the last sender tripped (their images, their pings, a word the others may use). Tests: `a_crowd_gets_the_filter_s_own_action`, `a_crowd_does_not_pay_for_the_sender_s_images`.

### The Revert Center undid rows from the dashboard, outside the rewrite lock.

A restore or a nuke revert could run at the same time and fight it, and nothing waited while Brim protected. *Avoid:* the dashboard queues the bot job `revert_rows`, which runs under `backup::as_rewrite` and waits while Brim protects. Never run Discord undo steps in the dashboard.
