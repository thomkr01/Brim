-- A data deletion sets `user_id` to 0 on an open ticket. Two such tickets in one place are not two
-- tickets of one member, so they are left out of the one-open-ticket rules.
DROP INDEX tickets_open;
CREATE UNIQUE INDEX tickets_open ON tickets (guild_id, user_id)
    WHERE closed_at IS NULL AND panel IS NULL AND user_id <> 0;
DROP INDEX tickets_open_panel;
CREATE UNIQUE INDEX tickets_open_panel ON tickets (guild_id, user_id, panel, open_slot)
    WHERE closed_at IS NULL AND panel IS NOT NULL AND user_id <> 0;
