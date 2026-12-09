-- The case counter is the bot's alone. A delete by the dashboard would send the numbering back to
-- the highest case number in use, so a deleted newest case number would be given again. The
-- grants are taken in `db.rs`; this trigger keeps it true when an older image grants the
-- dashboard more again. The server purge runs as the owner, so it still deletes the row.
CREATE TRIGGER dashboard_role_limit BEFORE INSERT OR UPDATE OR DELETE ON case_counters
    FOR EACH ROW EXECUTE FUNCTION dashboard_role_limit();
