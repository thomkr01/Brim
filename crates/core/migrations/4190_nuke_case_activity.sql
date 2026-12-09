-- The time of a nuke case's last action: a case stays open 10 minutes after it, for the bot and the
-- dashboard alike (`brim_core::protect::why`). Old cases start at their own start, so none of them
-- counts as open after the update.
ALTER TABLE nuke_incidents ADD COLUMN updated_at TIMESTAMPTZ NOT NULL DEFAULT now();
UPDATE nuke_incidents SET updated_at = created_at;
