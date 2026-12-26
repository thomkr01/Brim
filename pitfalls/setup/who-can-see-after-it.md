# Members, staff or a role saw too little or too much after a setup

When: A setup or Fix changes who sees a channel, or makes a Member role.
Do: Look from each side at the planned end: a new member, a member who was there, staff, other bots. Use the one rule for private, `security::closed`, and the one role body, `security::member_role_perms`. What is closed stays closed.
Why: It was tried as the owner, who sees everything.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup, dashboard server.

## Cases

### A blank server waited for a role that nobody needs

The pass that gives the members here the Member role ran on every server, also with only the owner and bots in it. A role that Brim could not give made it fail and start again without end, for nobody.

*Avoid:* ask first who would lose a channel without the role: not the owner of the server, no bot, nobody with Administrator (`verify_pass::loses`). The member count of the server answers it for a blank one (`verify_pass::alone`); one page of members is read only when it can matter. With nobody the pass is marked as done (`verify_pass::nobody`), so no later sweep asks for it.

*Check:* the tests `on_a_blank_server_nobody_is_given_a_role` (crates/dashboard/src/auto_setup/runs.rs) and `nobody_is_given_a_role_on_a_server_with_nobody_to_shut_out` (crates/bot/src/verify/way_in_tests.rs).

### A channel of one main role was opened to the other

"A main role sees it" counted as "it is for members". With the main roles Crew and VIP, a channel that let in only VIP was opened to Crew: by the standard set, and after VIP was deleted by the notes and by the saved layout.

*Avoid:* a channel is for members only when every main role sees it. `auto_setup::open_to` notes only those, `Rules::load` asks the same of the saved layout with the main roles of that time, and `standard_overwrites` leaves a channel alone that lets in only some main roles and that Brim did not open.

*Check:* the test `a_channel_of_one_main_role_is_not_handed_to_the_other` (crates/dashboard/src/auto_setup/runs.rs).

### A log channel made by a Fix was closed to the staff

The Fix "Create channel" made the log channels in a private category that only Brim and the owner could see. The setup gives the staff their access in a later step of its own, and the Fix had no such step.

*Avoid:* what makes a private channel for the staff also lets them in. The Fixes that make log channels end with `ops::staff_in`, which is the step of the setup (`channel_access::staff_access`).

*Check:* the test `a_new_log_channel_lets_the_staff_in` (runs.rs).

### A new Member role could do nothing

The Member role gets what @everyone may do. After a setup @everyone has nothing, so the role that the Fix made then had nothing either: members could not write or talk, no row said it, and a setup did not repair it.

*Avoid:* one rule for the role in a setup and a Fix, `security::member_role_perms`: the safe part of @everyone, or `MEMBER_SET` when Brim emptied @everyone (`way_in::emptied`). A role that a Fix makes is noted in `auto_setup_runs.made`, so it is repaired later. Where the server itself closed @everyone, no role is made and the person is asked for theirs.

*Check:* the tests `a_new_member_role_lets_members_talk` (crates/dashboard/src/auto_setup/runs.rs) and `the_members_role_never_gets_a_dangerous_permission` (crates/antinuke/src/security.rs).

### A new Member role did not get the channels of the deleted one

Discord takes the permissions of a deleted role off every channel. #rules then let in only Brim and the staff, and the standard set read it as a private channel. What setup says before it starts used another rule, so it did not name the channel either.

*Avoid:* one rule says private, `security::closed`, for what is changed and for what is told. After each setup and Fix, `Made::open` notes every channel that a main role sees, with that role and what it was denied, because nothing in Discord keeps it.

*Check:* the test `the_new_member_role_gets_every_channel_of_the_old_one` (crates/dashboard/src/auto_setup/runs.rs).

### Another member role was picked and saw nothing

After a setup the main role and the verification role were changed to another role. Every channel stayed with the old one, so new members saw nothing, while the Overview was green and setup said that all was on.

*Avoid:* "on" needs a look from the new member's side: `channel_access::shut_out` asks what the role that verification gives can open, also with verification on. The notes in `Made::open` count for a role that lives but is no main role any more, so a setup and the Fix (`channel_access::hand_over`) give the new role what Brim opened for the old one, and nothing else.

*Check:* the test `another_member_role_gets_what_brim_opened` (crates/dashboard/src/auto_setup/runs.rs).

### Booster and integration roles kept an automatic View on every open channel, so an unverified booster skipped verification.

The standard set gave every Discord "managed" role the bits of the main roles. A managed role is also the Server Booster role and any integration or subscriber role, which a member gets without verifying. *Avoid:* only a bot's own role (`RoleImg::bot`, from Discord's `tags.bot_id`; the bot's `GuildInfo::bots`) keeps the access. Other managed roles are `known` to the standard set (their overwrite never makes a channel one with its own access), may be picked in Channel Setup (`Ctx::pickable` leaves out bot roles only), and the old automatic allow is found by `security::stray_managed` (an open channel, exactly the old standard bits, no deny) and removed by the Overview row's Fix (`channel_access::standard_access`). What Channel Setup gave on purpose is a limited channel's picked role or an overwrite with other bits, which never match. Channel Setup cannot write such a role onto an open channel (the Advanced grid leaves managed roles out), so an allow of it there is never one Channel Setup made; access for such a role is a limited channel with the role picked.

### One closed channel counted as the way in for sure

