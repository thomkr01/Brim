# Work that a save, an event or a start should begin was lost

When: A notice, an event or a start begins work, and the bot can be down.
Do: Note the last version or mark whose work ran, and do the rest at every start and every new connection (`missed_saves`, `gap::Watch`). A message that must arrive is a job.
Why: The notice goes only to a bot that listens.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod filters, Discord calls, jobs.

## Cases

### A new gateway session is like a restart

The checks of joins that Brim missed ran once per process. When Discord does not resume a session, it sends nothing of the gap again, so the joins of that time were never checked while the process ran on.
*Avoid:* work that catches up after a restart runs for a new session too. `gap::Watch` reads each shard's events and names the start of the gap; a resume brings its events again and needs only the time.
*Check:* `a_new_session_names_the_gap`, `a_new_session_looks_at_the_joins_of_the_gap`.

### A switch turned on did not catch up what happened while it was off

The reaction role catch-up ran only at a start and after an attack pause. Reactions made while Reaction roles was off were acted on only after the next restart. *Avoid:* a save that turns a part on queues its catch-up (`reaction_roles::on_saved`, run by `app::on_saved` and `missed_saves`). *Check:* `turning_reaction_roles_on_queues_the_catch_up`.

### A word list saved while Brim was down did not reach Discord

The keyword rule in Discord was synced only when Brim heard the notice of a save. A notice sent while Brim is down, or while its database connection is lost, is never repeated. The rule kept the old words until the next save.

*Avoid:* work that a save notice starts also runs when the listener starts or connects again (`App::catch_up_configs`). It is spread over servers, and it writes to Discord only what differs.

*Check:* the test `a_start_syncs_the_keyword_rule_only_when_it_differs` in `crates/bot/src/automod_tests.rs`.

### The setup message was lost when Discord failed

The bot marked the server as greeted and then sent the owner the message with the setup button. A Discord error or a restart between the two lost the message for good, because the mark said it was sent.

*Avoid:* a message that must arrive is a job. The mark and the job are written in one transaction (`welcome::greet`), and the queue tries again until Discord took it (`greet_job`).

*Check:* the tests of `welcome.rs`.

### The work after a save was lost when the bot was down

The bot does its part of a save (the verification panel, the first grant, the Raider List scan) when it hears the save from the database. A save made while the bot restarted, or while its database connection was cut, was never heard, and a part that failed was not tried again. Setup saves at its end, so a restart in that minute left verification on with no panel.
*Avoid:* `config_handled` keeps the last version whose work ran. After each start and each new connection `missed_saves` does the rest, version by version. A part that fails becomes the job `config_follow`.
*Check:* `a_save_made_while_the_bot_was_down_is_caught_up` and `work_of_a_save_that_failed_is_tried_again`.
