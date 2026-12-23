-- Auto Setup as a plan that is made in one go: what a run needs to go on after a restart of the
-- dashboard, and what the page shows when it ended. The first three are empty again at its end.
ALTER TABLE auto_setup_runs
    -- What the person chose at the start.
    ADD COLUMN choices JSONB,
    -- The changes the run makes, with ids of its own for things that are not there yet.
    ADD COLUMN plan JSONB,
    -- The changes done, and the id Discord gave each made role and channel.
    ADD COLUMN progress JSONB,
    ADD COLUMN began TIMESTAMPTZ,
    -- Until when Discord makes the run wait.
    ADD COLUMN wait_until TIMESTAMPTZ,
    -- The sections that really work after the run, and what is left to do.
    ADD COLUMN works JSONB,
    ADD COLUMN todo JSONB;
