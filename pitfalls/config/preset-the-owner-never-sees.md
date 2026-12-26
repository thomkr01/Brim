# A preset changed a setting with no word about it

When: You add a protection or a preset to the wizard or the recommended setup.
Do: Give it a row in `security_step::ROWS` and values in `profile.json`. Fill only values that are not saved yet. Keep it short.
Why: The preset list and the shown list were two lists.
Check: the unit test that fails for a value with no row, in the dashboard UI tests.
Seen: web app.

## Cases

### A wizard preset that is not on a card changes settings the owner never sees.

The first presets were two hidden switch names in `Card::preset`. *Avoid:* the wizard fills the values of `profile.json` for the section's paths that have no saved value, and a test fails for any value that is on no card (`wizard::tests::every_recommended_value_is_on_a_card`). A card that holds a number or a choice shows it with the schema's own field, so it saves with the same range check.

### A wizard with a card of options for every protection was too hard to read.

The owner wants it simple: one switch and one sentence per protection (`security_step.rs`), the values from `profile.json` filled without being shown, all tuning on the module pages. *Avoid:* a new protection gets a row in `security_step::ROWS` and values in `profile.json`; a test fails for a value in a section with no switch (Misc fills its own). Nothing is added as a card field or an action picker in the wizard.
