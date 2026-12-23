# The Join Raid card turned off half of the part

Join Raid has two switches: accounts made close together, and voice raids. The card moved only the first one, so with the card off Brim still acted on voice raids. Its sentence and that of Panic mode did not say what the code does either.

*Avoid:* a card moves every switch of its part (`switches` in security_step.rs), and its sentence comes from the values the bot reads.

*Check:* the tests `join_raid_off_stops_voice_raids_too` and `the_texts_say_the_saved_values`.
