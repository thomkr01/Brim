# Each setup read all members of the server

To take over a role that looks like Brim's, the setup must know that no member holds it. It read up to 20 pages of members for that on every run, also when the role was the one that Brim had saved.

*Avoid:* look first in what is saved: the picked quarantine role and the roles in `auto_setup::made` are Brim's own. Read the members only when none of them is there.

*Check:* the end of the test `a_new_server_is_set_up_with_few_calls` (crates/dashboard/src/auto_setup/runs.rs): a second run reads no members.
