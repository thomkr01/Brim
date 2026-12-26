# A read that failed stopped or changed the protection

When: A protection reads a config, a level, a list, a row or the audit log that can fail.
Do: Write down what the unread case does. Count the action, use the last good config (`App::cfg_or_last`), make the repair, and punish nobody whose level is unread. A failed exemption check means "not exempt" for the count only. A new bot whose adder cannot be read is blocked.
Why: `?` or a default turned "I do not know" into "allowed", "exempt" or "guilty".
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Anti-Nuke guards, Auto Mod filters, Auto Mod links, jobs, joins and verification.

## Cases

### A config read error skipped an audit entry's guards and count.

`on_audit_as` used `app.cfg(..)?`, and the cache is empty after each save, `relink` and a listener reconnect. The entry was marked handled with no count and no `action_log` row. *Avoid:* `App::cfg_or_last` falls back to the last config loaded (kept through `forget`, set only by a read that is not stale), else after one retry returns Err with the defaults: the guards undo with nobody punished, the action is saved with `counted` 0 (`log_uncounted`) so `/revert` can undo it, and staff are told. The nuke run and its later passes use the same fallback.

### A DB error at GuildCreate skipped the missed-rejoin quarantine.

The `guild_left` delete and `owner_seen` used `?` before `requarantine_missed`, which queues its retry only once it starts. *Avoid:* in `on_guild_create` each step logs its error and the next one runs.

### A DB error before or in a nuke run skipped containment, the report or the retry.

`quarantine_and_revert` queued its guard job and read `still_contained` with `?`, so a DB error left the nuker free. A failed `revert_actor` returned with `?`, skipping report and panic, and the guard job was deleted anyway. *Avoid:* a failed guard write runs without a guard; `still_contained` returns a bool and a failed read counts as not contained. An unreadable config in `revert_and_report` and `quarantine_as` runs the defaults (auto quarantine on, no Quarantine role, so roles are cleared) and logs the error to Anti Nuke; the run is then done (no retry for the config error alone). Without the config the Quarantine role is unknown and counts as "other", so `row_flags` keeps the row: no `released` (saved roles stay) and the row's `on_join`. A member who already has a quarantine row keeps their roles then (owner decision; stripping would take the Quarantine role that holds them); revert and report still run. Such a member still loses every role with dangerous permissions (`strip_dangerous`: a row can outlive a release by hand) and counts as quarantined only while at most one non-managed role is left. A retry does only what is left: `resume_nuke` contains whenever `still_contained` is false, and reports and runs panic only when no run reported yet; `mark_reported` (in memory and as `reported` on the guard job) runs right after every report step. `revert_actor` reads the deleted-object rows before any inverse runs, so a failed read cannot leave run inverses unmarked. A failed final `UPDATE action_log` is a warning; its rows stay in memory (`UNMARKED`), are skipped by the next revert and marked with it, so no deleted channel or role is recreated twice. Accepted (owner decision): when the `reported` mark cannot be saved and the bot restarts, the retry reports a second time. A failed revert logs, reports with an empty summary plus a failure log, counts towards panic, and returns the error at the end; the guard job is finished only on `Ok`, so it reruns the revert.

### A failed `action_log` insert skipped the anti-nuke count.

`count_at` returned on the insert error before `on_actions_at`. *Avoid:* log the insert error and keep counting; only that action's revert row and its count after a restart (`seed_windows`) are lost.

### A failed config read let a join skip its checks.

`on_join` returned at a failed config read before the rejoin quarantine ran. *Avoid:* the rejoin quarantine runs first, then `cfg_or_last` (the last good config).

### A failed join lock read skipped the whole join.

`lockdown::join_lock(..).await?` returned from `on_join` before raid counting, verification and the Join Gate, so a pool timeout in a raid let every joiner in unchecked. *Avoid:* an unread lock is logged and skips only the lock's kick or ban. Do not queue a retry: `raid_punish` does not read the lock again, so it would kick joiners when no lock is on. `on_join` returns only when `punish_or_retry` removed the joiner (a lock kick that did not remove them, by refusal or a retry due in 30 s, must not skip counting, holding and the gate).

### A failed level lookup quarantined whoever deleted the verification channel.

`verify::deleted::on_audit` read a failed owner or level lookup as `Level::None`, so a Discord 5xx made the owner, an Extra Owner or a Trusted Admin who deleted the channel a quarantine target. *Avoid:* the D12b rule: an unread level means make the channel again and punish nobody (`Deleter::Unread`), and the alert says the level could not be read. No other `unwrap_or(Level::None)` is left in the bot.

### A failed whitelist lookup dropped the action.

`on_audit` used `app.whitelisted(..)?`, so a 5xx or timeout returned before the action was logged or counted: a nuke during a Discord hiccup was never stopped or reverted. An error in the exemption check was handled as "exempt".
*Avoid:* on a protection path a failed exemption check means "not exempt" for counting. The instant tripwires (`guard_perms`, the hold) still stop on the error, as #97 asks for staff. During a nuke the level is reused for 5 s (`App::whitelisted`), cleared on every member update or leave before the event's first await; a lookup that raced a clear is not kept (as D66).

