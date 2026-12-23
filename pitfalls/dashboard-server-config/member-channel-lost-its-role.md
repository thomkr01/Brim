# A new Member role did not get the channels of the deleted one

Discord takes the permissions of a deleted role off every channel. #rules then let in only Brim and the staff, and the standard set read it as a private channel. What setup says before it starts used another rule, so it did not name the channel either.

*Avoid:* one rule says private, `security::closed`, for what is changed and for what is told. After each setup and Fix, `Made::open` notes every channel that a main role sees, with that role and what it was denied, because nothing in Discord keeps it.

*Check:* the test `the_new_member_role_gets_every_channel_of_the_old_one` (crates/dashboard/src/auto_setup/runs.rs).
