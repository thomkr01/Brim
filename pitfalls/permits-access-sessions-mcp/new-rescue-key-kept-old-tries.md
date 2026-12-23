# A new rescue key was refused for the wrong codes of the old one

Wrong codes are counted on the row of the key, one per server. A new key wrote over the old one but left the count, so its owner could wait up to an hour.

*Avoid:* when a secret is replaced in place, reset everything that was counted against the old one in the same statement.

*Check:* the test `the_old_rescue_key_works_7_days_after_a_handover` (crates/dashboard/src/ops.rs).
