# Verification off after a setup shut every new member out

Setup closes the channels to everyone without the Member role, and only verification gives that role. With verification off, new members saw nothing. The texts said they get full access, a Keep made the row of the part green, and "Move to main roles" was offered and did the same harm.

*Avoid:* a part that others lean on is not only "off by choice": what its absence breaks has a row of its own that a Keep of the part does not hide (`channel_access::shut_out`, row `members_shut`). A change that closes something to people without a main role asks `security::gate` first, in the row and in the route.

*Check:* the test `closed_channels_with_verification_off_are_a_fault` (crates/dashboard/src/auto_setup/runs.rs).
