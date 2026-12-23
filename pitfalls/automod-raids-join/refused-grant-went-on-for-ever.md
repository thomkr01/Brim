# A verification role Brim cannot give was tried for ever

When no verification role was safe, or Discord refused the role because it stood above Brim's, the grant to the members already here failed five times, was given up, and was queued again by the next save or sweep. It sent one refused call for each member and told nobody in the server.
*Avoid:* the first refusal of a role ends the calls for that role. Staff read the reason once in the verification log (`verify_started.refused`), the other roles are given, and the grant looks again each hour in silence. A member who left is no failure.
*Check:* `a_verification_role_brim_cannot_give_is_said_once`.
