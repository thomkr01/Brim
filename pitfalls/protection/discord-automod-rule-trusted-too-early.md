# A Discord AutoMod rule changed without Brim knowing who changed it

When: Code reads, writes, caches or acts on a Discord AutoMod rule.
Do: Act only on a rule state that a trusted person approved (`automod_rule_approved`). The keyword sync owns every field of its rule. Clear the cache at `GuildCreate`. Brim still reads each word itself.
Why: Anybody with the Discord permission can edit the rule, and an audit entry can be missed or late.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod filters, Auto Mod links.

## Cases

### A Discord AutoMod rule edited by someone without a permit still drove Brim's punishments.

Brim runs its own actions (timeout, kick, ban) on hits of a native rule. Anyone with Manage Server can change that rule's keywords, so a member without a permit could make Brim punish innocent messages. *Avoid:* `native::on_rule_audit` reads the audit entry of every rule create or update (live and replayed, anti-nuke on or off). A change by someone who is not Owner, EO, TA or a `dashboard_edit` permit puts the rule in `automod_rule_untrusted` (migration 3925), and `on_native_hit` skips it until a trusted change. A failed permit lookup counts as untrusted; it runs once per entry inside the D20 inflight guard; the newest audit id per rule wins, so a replayed or slower older trusted entry cannot clear a newer untrusted one. Hits between the gateway's rule update and its audit entry wait up to 30 s (`native::rule_changed`). The bot's own entries keep the verdict, since its keyword sync rewrites only part of a rule; a dashboard edit marks the rule trusted itself (`lockdown::trust_rule`). A rollback drops an old `ban_sync` section. The bot's own keyword rule is synced back by `automod::on_rule_change`; no other Discord-side setting feeds a Brim action.

### A Discord AutoMod timeout left no case.

`native.rs` only timed out. *Avoid:* the timeout DMs, makes a case with feature `discord_automod`, saves proof and logs the filter.

### A rate gate dropped the last event.

`on_rule_change` ignored a change less than 60 s after the last sync, so a quick second edit in Discord stayed. *Avoid:* a gate that drops events schedules one run at the window's end (`keyword_rule_sync` job, deduplicated per guild).

### A save in the dashboard dropped parts of the rule.

Discord replaces `trigger_metadata` on a PATCH. `RuleSpec` had no regex patterns, and a saved Brim mention scope stood over Discord's mention raid protection, so Save, Rename and "Review and approve" removed both. *Avoid:* `RuleSpec` carries every part that `rule_body` sends, also what no page shows. Test: `a_listed_rule_saved_unchanged_keeps_what_the_page_does_not_show`.

### A trusted audit entry approved a later change.

`on_rule_audit` cleared the hold (`seen_audit`) before it fetched the rule, and approved whatever the fetch returned, also when a newer gateway update had already changed it. *Avoid:* write the approval before `seen_audit`, and only when no gateway update of the rule came more than `LATER_MS` (5 s) after the entry's snowflake time; that later change waits for its own entry. A failed fetch is logged in the AutoMod log and approves nothing.

### Brim's rule stayed on in Discord after its switch went off.

The sync ran only while "Use Discord's AutoMod keyword blacklist instead" was on, and it did not look at the Auto Mod switch. After either went off, Discord blocked the old words for good, and the dashboard hides that rule. *Avoid:* `rule_lists` gives no words for each state in which the rule must be off, and the sync runs once more after the option went off (`rule_left`: the approval of Brim's last sync is there). *Check:* `the_keyword_rule_goes_off_with_its_switch`.

### Handing a filter to Discord dropped what did not fit.

"Use Discord AutoMod for words" switched the local word filter off for messages, while the synced rule silently left out words over 60 characters, words past 1000 and regex past 10 or 260 characters, and a failed sync was only a trace line. Skipping only the words Discord held also fails open: Discord's rule never sees webhook, app, forward or poll text, exempts admins, can be edited or deleted in Discord, and an in-memory "synced" flag does not survive a restart. *Avoid:* a message that reached the bot was not blocked by Discord, so the local filter always reads every word (with lookalikes); the Discord rule is extra, never a reason to read less. The sync still runs on each save, alerts the automod log when it fails, and syncs the rule back when someone changes or deletes it in Discord (once a minute at most). Thread and reaction names use the same local list, so "Migrate words" only turns the sync on and keeps the lists. Same root cause for reactions and threads: with the auto timeouts off, `activity::heat_up` skipped the strike and the strike-cap lockdown that messages still record.

### The audit-log guard for AutoMod rules misses changes it never sees.

`automod_rule_untrusted` is filled only from audit entries. A bot without View Audit Log, more than 1000 entries while it was down, or a change made before the deploy leaves no verdict, so the rule still drives Brim's actions. *Avoid:* the bot acts only on a rule state a trusted person approved (`automod_rule_approved`, migration 3926). `discord_api::rule_fingerprint` hashes everything that decides hits (lists sorted, missing fields read as empty), so the twilight model and Discord's JSON give one hash (test `twilight_and_discord_json_give_one_fingerprint`). Approvals come from: a dashboard create, edit or switch (`discord_api::approve_rule` in `lockdown.rs`, with the rule Discord returns; a switch approves only if nothing but `enabled` changed since the stored approval, else the Editor is told to review and save it); a trusted actor's audit entry (`native::on_rule_audit` fetches the rule); the bot's keyword sync (actor = bot). The bot keeps each rule's latest fingerprint from gateway create and update events and a fetch of the guild's rules on a miss; a failed fetch takes no action. At GuildCreate, while the guild has no done marker, rules without an approval are approved once (`approved_by` 0, the rule-0 row marks the guild done) unless `automod_rule_untrusted` holds them. A not-approved hit logs once per rule and fingerprint. The audit guard and its 30 s hold stay as a second layer and to name who changed the rule.

### The dashboard could edit or turn off Brim's own keyword rule.

*Avoid:* the rules list hides it; create and update refuse its name; update and delete read the rule first (`not_ours`). The switch reads first and approves only when nothing else changed, and only when Discord's answer is the rule it read with just the switch changed.

### The keyword sync approved a rule it only partly wrote.

`sync_keyword_rule` sent only the keywords, regex, action and switch, and the bot approved the rule Discord returned, so an exempt role or channel or allow list added in Discord by someone without a permit was kept and approved by the next sync. *Avoid:* the sync owns every field the fingerprint covers: the full `trigger_metadata` (allow list empty), `exempt_roles` from the roles of permits whose whitelist has `words` or `all` (`automod::word_exempt_roles`: only roles that exist and may carry a permit, at most 20), and `exempt_channels` empty. Only then is approving what Discord returns right. `on_rule_change` compares the whole rule (`rule_matches` folds keyword case, then compares fingerprints), so any other change in Discord is synced back. Permit saves write a config version, whose NOTIFY runs the sync. Discord's exempt roles exempt every holder of the role, while Brim's own filter reads only the member's top permit; the local filter still counts every word (`synced_words_still_count_locally`).

### The rule cache outlived a new gateway session.

`RULES` and `FILLED` were filled once per process. A new session (not a resume) can miss rule events, so a held fingerprint could be old. *Avoid:* GuildCreate clears the guild's `FILLED` flag and `RULES` entries (under the `FILL` lock); the next hit or the first-start fetch reads them again.
