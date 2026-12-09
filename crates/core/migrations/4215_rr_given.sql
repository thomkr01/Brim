-- The members a reaction role menu gave a role to (button, drop-down or reaction), kept also when
-- the post is deleted. The Overview's "Remove role from members" takes a left-over role only from
-- these members, never from members who got it another way.
CREATE TABLE rr_given (
    guild_id BIGINT NOT NULL,
    role_id  BIGINT NOT NULL,
    user_id  BIGINT NOT NULL,
    PRIMARY KEY (guild_id, role_id, user_id)
);
CREATE INDEX rr_given_user ON rr_given (guild_id, user_id);

-- Reaction picks were the only record so far.
INSERT INTO rr_given (guild_id, role_id, user_id)
SELECT DISTINCT guild_id, role_id, user_id FROM rr_picks
ON CONFLICT DO NOTHING;
