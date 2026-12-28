# One thing was made twice

When: Code finds or makes a channel, role, webhook, message or panel.
Do: Give it one maker function, under a lock on its key, and store the id at once. Before a second try, look for what the first one made.
Why: Two makers, or a crash after Discord made it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup, jobs, Message Builder, tickets.

## Cases

### A nuke revert and a restore could make the same channel twice (2026-12-09).

`backup::recreate` and `backup::restore` ran side by side. *Avoid:* both hold one lock per server (`rewrite_lock`). A nuke revert that waits for the lock marks itself (`RevertWaits`); a panic restore stops at its next step (`halt`), lets the revert go first, and then runs again with what is left (it matches the remade objects by name).

### A queued push could make a channel twice, loop on a 404, and hold the heavy lane (2026-12-05, before it landed).

The id of a made channel or role was stored only when the push was still running: a Stop, a crash or the lane's time limit between Discord's answer and the save lost it, and the next run made a second one. A 404 always read the server again, so a 404 that was not a deleted target looped for ever. A slice of 40 minutes let four pushes hold all heavy places from other servers' backup loads. *Avoid:* the live draft takes a made id also after a Stop (`run::swap`); before each create the job writes what it makes (`creating`), and a resume takes the one Discord made after that time (`run::adopt`); a 404 reads again at most twice in a row; a push gives its place back every 3 minutes; a rate-limit wait checks the protection pause again before it sends the step.

### An edited golden channel warning was posted again.

The warning was found by its title or full text, which an edit can fill with the count. Each update then posted one more, or `shows` read the old count as current. *Avoid:* render the saved entry with a mark for each value and match the posted message against that form; compare fields and footer too. Test: `an_edited_golden_warning_is_updated_not_posted_again`.

### Known limit: a crash right after Discord made a channel can still make a second one when the match is not clear.

A create whose answer was lost (a crash, a Stop or a timeout after Discord made it) is found again on the next read: the channel with the same name, kind and category, made after the step began (with a 30 s margin for the two clocks). `run::adopt` takes it only when exactly one channel fits. With none, or with two (for example someone made a channel of the same name by hand in the same 30 seconds), it makes the create again, so a second channel can appear. A Stop also clears the record of the create in flight. *Avoid:* nothing more is built for this: the window is a crash plus a same-name channel within 30 s. Roll back or Backups can remove the extra channel. Do not widen `adopt` to guess between two channels.

### Two first sends made two webhooks in one channel.

The webhook was looked up, then made, with no lock, so two sends at once each made one and the row kept only the last. *Avoid:* "find or make" of an outside resource runs under a lock on its key (here `pg_advisory_xact_lock` per channel), and the made-again path names the stale id so a racing caller reuses the fresh one.

### Two presses at once made the log channels twice.

Log channel setup and the log channel Fixes took no lock, so two admins made both sets and one kept a Conflict. *Avoid:* `sections::log_lock` from before the first Discord call until the commit, with the version read again under it. Test: `a_second_log_setup_waits_for_the_first`.

### Two tickets at once made two ticket categories.

`tickets::ensure_category` looked for the category and created it when missing, with nothing between. *Avoid:* a per-server `tokio::sync::Mutex` holds look and create together (one bot process per database); per server, because it is held across Discord calls.
