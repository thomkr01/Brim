-- Indexes by person for the places a data request reads and deletes over all servers: without them
-- each preview and each delete reads the whole table.
CREATE INDEX IF NOT EXISTS action_log_by_target ON action_log (target_id);
CREATE INDEX IF NOT EXISTS message_sends_dm_user ON message_sends (dm_user) WHERE dm_user IS NOT NULL;
CREATE INDEX IF NOT EXISTS button_presses_user ON button_presses (user_id);
CREATE INDEX IF NOT EXISTS ban_sync_links_user ON ban_sync_links (user_id);
CREATE INDEX IF NOT EXISTS invite_links_by_owner ON invite_links (owner_id);
