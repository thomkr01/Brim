-- Auto Setup runs as a background run: one row per server holds the run now going on or the last
-- one. The row is the lock (a second run starts only when this one ended or stopped moving), the
-- step it is on and each step's result, and every role and channel Auto Setup made in this server,
-- so a later run changes only what Brim made.
CREATE TABLE auto_setup_runs (
    guild_id BIGINT PRIMARY KEY,
    -- The run that holds the row: a run whose id is gone lost the row and writes nothing more.
    run BIGINT NOT NULL DEFAULT 0,
    -- running, waiting (Brim protects the server), done, stopped, failed
    state TEXT NOT NULL,
    step INT NOT NULL DEFAULT 0,
    steps JSONB NOT NULL DEFAULT '[]',
    note TEXT,
    stop BOOLEAN NOT NULL DEFAULT false,
    -- {"roles": [ids], "channels": [ids]}
    made JSONB NOT NULL DEFAULT '{}',
    started_by BIGINT NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now()
);
