# A deletion of personal data took what must stay, or left something

When: You change what a person's data request deletes or keeps.
Do: Every step uses the same keep rule (`CASE_KEEP`). Logins go only through `forget_logins`. A kept ban is a keyed hash. Keep the row that a number series is read from.
Why: Several steps each had their own rule.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: database.

## Cases

### A data delete kept a member's live warn and then cleared its points anyway.

Owner rule: warns stay until they expire. `PLACES` keeps a warn that still counts, but `ANONYMIZE` then set `user_id = 0` on every case the delete left, and `warn_points` reads by `user_id`, so an approved `/mydata delete` wiped the warn points at once. Nothing removed the kept warn later. Root cause: "kept" was written for the delete but not for the step that strips the person from what is left, and a row kept "until it ends" had no one to end it. *Avoid:* every step of a person-level delete uses the same keep condition (`CASE_KEEP` and the same live test in `ANONYMIZE`); a row kept until it ends names what removes it: `persondata::sweep_kept` runs hourly from the scheduler and finishes done delete requests for rows made before the request, never later ones: an ended warn, a handled report or appeal, a closed ticket. It reads every done request, with no time window (a window of one warn life would leave a warn that a restored backup brings back); migration 4040 adds the indexes by person it needs. Tickets lose the person only when closed, and the "Not NSFW" rows are the server's.

### A data delete left the staff roles in Discord

The delete removed the list rows but queued no `permit_sync`. *Avoid:* every writer that takes a person off a staff list queues the sync. *Test:* `a_delete_of_a_staff_member_queues_the_permit_sync`.

### A first draft of the data delete removed the person's dashboard 2FA, open items and the newest case.

With the authenticator row gone, whoever holds the Discord account could enrol a new one by DM code; deleting the newest case let its number be given to another member. Root cause: the delete list came from "every table with the user id", not from what each row is for. *Avoid:* a person-level delete (`core::persondata`) keeps a running timed action and the row a number sequence is read from; those are kept or lose the person (`ANONYMIZE`). Open reports and appeals go at once and an open ticket loses the person. The 2FA goes only with the dashboard login, when the bot owner approves the delete (`dashboard::datareq::decide`), never the approver's own. An export leaves out other people's ids and text that can name them (report reasons, which servers reported a raider).

### A kept entry that blocks a deleted person.

After a delete, the Raider List, the appeal and report blacklists and Ban Sync must still block the person, but hold no ID. Root cause risk: a plain hash of a Discord ID is reversed by trying all IDs, and a stand-in that changes after a restart stops matching. *Avoid:* the stand-in is a keyed hash from `forms::derived_key("kept-person")`, negative so it never clashes with a real ID (`persondata::stand_in`); every table that holds one is in `persondata::HASHED`, and every path where the person or staff give the real ID again (join, ban, unban, an interaction, a typed or picked ID on the dashboard) calls `persondata::return_person` first. *Check:* `every_kept_place_is_hashed_or_has_a_reason`, `every_hashed_table_comes_back`.

### A kept row with user 0 was read as a member

A data delete keeps an open ticket and some cases with `user_id = 0`. `Id::new(0)` panics, so each message in such a ticket stopped Auto Mod there, and the auto close task ended for all servers. *Avoid:* read an id from a row that a delete can set to 0 with `Id::new_checked` (tickets), or leave the member out (cases, `cases::TARGET`). *Test:* `an_open_ticket_of_a_deleted_member_still_works_and_closes`, `a_case_with_no_member_lifts_nobody`.

### A name in a text and an ID in JSON stayed

The Sent log kept the name of a member who used /tag, and a nuke incident kept the ID in its JSON. The test for listed columns sees only number columns. *Avoid:* store no member name in a text; an ID in JSON has its line in `persondata::ANONYMIZE`. *Test:* `show_and_erase_cover_the_list`.

### A person's own data request has no approver.

A request runs at once as the person's decision (`by` = the person in the `data_request` job). The bot's job accepts that only for the same person; a job naming anyone else must be the bot owner, and the person's own failed request ends as failed so they can ask again. Logins and 2FA cannot be deleted by the bot's role, so they go through `forget_logins` (SECURITY DEFINER, granted to both roles). *Avoid:* never add a second place that deletes `dash_session` or `dash_totp` for a data deletion; call `forget_logins`. *Check:* `datareq` tests in core, bot and dashboard.

### A second delete hit the unique index of the first

A delete sets `user_id` to 0 on an open ticket, and the indexes of one open ticket per member counted 0 as a member. The second delete in a server rolled back on each try. *Avoid:* a unique index over a column that a delete sets to a shared value leaves that value out (migration 4369). *Test:* `a_second_member_with_an_open_ticket_can_delete_too`.
