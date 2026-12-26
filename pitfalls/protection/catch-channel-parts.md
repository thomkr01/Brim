# The catch channel missed or left behind a kind of spam

When: You change the catch channel: what it allows, whom it hits, or what it deletes.
Do: Test text, pictures, forwards and pins, and a member who posts two messages. Its maker is `sections::make_catch` alone.
Why: Each part was built for a text message.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Auto Mod filters, Channel Setup and Auto Setup.

## Cases

### The catch channel missed picture spam, punished twice, counted pins and left spam behind.

The channel denied Attach Files, so a spam bot that posts only a picture could not write there and was never caught. Each message of a burst ran its own ban, DM and case. A pin notice is a system message by the pinner, so a moderator with a permit who pinned there was punished. A slash command used there was skipped as a bot post. Kick and timeout deleted only the message in the catch channel. Root cause: the trap was built for one text message by one member, not for what a spam bot really sends. *Avoid:* the catch channel allows files (`CATCH_DENY`, `make_catch`; Overview row `catch_files` lifts the old deny); `catch::WRITES` lists the message types that count as writing; `catch::writer` takes the member from `interaction_metadata`; `first_catch` holds a member for 30 s and later messages are only deleted; kick and timeout also delete what Auto Mod tracked for the member (`purge_seen`, Auto Mod on only); ban and softban purge 7 days (`Flags::full_purge`).

### Two golden channels, a warning that was not pinned, and a stray channel.

The wizard, the page and the Overview Fix each made the golden channel their own way, with no lock, so two quick presses made two channels. The warning was pinned only by one path. Keep-top moved the warning during a push or a restore. *Avoid:* `sections::make_catch` is the one maker, under `catch_lock`, and it refuses when Moderation is off. The bot pins the warning in `post_notice` and pins it again when it is not pinned. Keep-top pauses during a push, a backup load, a nuke revert and panic.
