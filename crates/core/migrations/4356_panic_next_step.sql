-- The panic mode log says what Brim does now through a placeholder: it does not always lock the
-- server. Edited copies that kept the old sentence get the placeholder too.
UPDATE bot_messages
SET message = replace(message::text, 'Brim will lockdown the server and run a scan.', '{next_step}')::jsonb
WHERE key = 'log.panic.triggered';
UPDATE bot_messages_undo
SET message = replace(message::text, 'Brim will lockdown the server and run a scan.', '{next_step}')::jsonb
WHERE key = 'log.panic.triggered';
