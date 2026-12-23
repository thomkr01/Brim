# A setup card said more than the part does

The sentence of a card was fixed text, so a Raider List that only tells staff was shown as "Bans known raiders". Backups with automatic backups off were shown as "Saves your server every 3 hours".

*Avoid:* a sentence that names what Brim does comes from the saved value (`what`, security_step.rs). Every choice of that setting has its own sentence. Look at the other switches of the part too: with its lock off, Panic mode locks nothing, and with its flags off a join raid acts on nobody.

*Check:* the UI tests `the_texts_say_the_saved_values` and `the_texts_leave_out_what_is_switched_off` (security_step.rs).
