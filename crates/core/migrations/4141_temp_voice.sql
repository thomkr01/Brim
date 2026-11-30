-- Temporary voice channels Brim makes when a member joins a "Join to create" channel. A row lives
-- as long as its channel. `owner_id` stays while the owner is away (the channel is then
-- claimable); one channel per owner in a server. `empty_since` and `claimable_since` start the
-- one minute waits.
CREATE TABLE temp_voice_channels (
    channel_id       BIGINT PRIMARY KEY,
    guild_id         BIGINT NOT NULL,
    creator_id       BIGINT NOT NULL,
    owner_id         BIGINT NOT NULL,
    made_at          TIMESTAMPTZ NOT NULL DEFAULT now(),
    locked           BOOLEAN NOT NULL DEFAULT true,
    hidden           BOOLEAN NOT NULL DEFAULT true,
    empty_since      TIMESTAMPTZ,
    claimable_since  TIMESTAMPTZ
);
CREATE UNIQUE INDEX temp_voice_one_owner ON temp_voice_channels (guild_id, owner_id);
CREATE INDEX temp_voice_guild ON temp_voice_channels (guild_id);

-- Members the owner invited or removed. They go with the channel or with the overwrite.
CREATE TABLE temp_voice_access (
    channel_id BIGINT NOT NULL REFERENCES temp_voice_channels (channel_id) ON DELETE CASCADE,
    user_id    BIGINT NOT NULL,
    kind       TEXT NOT NULL CHECK (kind IN ('invited', 'blocked')),
    added_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (channel_id, user_id)
);
