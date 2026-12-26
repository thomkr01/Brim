# A setup page said something that was not so

When: A setup card, result or note says that a part is on, protects or is done.
Do: Take it from the saved values and the bot's own rule (`security_step::is_on`). The good headline needs the server's answer with nothing left. Show a reason whole. Name what starts with a module.
Why: The sentence was fixed text.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A card in the setup could start parts that nobody saw

A click on a part of a module that is off turns the module on. Every other part of that module that was saved as on starts too. Most parts have a card that shows it at once. Forms, Giveaways and Reaction Roles have none, so they started unseen.

*Avoid:* a change that turns a module on names what starts with it. A new part of a module gets a card in the setup or a word in `also_starts` (setup.rs).

*Check:* the UI test `nothing_starts_unseen_with_a_module` (setup.rs).

### A finished setup said "is protected" while a part only logged

The setup turns a part on only when it has no saved value. A part saved in test mode (the action Log of the Golden channel or Join Raid) kept it through a finished setup run.

*Avoid:* the draft that starts the run takes every part that ends up on out of test mode (`end_test_mode`, setup.rs). A new test mode gets a line there.

*Check:* the UI tests `a_finished_setup_ends_*_test_mode` (setup.rs).

### A setup card said more than the part does

The sentence of a card was fixed text, so a Raider List that only tells staff was shown as "Bans known raiders". Backups with automatic backups off were shown as "Saves your server every 3 hours".

*Avoid:* a sentence that names what Brim does comes from the saved value (`what`, security_step.rs). Every choice of that setting has its own sentence. Look at the other switches of the part too: with its lock off, Panic mode locks nothing, and with its flags off a join raid acts on nobody.

*Check:* the UI tests `the_texts_say_the_saved_values` and `the_texts_leave_out_what_is_switched_off` (security_step.rs).

### A setup card showed a part as on that did not run

The setup wizard read only the switch of a part. A part of a module that was off showed as on, and the result counted it, while the Overview said it was off. The Panic mode card read only the account count. Turned off there, Panic mode could still start on heat.

*Avoid:* a page that says "on" uses the bot's rule: the switch or triggers of the part, and its module (`security_step::is_on`, the same as `part_on` in `crates/core/src/sections.rs`).

*Check:* the UI tests `a_part_of_an_off_module_is_off` and `panic_off_stops_both_triggers` (security_step.rs) and `the_recommended_draft_leaves_an_off_module` (setup.rs).

### The Join Raid card turned off half of the part

Join Raid has two switches: accounts made close together, and voice raids. The card moved only the first one, so with the card off Brim still acted on voice raids. Its sentence and that of Panic mode did not say what the code does either.

*Avoid:* a card moves every switch of its part (`switches` in security_step.rs), and its sentence comes from the values the bot reads.

*Check:* the tests `join_raid_off_stops_voice_raids_too` and `the_texts_say_the_saved_values`.

### The setup page cut the reason off

The page showed the first sentence of the server's reason and dropped the rest, and the result of a run that ended early did not show its reason at all.

*Avoid:* the server sends a sentence that fits the place where it stands, and the page shows it whole. Never cut a text at its first full stop.

*Check:* the UI test `a_wait_is_said_in_plain_words` (setup.rs) and "a server with members" in `tests/e2e/setup.js`.

### The setup said "is protected" after steps that failed

The headline came from the switches in the settings, not from what worked, and the notes under it held the raw answer of Discord.

*Avoid:* a result has one source, the answer of the server: `on` for what works and `left` for what does not. The good headline shows only when `left` is empty (`headline`, setup.rs). Each thing left is a plain sentence with one button; an end that names nothing still gets one (`left_of`).

*Check:* the UI test `the_headline_never_claims_more_than_the_run_did`, and the part "something left" of `tests/e2e/setup.js`, which also looks for raw answers.
