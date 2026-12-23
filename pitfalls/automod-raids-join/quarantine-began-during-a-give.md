# A quarantine that began during a give left the role on

The passes that give a role read the quarantine list once, or just before the give. A quarantine writes its row first and then sets the member's roles, so one that began while the give was on its way took away the roles from before, and the new role came after it: a quarantined member who saw the server.
*Avoid:* ask the database right before each give and once after it, and take the role back (`permit_sync::undo_if_held`). It costs no Discord call unless it happened.
*Check:* `a_quarantine_during_a_give_takes_the_role_back`.
