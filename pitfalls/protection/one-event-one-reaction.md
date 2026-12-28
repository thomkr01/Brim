# One attack started one reaction per event, or none for all of them together

When: Many events of one attack can start the same punishment, log, alert or lock.
Do: Run one reaction per server and actor, and let later events add to it. A harder punishment still goes through. Cap a repeated log per time window. A new trip during a panic adds to the live set.
Why: Each event was handled as if it were alone.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod filters, joins and verification, panic mode and lockdown, restore and undo.

## Cases

### A bot rename reads as a new name.

The post-join username filter dedupes on username + global name + nick. Its Rename action changes the nick, so the echo update looked like a new bad name and the bot would rename on every update; a dehoist nick on a member the filter already punished would punish them again. *Avoid:* for Rename the dedupe key leaves out the nick, and a clean nick counts as done (`joingate::post_join_key`). Auto-dehoist skips a name the filter matched, and its output always starts with a letter or digit, so dehoisting twice changes nothing.

### A burst guard that also softened a different punishment.

The 10 s grace claim after a heat punishment turned a scam or NSFW hit whose filter says Ban into a plain delete, and the crowd's similarity part tied with the scam part and won the "biggest part" pick (`max_by` keeps the last of equal values). Root cause: a guard against punishing one burst twice was applied to every punishment, and a tie went to whatever was pushed last. Letting instant hits skip the window multiplied a scam burst into one warn or ban per message; a per-message "done" marker checked before acting and set after let two passes over one message both punish, and blocked a Ban after a strike on the same message.
*Avoid:* rank punishments (delete < warn < timeout/strike < kick < ban) and, within the window per member (`HeatState::claim_rank`) and per (message, author) (`automod::ACTED`), act only on a stronger one; claim before acting, under the lock, and give the claim back on an error that is not `Punished`, only while the stored claim is still this pass's own (compare and restore), so a stronger claim another pass made meanwhile stays. A tie in `top_part` goes to the first part, and `heat` adds every instant part (blacklisted words too) before the spam parts.

### A Discord rule's own timeout stopped Brim's case.

The guard against two cases for one burst read the member's timeout end, which the rule's "Timeout User" action had just set. No case, log or DM was made. *Avoid:* ask `commands::brim_timed_out` too: only a timeout that Brim asked for counts. Test: `a_rule_s_own_timeout_keeps_brim_s_case`.

### A limit of one message per 10 minutes moved on with each event.

`protected::dm_due` wrote the time of each unlock, also when no DM went out. Who unlocked a log channel every 9 minutes gave the owner one DM and then none. *Avoid:* keep the time of the message that was sent, not of the last event. *Check:* `the_lock_dm_comes_again_after_ten_minutes`.

### A second heat panic replaced the first wave of raiders.

`panic::note` inserted a fresh raider set and end time, releasing wave 1 early. *Avoid:* while heat panic is on, a new trip adds to the live set and keeps the later end.

### A take-back log could flood the anti-nuke channel.

A reaction-role or level bot that gives a permit role on every click made one take-back log per click. *Avoid:* `guard_permit_roles` logs one message per (guild, actor, role set) per 10 minutes (`take_back_log_due`); the next log says how many were taken back since. The take-back itself always runs. For a staff (guarded) permit the owner also gets one DM at the fifth take-back of the same (guild, actor, role set) (`owner_dm_due`, in memory); weak permits never DM.

### An ended raid started again from its own joins.

`RaidDetector` and `VoiceRaidDetector` kept the joins of the span after a raid ended. The next join after the end counted the raid's own joins, so a second raid started at once. *Avoid:* after the end, count only joins made after the end (`r.at >= ended`).

### Anti-nuke tripped once per event, not once per nuke.

Past the limit every audit entry returned `Quarantine`, each in its own task, so a 20-channel nuke started about 16 quarantine-and-revert runs. They read the same unreverted rows, so the backup recreated the same deleted channel several times (the copy has a new id, so the next run still saw the original as missing) and opened as many cases and owner alerts.
*Avoid:* one run per (guild, actor) (`App::nuke_runs`). A later event only logs its row and asks the running run to revert once more; the run frees its claim in the same step that finds nothing new, so no action falls between two runs. The `nuke_revert` guard job is due after 120 s and a run under rate limits can take longer: the scheduler skips a guard whose run is alive, and the job path takes the same claim. An actor an earlier run already quarantined only gets the revert, no second case or alert. `panic::start` undoes its claim and category exemptions when its `panic_end` job cannot be saved (else mod commands stay locked with nothing to end them), and checks and inserts `panic_runs` in one step (else a second start saves the already exempted overwrites as the old ones).