### A live nuke run quarantined an immune member whose level could not be read, and a rank breach with an unread level was left in place.

`count_audit` counts an action when the whitelist lookup fails, but the live run then contained without asking the level, so a Discord 5xx made an Owner, Extra Owner or Trusted Admin a quarantine target. `resume_nuke` folded the level into `contain = false`, which `revert_and_report` reads as "contained earlier", so the report said "Quarantined" and hid channels from a free actor. `guard_rank` returned on an unread actor level, so a ban of a permit holder stayed with no log. *Avoid:* the Contain step asks `is_immune` itself on every run: Ok(false) contains; Ok(true) and Err contain nobody and say why; Err fails the run so the `nuke_revert` guard job asks again. `guard_rank` undoes as for the lowest level and logs "their level could not be read". `voice_nuke::apply` counts as `count_audit` does (no `?` on the whitelist lookup).

### A loop breaker failed open.

After 5 reverts in 10 minutes for one (guild, actor, member), `fight_stopped` and `permit_fight_stopped` stopped every revert, so the bot that fought Brim won. *Avoid:* a breaker on a security revert slows it down (here at most one revert a minute, `FIGHT_SLOW`), never stops it; the alert stays once per window.

### A nuke retry quarantined a member made immune since, and a config failure reported a member as contained while a role it could not take kept them armed.

`resume_nuke` contained whenever the actor was free, without asking their level, and `strip_dangerous` only looked at dangerous roles below the bot. *Avoid:* a retry contains only when `is_immune` answers Ok(false) (an unread level does not punish, and the next retry asks again); the config-failure strip reports success only when no dangerous role is left at all, including roles above the bot and managed ones.

### A REST call on the join path had no time limit.

`invites::used_invite` ran before raid detection on every join and waited out Discord's rate limit, so in a raid each joiner's detection queued behind the invites bucket.
*Avoid:* a lookup on a protection path gets `tokio::time::timeout` (1.5 s); a timeout means "unknown". Raid detection runs before every REST call of the join (invite lookup, bot adder, verification quarantine); the invite is added to the raid record and `raid_log` afterwards (`note_invite`). The join path makes no invite call: the per-guild tracker (`invites.rs`) fetches in its own task and Join Gate reads its answer in a spawned task. The answer can come after the raid triggered (and got a new code), so `note_invite` always notes the invite in the detector and updates rows under the join-time and the current code. A raider the raid removed gets no verification quarantine and no second Join Gate punishment.

### A taken-over guard job kept its lease, heat panic ignored immunity, and the rank guard stopped silently on an unread owner or victim.

A live run reused a pending `nuke_revert` job as it was, so a job a failed run left leased (heavy lease, 900 s) retried 15 minutes late. With a failed whitelist lookup, `count_at` added heat and called `panic::note_heat` for an immune actor. A retry that contained a nuker opened no case. `guard_rank` used `?` on the owner and the victim's level. *Avoid:* the takeover is one `UPDATE .. SET run_at = now + 120 s, locked_until = NULL .. RETURNING id` (safe: a job runs only under the run claim); `count_at` asks `is_immune` before heat panic (immune: no panic; unread: counts); the late containment opens a case and names it; any unread level in `guard_rank` undoes as if the victim were the owner and the actor had no level, and logs. Discord logs say only "not saved"; the database error goes to tracing. `first_in` prunes past 10 000 keys.

### An unread level, whitelist or strike row left the scam or spam message posted.

`check_message` used `?` on the whitelist and level reads (a member GET per tripped message, in the bucket the bans use), and `strike_member` on the strike read and write, all before the delete. *Avoid:* read the level once per message from the message's own member roles (`author_level` through `App::cached_level`; a member fetch only without a member, none for a webhook); the words, links, automod, crowd and trip checks all use it. Moving only the trip read left a member GET per blacklisted link for the whitelist. The level cache also serves `punish_crowd`'s `whitelisted` reads. A failed read deletes the message, punishes nobody and returns the error; `strike_member` deletes the tracked messages when the strike read or write fails.

### The golden channel used the stored level, and an error let the message through.

*Avoid:* the catch reads the level with the message's own roles (`cached_level`). An error deletes the message and logs it.

### The unauthorized-bot filter let a bot in when the audit lookup failed.

A bot whose adder could not be read (5xx, 429, entry not written yet), or whose adder's immunity check failed, counted as authorised. "Unknown" was read as "allowed" on a protection path.
*Avoid:* `welcome::bot_adder_retry` retries once after 1.5 s (each try bounded to 3 s); Join Gate blocks the bot when that fails too, finds no entry, or the adder's level cannot be read. The mock Discord answers `audit-logs` (`Mock::audit`, `fail_audit`).

### Verification fetched the joiner's level on every join.

`verify::on_join` called `is_immune` (a member GET) though `on_join` had read the level from the join's roles: one extra GET per joiner in the bans' bucket. *Avoid:* `verify::on_join` takes the `immune` that `joiner_immune` read; unread (None) holds the member.
