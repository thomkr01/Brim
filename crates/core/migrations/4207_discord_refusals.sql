-- A server where Discord keeps refusing Brim's calls, or where a raid found Brim may not remove
-- members. The Overview shows a row for one hour after `at`.
CREATE TABLE IF NOT EXISTS discord_refusals (
    guild_id BIGINT PRIMARY KEY,
    at TIMESTAMPTZ NOT NULL DEFAULT now()
);
