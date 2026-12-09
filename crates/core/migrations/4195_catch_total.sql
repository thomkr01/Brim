-- The golden channel's caught counter keeps one number per server for the hits older than 90
-- days. The bot's hourly prune moves those rows into it, so catch_hits stays small.
CREATE TABLE IF NOT EXISTS catch_total (
    guild_id BIGINT PRIMARY KEY,
    n        BIGINT NOT NULL
);
