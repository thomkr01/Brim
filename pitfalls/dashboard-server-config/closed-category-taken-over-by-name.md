# Setup opened a closed category because of its name

Any category named Information counted as open to members by plan. One that a server kept for its staff was opened, with its synced channels.

*Avoid:* a name says nothing about who may see a channel. `Rules::load` counts Information as for members only when Brim made it, a note of Brim's or the saved layout says it was open. Else `security::closed` decides: it stays closed, setup names it, and Brim makes an Information category of its own.

*Check:* the test `an_information_category_closed_to_members_stays_closed` (crates/dashboard/src/auto_setup/runs.rs).
