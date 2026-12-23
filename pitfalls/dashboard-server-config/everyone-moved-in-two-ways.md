# The Fix for @everyone took permissions from other bots

The setup gave the other bots what @everyone lost, the Overview's Fix did not, so a music bot could stop working after it. Both gave members Create Expressions and Create Events, which the next Overview row then asked to take away.

*Avoid:* `ops::everyone_to_main` gives all new permissions, those of the bots too, and `security::for_members` says what a member may get. A row about the permissions of @everyone names those it has, never a fixed list.

*Check:* the tests `the_fix_for_everyone_keeps_other_bots_working` and `after_setup_a_lock_stops_members` (crates/dashboard/src/auto_setup/runs.rs); the second one has the exact list of rows that may stay on a new server.
