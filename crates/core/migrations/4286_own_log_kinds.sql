-- Giveaway logs and temporary voice channel logs have their own log types. The edited texts of
-- their entries move to the new keys. Running it twice changes nothing.
UPDATE bot_messages SET key = 'log.temp_voice.' || substr(key, length('log.voice.') + 1)
 WHERE key LIKE 'log.voice.temporary\_channel\_%';
UPDATE bot_messages_undo SET key = 'log.temp_voice.' || substr(key, length('log.voice.') + 1)
 WHERE key LIKE 'log.voice.temporary\_channel\_%';
UPDATE bot_messages SET key = 'log.giveaway.' || substr(key, length('log.server.') + 1)
 WHERE key IN ('log.server.giveaway_started', 'log.server.giveaway_ended', 'log.server.giveaway_cancelled',
               'log.server.giveaway_rerolled', 'log.server.giveaway_edited', 'log.server.giveaway_message_problem');
UPDATE bot_messages_undo SET key = 'log.giveaway.' || substr(key, length('log.server.') + 1)
 WHERE key IN ('log.server.giveaway_started', 'log.server.giveaway_ended', 'log.server.giveaway_cancelled',
               'log.server.giveaway_rerolled', 'log.server.giveaway_edited', 'log.server.giveaway_message_problem');
