# What test mode only logged held back a real punishment

Auto Mod remembers which message it acted on, how hot a member is and how many pings they sent. Test mode used the same memory. After test mode was turned off, an edit of a message it had logged was deleted with no punishment, and pings from the test counted toward a real one.

A rare case stays: a harsher Join Gate retry can replace a pending raid retry before test mode goes on. Test mode then drops it, and the raid retry with it.

*Avoid:* a mode that does nothing keeps its claims apart (`ACTED` has a test mode part in its key), and the counts start fresh when it ends (`note_test_mode`). A new count in Auto Mod goes in `note_test_mode` too.

*Check:* the test `the_end_of_test_mode_starts_fresh` in `crates/bot/src/automod_tests.rs`.
