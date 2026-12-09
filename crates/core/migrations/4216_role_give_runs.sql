-- "Give a role to everyone" (Channel Setup > Roles > Advanced): one run per server. The heavy job
-- `role_give_all` pages the members from `after` and adds its counts in the same write, so a try
-- after a failure goes on from the last page done and counts each member once. `who`: all
-- members, humans, bots, or members with `with_role`. Stop sets `stopped`; the job ends at its next
-- page. `no` counts the runs: a job of a stopped run never writes into the next one.
-- `purge_guild` deletes the row of a removed server.
CREATE TABLE role_give_runs (
    guild_id    BIGINT PRIMARY KEY,
    no          BIGINT NOT NULL DEFAULT 1,
    role_id     BIGINT NOT NULL,
    who         TEXT NOT NULL CHECK (who IN ('all', 'humans', 'bots', 'role')),
    with_role   BIGINT,
    started_by  BIGINT NOT NULL,
    state       TEXT NOT NULL CHECK (state IN ('running', 'done', 'stopped', 'failed')),
    total       BIGINT NOT NULL DEFAULT 0,
    after       BIGINT,
    seen        BIGINT NOT NULL DEFAULT 0,
    given       BIGINT NOT NULL DEFAULT 0,
    had         BIGINT NOT NULL DEFAULT 0,
    quarantined BIGINT NOT NULL DEFAULT 0,
    raiders     BIGINT NOT NULL DEFAULT 0,
    refused     BIGINT NOT NULL DEFAULT 0,
    why         TEXT,
    started_at  TIMESTAMPTZ NOT NULL DEFAULT now(),
    ended_at    TIMESTAMPTZ
);
