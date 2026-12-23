# A Fix reported only an error although its channel was made

"Create channel" makes the channel, saves it, and then lets the staff in. When Discord refused the last part, the page showed only that error.

*Avoid:* after the first change that stays, an error says what was made and what is left, with the row that does the rest (`ops::staff_in_new`).

*Check:* the test `a_fix_says_what_it_made_when_a_later_part_is_refused` (crates/dashboard/src/auto_setup/runs.rs).
