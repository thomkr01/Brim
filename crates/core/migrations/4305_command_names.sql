-- Renamed commands. The ticket commands greetingmessage, closingmessage and logging are now ticketgreeting,
-- ticketclosing and ticketlog, with no old names kept. A server's own settings for these commands
-- (section `commands`) and its own texts for them (bot_messages `cmd.<name>`) move to the new
-- names, on every config version, so a roll back keeps them too.
UPDATE guild_config
SET config = jsonb_set(config #- '{commands,greetingmessage}', '{commands,ticketgreeting}',
                       config->'commands'->'greetingmessage')
WHERE config->'commands' ? 'greetingmessage' AND NOT config->'commands' ? 'ticketgreeting';

UPDATE guild_config
SET config = jsonb_set(config #- '{commands,closingmessage}', '{commands,ticketclosing}',
                       config->'commands'->'closingmessage')
WHERE config->'commands' ? 'closingmessage' AND NOT config->'commands' ? 'ticketclosing';

UPDATE guild_config
SET config = jsonb_set(config #- '{commands,logging}', '{commands,ticketlog}',
                       config->'commands'->'logging')
WHERE config->'commands' ? 'logging' AND NOT config->'commands' ? 'ticketlog';

UPDATE bot_messages b SET key = n.new
FROM (VALUES ('cmd.greetingmessage', 'cmd.ticketgreeting'),
             ('cmd.closingmessage', 'cmd.ticketclosing'),
             ('cmd.logging', 'cmd.ticketlog')) AS n(old, new)
WHERE b.key = n.old
  AND NOT EXISTS (SELECT 1 FROM bot_messages x WHERE x.guild_id = b.guild_id AND x.key = n.new);

-- The settings panel command statics is now keyroles, with no old name kept.
UPDATE guild_config
SET config = jsonb_set(config #- '{commands,statics}', '{commands,keyroles}',
                       config->'commands'->'statics')
WHERE config->'commands' ? 'statics' AND NOT config->'commands' ? 'keyroles';

UPDATE bot_messages b SET key = n.new
FROM (VALUES ('cmd.statics', 'cmd.keyroles'),
             ('reply.panel.statics', 'reply.panel.keyroles')) AS n(old, new)
WHERE b.key = n.old
  AND NOT EXISTS (SELECT 1 FROM bot_messages x WHERE x.guild_id = b.guild_id AND x.key = n.new);

-- The undo copies of edited texts follow their entries.
UPDATE bot_messages_undo SET key = n.new
FROM (VALUES ('cmd.greetingmessage', 'cmd.ticketgreeting'),
             ('cmd.closingmessage', 'cmd.ticketclosing'),
             ('cmd.logging', 'cmd.ticketlog'),
             ('cmd.statics', 'cmd.keyroles'),
             ('reply.panel.statics', 'reply.panel.keyroles')) AS n(old, new)
WHERE bot_messages_undo.key = n.old
  AND NOT EXISTS (SELECT 1 FROM bot_messages_undo x
                  WHERE x.guild_id = bot_messages_undo.guild_id AND x.key = n.new);
