# A page or text sent people to a step that was not there

When: A text tells people to do something on a page, or a row reports a fault.
Do: The page has the button for it, also for the part-finished case. A row that Brim cannot be sure of has a Keep that is accepted. The check that shows a button is the check of its action.
Why: The text and the button were written at different times.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server, panic mode and lockdown.

## Cases

### A Keep that was offered was always refused

The button and the route each had a list of the rows that may be kept. "Channels outside a category" was only on the first. A Keep from an old page was also taken while the part was on, and hid the next time it went off.

*Avoid:* one list, by row id (`rowmodel::choice`). A Keep of a part that is off is stored only when the settings say it is off, read under the lock of the save.

*Check:* the tests `every_keep_that_is_offered_is_taken` and `closed_channels_with_verification_off_are_a_fault` (crates/dashboard/src/auto_setup/runs.rs).

### A lock on one channel had no way out on the page

The setup stops for a locked channel and names the Lockdown page, but the page listed only locks of the server, and the server refused an unlock of one channel. The lock of a deleted channel could not be lifted at all: the unlock first read the channel to see if it was a thread, and stopped at the 404.

*Avoid:* when a text sends people to a page, that page has the button. Each row of `lock_snapshots` shows on the Lockdown page, with its own state (`left`) and its own end (`until`). A record about a thing in Discord ends when that thing is deleted, after the time that a restore needs to make it again.

*Check:* `the_page_shows_and_lifts_the_lock_of_one_channel`, `a_deleted_channel_takes_its_lock_with_it`.

### A red row that a server owner could not answer

The row "New members see no channels" says that nothing gives new members the main role. Another bot can give it at the join, which Brim cannot see, and the row had no Keep. So a server where all worked stayed red.

*Avoid:* a row about something that Brim cannot see for sure gets a Keep. It holds the text it was pressed on, a setup never stores it by itself, and it ends when the state it is about ends (`sections::end_keeps`).

*Check:* the test `closed_channels_with_verification_off_are_a_fault` (crates/dashboard/src/auto_setup/runs.rs).

### A security issue got a tick box on its line.

The lockdown check asked per @everyone line whether to fix it, and a later draft put an "Also fix this" switch there. Root cause: a fix that could break a layout was made safe by asking the user, not by teaching the check which allows Brim's layout needs. *Avoid (owner rule 2026-12-08):* a found security issue never gets a tick box, switch or other choice on its line. What Brim can fix safely, its Fix fixes; what it cannot tell (another role or member allowed in one channel) is only listed. A choice belongs on a settings page as a switch, and only where it fits. @everyone and the main role are treated the same: they are the members.

### The button that makes deleted log channels again was hidden

"Create a channel per log type" on the Logging page makes deleted log channels again. The page showed the button only when a log type had no saved id. When every type had one and a channel was deleted, the button was hidden.

*Avoid:* the check that shows a button asks the same question as the code behind it. When the code learns a new case, the check gets it too (`log_gone` in `log_setup_todo`, sections.rs).

*Check:* the test `the_log_channel_button_shows_for_a_deleted_channel` (sections.rs).

### The setup check said yes and the start said no, again and again

The check before a setup planned with the saved settings, the start with the choices of the page. A choice that stops the setup (a role Brim may not give, Website without captcha keys) passed the check, so the start showed the block, the block screen asked the check again after 4 seconds, and so on.

*Avoid:* `wizard/auto-setup/check` is a POST with the same body as the start, and the page builds that body in one place (`asked` in `ui/src/setup.rs`).

*Check:* the test `picked_settings_get_the_checks_of_a_save` (crates/dashboard/src/auto_setup/runs.rs), and "1-click" in `tests/e2e/setup.js` compares the two bodies.
