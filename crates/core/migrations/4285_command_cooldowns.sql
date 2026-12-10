-- When a member may use a command again, for the cooldown a server sets on a command.
-- The end is kept here, so a restart does not end a cooldown early.
CREATE TABLE command_cooldowns (
    guild_id BIGINT NOT NULL,
    user_id BIGINT NOT NULL,
    name TEXT NOT NULL,
    until TIMESTAMPTZ NOT NULL,
    PRIMARY KEY (guild_id, user_id, name)
);
CREATE INDEX command_cooldowns_until ON command_cooldowns (until);
