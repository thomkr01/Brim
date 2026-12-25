# The quarantine role of a Fix counted as the server's own

"Create role" on the Overview made the quarantine role at the bottom and did not note that Brim made it. Setup moves only the roles that Brim made, so it left the role there.
*Avoid:* each Fix that makes a role or a channel is in the list `makes` of `ops::fix`, which notes it as Brim's. A made quarantine role goes under Brim at once (`sections::lift_quarantine`).
*Check:* `a_quarantine_role_of_a_fix_goes_under_brim`.
