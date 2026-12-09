-- One case counter per server that only goes up. Case numbers came from MAX(case_no) + 1, so after
-- the newest case was deleted its number was given again, and an old log's undo button acted on
-- the new case and its member. Additive: an older binary still reads MAX(case_no), and the new
-- code takes the larger of the counter and MAX(case_no), so a number is never given twice.
CREATE TABLE case_counters (
    guild_id BIGINT PRIMARY KEY,
    last     INTEGER NOT NULL
);
INSERT INTO case_counters (guild_id, last)
SELECT guild_id, max(case_no) FROM cases GROUP BY guild_id;
