# The work after a save was lost when the bot was down

The bot does its part of a save (the verification panel, the first grant, the Raider List scan) when it hears the save from the database. A save made while the bot restarted, or while its database connection was cut, was never heard, and a part that failed was not tried again. Setup saves at its end, so a restart in that minute left verification on with no panel.
*Avoid:* `config_handled` keeps the last version whose work ran. After each start and each new connection `missed_saves` does the rest, version by version. A part that fails becomes the job `config_follow`.
*Check:* `a_save_made_while_the_bot_was_down_is_caught_up` and `work_of_a_save_that_failed_is_tried_again`.
