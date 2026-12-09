-- Work Brim gave up on after its last try (B34): the job row is deleted, so the Overview keeps
-- this copy for 7 days with "Run again". Pruned hourly by the bot.
CREATE TABLE IF NOT EXISTS jobs_given_up (
    id BIGSERIAL PRIMARY KEY,
    guild_id BIGINT NOT NULL,
    kind TEXT NOT NULL,
    payload JSONB NOT NULL DEFAULT '{}',
    error TEXT NOT NULL DEFAULT '',
    at TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX IF NOT EXISTS jobs_given_up_guild ON jobs_given_up (guild_id, at);
