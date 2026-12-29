# Brim's own work was read as a change by hand

When: A layout check or backup compare reads all channels, or Brim writes to Discord outside a push.
Do: Leave out temporary channels through `layout::temp_channels`. Wrap each own setup in `discord::recording` and record it with `layout::record_own`. Read the base version at the start, inside the lock.
Why: The check could not tell Brim's changes from other people's.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup, dashboard server, restore and undo.

## Cases

### A Fix that failed part way left its changes out of the saved layout

An Overview Fix, a Lockdown Fix or a setup that Discord refused part way did not put its successful writes into the saved layout, so Channel Setup listed them as made in Discord. *Avoid:* call `layout::record_own` before the error of the write or of the save returns. Test: `a_fix_that_fails_part_way_is_taken_into_the_saved_layout`.

### A push's layout version was read after the push.

`after_push` read the newest version once Discord was done, so an Owner's "Save again" became the base: the new channel was added twice and the "layout changed during the push" guard never fired. *Avoid:* read the base version at the start, inside the lock, and write with `HAVING max(version) = <that version>` (`layout::record`); a mismatch skips the write and says so. A push saves no version with a serious problem the saved layout did not have (`blocking` on both, compared by check id).

### A rollback's channels showed as changes made by hand.

The section save and the import wrapped `module_channels` in `discord::recording`; the config rollback called it bare, so what it made or removed stayed "made in Discord". *Avoid:* every caller of a shared maker records it, not only the maker's first caller. Test: `a_rollback_takes_its_channels_into_the_saved_layout`.

### A temporary voice channel showed the badge "Ticket".

`push::layout::Temp` had a set for forms and one for locks, none for temporary voice channels, which went only into `open`; `view` labelled everything else in `open` "Ticket". *Avoid:* every kind of channel Brim makes for itself has its own set in `Temp` and its own label and note in `view` and `temp_note`; a new kind never falls through to the ticket label. The check: `temp_channels_come_from_the_ticket_and_lock_records` asserts `Temp::voice` holds the voice channel.

### Brim's own setups showed in Layout Guard as changes made by hand on Discord.

Auto Setup, the tickets and log setup, a module turned on, the golden channel and an Overview Fix wrote to Discord but not to the saved layout, so Layout Guard flagged Brim's own work. *Avoid:* wrap every setup that writes to Discord in `discord::recording` and call `layout::record_own` after it. It takes in only what the setup wrote (`Touched`), noted only when Discord took the write: a whole channel or role only when it was made or deleted; for an edit only the fields it sent that Discord still has (a field changed by hand since stays a difference); else one overwrite, a moved place, or the settings keys it set. Taking a whole object for a position list or one overwrite saved every change made by hand on it as Brim's (review 2026-12-09). It skips while a push or a protection runs, when the settings get weaker, and when a new serious problem appears, counted per check and what it names. A new setup path must do the same.

### Fix issues on the Lockdown page read as "Changed in Discord"

The Overview row's Fix took its writes into the saved layout, and the same Fix on the Lockdown page did not, so Layout Guard listed Brim's own change.
*Avoid:* every way into a write records it (`discord::recording`, `layout::record_own`), not only one caller.
*Check:* `fix_issues_is_taken_into_the_saved_layout` (crates/dashboard/src/auto_setup/runs.rs).

### Layout Guard took open ticket channels as part of the server layout.

Each open ticket showed as "Made in Discord, not in the layout", and "Save again" wrote it into the layout, so the guard reported it deleted once the ticket closed. A layout image was the whole live channel list; Brim's temporary ticket channels were not told apart.
*Avoid:* `layout::temp_channels` reads Brim's ticket records and the held lock's `locked_channel` (the lockdown's `#server-locked`) by channel id (one query, never name or category, so nobody can hide a channel from the guard with a ticket-like name or by moving it into the ticket category). Open ones are left out of the live side of the compare, of every save, push and roll back; the saved side drops any channel a ticket record names, so an old layout holding a ticket channel shows nothing when it closes. A closed ticket whose channel still exists counts like any other channel. Channel Setup marks the row "Ticket" or "Lockdown": no drag, rename, delete or move, and `hold_fixed` drops those draft fields on the server. A new feature that makes temporary channels joins this list.

### The saved layout took in role moves that Brim did not make

Layout Guard takes what a setup wrote into the saved layout. A role order call names many roles, and each took its new number, while the others kept the old one. So a new role could look higher than a role above Brim, and a role that somebody had moved above Brim's counted as moved by the setup.

*Avoid:* a role order call moves only roles below Brim's own. The numbers of two different days are never mixed: `layout::place_roles` builds one order and numbers it again.

*Check:* the test `a_role_list_takes_in_nothing_above_brim` (crates/dashboard/src/layout.rs).