On a server whose only channel was a room for a few people, setup asked for the role of that room as the main role, and nobody could go on without one. On a server with no channel of its own, the Overview said that the Member role opens no channel, because the notes of the setup named the new Information channels.
*Avoid:* nothing on the server tells the one real channel of a small server from a private room, so setup asks and the person may go on without a role (`channel_access::Other::rooms`). The Overview row for it has a Keep (`way_in::ONE_ROOM`). Never guess that it is private: then new members stay outside and nobody is told. Information is to read and proves nothing about a way in (`shut_out`).
*Check:* `one_closed_channel_is_asked_about` (the role picked, and the setup without it), `a_server_with_no_channels_has_no_row`.

### Setup hid the channels from the members who were already there

Setup saved the settings and hid the channels at once. The bot gives the members their role one by one, which takes long on a big server. Until then they saw nothing but the verification channel, and with the bot away or its role too low it stayed so.

*Avoid:* after the save the run waits until the Verify button is there (`way_in::button`), then asks the bot for the pass and waits for it (`Run::bot_ready`, `brim_core::verify_pass`). The changes that take something from @everyone are `late` and go out only then. When the bot does not answer or Discord refuses, `Changes::stay_open` takes them out and `left` says why. A verification that begins again clears the note of the older pass (`verify_pass::begin`), or the new role would count as given.

*Check:* the tests `the_members_get_the_role_before_a_channel_is_hidden` and `without_the_role_no_channel_is_hidden` (crates/dashboard/src/auto_setup/runs.rs).

### Setup made a Member role that opened none of the channels

On a server where each channel is closed to everyone and open to a role of its own ("Verified"), setup made a Member role, left the closed channels closed, and said that all is well. New members saw only Information. The check asked if @everyone may see channels on the server and not in the channels. It also took Connect on a text channel for a way in, and it asked the notes of a finished setup, which a first setup does not have. A role with only Mention @everyone was left out as dangerous, though many servers have that on the role for all members.

*Avoid:* ask the planned end of the setup what a verified member can do: write in a text channel, connect to a voice channel, and only in channels that Brim did not make. When only another role opens the channels, ask for that role before the first change.

*Check:* the tests `a_role_that_opens_each_channel_is_asked_for` and `a_server_to_read_is_set_up`.

### Setup opened channels that the server had closed

The rule was: a channel is for members unless Channel Setup or a layout of Brim's limited it. So a channel that only had the deny of @everyone (an archive, a vault) was opened to every member, and the Overview's Fix did the same.

*Avoid:* what members cannot see now stays closed: one rule, `security::closed`, for the setup, the Overview row, its Fix and Information. A channel is open by plan only when Brim made it (`auto_setup::made`), the saved layout has it open, or Brim opened it for a main role that was deleted since (`Made::open`). `channel_access::Rules::load` is the only place that collects these. The setup names what stays closed before it starts.

*Check:* the tests `a_channel_closed_to_members_stays_closed` (crates/dashboard/src/auto_setup/runs.rs) and `only_a_channel_brim_left_half_done_opens_again` (crates/antinuke/src/security.rs).

### The Fix for @everyone took permissions from other bots

The setup gave the other bots what @everyone lost, the Overview's Fix did not, so a music bot could stop working after it. Both gave members Create Expressions and Create Events, which the next Overview row then asked to take away.

*Avoid:* `ops::everyone_to_main` gives all new permissions, those of the bots too, and `security::for_members` says what a member may get. A row about the permissions of @everyone names those it has, never a fixed list.

*Check:* the tests `the_fix_for_everyone_keeps_other_bots_working` and `after_setup_a_lock_stops_members` (crates/dashboard/src/auto_setup/runs.rs); the second one has the exact list of rows that may stay on a new server.

### The log channels stayed open to everyone

Every change that hides a channel from @everyone waited until the members had their role. For a server's own Logs or Staff category that was wrong: the log channels were made in it while it was open, and stayed open when the bot did not answer.

*Avoid:* only a change that hides a channel which members see at the end is `late` (`Changes::sort_late`). A category that was there is changed before a channel is made in it, and no channel is made in one that Discord does not let Brim close. `works` counts Logging only when members cannot read its channel.

*Check:* the test `staff_channels_never_wait_for_the_members` (crates/dashboard/src/auto_setup/runs.rs).

### The Member role of setup had every permission of @everyone

Setup made the Member role with no `permissions` in the body. Discord then copies those of @everyone, and on a new server that has Mention @everyone. Brim calls such a role dangerous, so it did not give it, and nobody passed verification.

*Avoid:* a role body comes from `brim_core::make::role`, which always names the permissions. A Member role from an older run is repaired only when its id is in `auto_setup_runs.made`. A role the owner made or picked is never changed (only a Mention @everyone that it copied goes, see setup-lock-stopped-nobody.md): when Brim may not give it, setup says so before it starts.

*Check:* the test `only_brims_own_member_role_is_repaired` (crates/dashboard/src/auto_setup/runs.rs).

### The staff could not see a new Logs category until the next setup

Setup let the staff into the Staff and Logs categories, and a later step made the Logs category again for the ticket log.

*Avoid:* a step that gives access to a set of channels runs after every step that can make one of them.

*Check:* the test `a_new_logs_category_gets_its_channels_back` (crates/dashboard/src/auto_setup/runs.rs).
