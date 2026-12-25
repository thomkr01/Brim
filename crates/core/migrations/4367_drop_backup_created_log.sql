-- A new backup shows on the Backups page and is not posted any more: the edited texts of its log go.
DELETE FROM bot_messages WHERE key = 'log.server.backup_created';
DELETE FROM bot_messages_undo WHERE key = 'log.server.backup_created';
