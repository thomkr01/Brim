-- Overview checks the owner chose to keep as they are (owner decision 2026-12-09, questions 8
-- and 9). `shown` is a short hash of what the row said: the keep holds while it says the same.
CREATE TABLE IF NOT EXISTS overview_kept (
    guild_id BIGINT NOT NULL,
    row_id TEXT NOT NULL,
    shown TEXT NOT NULL,
    at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (guild_id, row_id)
);
