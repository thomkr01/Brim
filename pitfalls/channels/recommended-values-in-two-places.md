# The recommended setup had different values in two places

When: You change a recommended value, a wizard step or a security Fix.
Do: Change `crates/dashboard/ui/src/profile.json` only. The wizard and the Fix read it.
Why: The wizard and the Fix each had a list.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup.

## Cases

### The recommended setup lived on a few switches only, and the Fix knew other values than the wizard.

The wizard preset two switches; every other protection value stayed at the bot's off default, and the Overview Fix "Turn on" set only `enabled`. *Avoid:* one file, `crates/dashboard/ui/src/profile.json`, feeds the wizard (values for settings with no saved value, one switch per protection) and the Overview row and Fix (`security_setup.rs`). The bot's own defaults stay as they are (a changed default would start acting on a live server). A new recommended value goes in that file (its section needs a switch in the wizard's Security step); the tests fail when it names no setting, is refused by the range check, or has no switch. The Fix writes only values that differ, needs each changed section's own write bar, and turns the module of a section on that it switches on. The row is not in Fix all. A value saved in an older unit (`min_age_days`) counts as saved (`current`).
