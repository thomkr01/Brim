-- The result of the last daily database backup for the MCP server's `status`: times and the fixed
-- problem word only, as on the Overview.
CREATE VIEW mcp_db_backup AS
    SELECT ran_at, local_at, off_at, off_on, problem FROM db_backup_status;
GRANT SELECT ON mcp_db_backup TO tommybot_mcp;
