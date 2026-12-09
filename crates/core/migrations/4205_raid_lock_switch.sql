-- The join raid lock has its own switch on the Join Raid page (joinraid.lock_on). Before, it worked
-- only while Auto Mod's "Auto lockdown" switch was on. Servers keep what they had: the lock is on
-- where a lock was picked and Auto lockdown was on.
UPDATE guild_config
SET config = jsonb_set(config, '{joinraid,lock_on}', 'true')
WHERE jsonb_typeof(config->'joinraid'->'lock') = 'string'
  AND config->'automod'->'auto_lockdown'->>'enabled' = 'true';
