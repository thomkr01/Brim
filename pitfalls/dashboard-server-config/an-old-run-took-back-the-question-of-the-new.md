# A setup that lost its place took back the question of the next one

A setup that goes on after a break gets the row of the old run. When the old run still lived, it saw that a second later and cleaned up: it took back the question for the Verify button, which was the question of the new run by then. The bot posted no button and Verification stayed off.

*Avoid:* a run that lost its row (`LOST`) writes nothing more, also no cleanup. The stand-in bot of the tests does as the bot: it takes a job before it does the work, and it does not touch its note when nobody asks.

*Check:* the test `verification_waits_for_its_button`, and `a_run_cut_at_any_call_goes_on_and_makes_nothing_twice` beside busy loops.
