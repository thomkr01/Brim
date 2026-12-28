# A setup lost a save, ran twice or left no trace

When: A setup or create works for some seconds in Discord while a person can save.
Do: Claim one row per server (`auto_setup_runs`). Decide from the read in the last transaction. Run the work in `tokio::spawn`. Write the config log with the version. A write that turns a part on goes through `sections::module_channels` or `hold`.
Why: The state was read before the slow part and written after it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup.

## Cases

### "Setup channel" left no config-change log line and posted a second panel.

`verify_channel` committed a version without `log_change`, and posted the verify panel on every press, also into the channel that was already set. *Avoid:* every route that commits a version calls `log_change` with it. The panel is posted only into a new or taken-over channel.

### A Discord create in a request handler was not cancel-safe.

"+ New channel" ran Channel Setup's create inside the handler, so a closed tab could leave a made channel with no log line and the push lock held until rollback; a failing step after the create (its position) read as "not made" and a retry made a second channel. *Avoid:* run locked Discord work in `tokio::spawn` (like push); once the thing exists, later step failures are warnings.

### A settings import turned Tickets or Temporary voice on with no channels, and the switch made channels during a raid or a lockdown.

Only the section save made the channels of a part it turned on; the import stored `enabled: true` with the ids of the file dropped, so the part ran with nothing to work in. The save also asked Discord while Brim protected the server, and it dropped its setup locks instead of ending them, so a quick second save could get "being set up in another tab" (the pattern in database.md). *Avoid:* every write that turns a part on goes through `sections::module_channels` (section save, import) or `hold` (the one-click Tickets setup): it refuses while `protecting` is true, holds the draft lock shared and the part's lock in one transaction, reads the version again before any Discord call, and ends the locks with `Held::done` after the commit. An import keeps this server's own channels of the part where the file's ids were dropped, so nothing is made twice.

### Auto Setup and the log channel button could make the channels twice.

The button took the log lock, and a setup run did not. *Avoid:* `sections::run_locks` takes every lock that a button for the same channels takes. Each is a try lock, so neither side waits. Test: `a_setup_run_and_the_log_button_wait_for_each_other`.

### Auto Setup lost a save made during its Discord calls.

Auto Setup decided "no custom permits yet" from its first read and then replaced `permits.custom` with the two default permits, so permits saved during its 10 or more seconds of Discord calls were gone. A save in that time also made its final `commit` return 409 after the roles and channels were made, and the level roles were written with no config version. *Avoid:* decide from the read in the final transaction (`no_custom`). Write the level roles together with a `bump`, under the config lock and only for levels nobody changed since the first read (`new_levels`). Put the setup's changed fields onto the newest version under the config lock (`put_changes`) instead of refusing the whole run.

### The golden channel setup made a second channel from old settings

The golden setup and its Overview fix read the settings, then took the lock. A second person whose read came before the first commit, and whose lock came after it, made another channel, and only the commit was refused. *Avoid:* a lock of a setup reads the version again before it gives the lock out (`Held::unchanged`). *Check:* `the_golden_lock_refuses_settings_read_before_another_setup`.

### Two Auto Setup runs could write the same server at once, and the permits came only at the end.

The run was one long request with no lock. A second tab, or a page reload, started a second run on the same draft. The staff levels and the default permits were written only at the save, so a step that failed before it left the staff roles with no permits. *Avoid:* one row per server in `auto_setup_runs` (migration 4235) is the lock: a start claims it with one `INSERT ... ON CONFLICT ... WHERE` and a run that has not moved for 2 minutes counts as cut (the dashboard goes on with it after one, `auto_setup::go_on`). Each call saves its state. `sections::Staff::save` writes the levels and permits in the transaction that saves the settings, also when the run ends early. While `protect::why` is set the run ends (protection first): a heartbeat sets `discord::Pace::halt`, and the next call or wait stops. The row carries the run's id (`run`): a run that lost its row to a newer one writes nothing more, and the heartbeat keeps a long step from looking cut off.
