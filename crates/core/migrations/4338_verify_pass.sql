-- How far the bot is with giving the verification roles to the members already here: members looked
-- at, members in the server, members Discord refused, and the roles that a whole pass went through
-- everyone with. `refused_at`: when `refused` was last found. The setup hides no channel before the
-- pass is done. Additive.
ALTER TABLE verify_started
    ADD COLUMN pass_done INT NOT NULL DEFAULT 0,
    ADD COLUMN pass_total INT NOT NULL DEFAULT 0,
    ADD COLUMN pass_missed INT NOT NULL DEFAULT 0,
    ADD COLUMN pass_roles BIGINT[],
    ADD COLUMN refused_at TIMESTAMPTZ;
