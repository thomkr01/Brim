# A kept setup draft or a run that ended saved settings nobody had chosen

The setup wizard keeps its choices in the browser and saves them when Auto Setup ends. Four faults of that way were found before release:
- The draft held every recommended value, so a later visit turned a protection on again that was turned off on its own page.
- Any browser that watched a run saved its own draft when the run ended.
- Verification is saved before the run. An undo that wrote `enabled: false` turned "never chosen" into "chosen off", and a refused earlier save left it on with no channel.
- A part the user's level may not change was still in the draft, and the result listed it as on.

*Avoid:* keep only what differs from the recommended draft, each with the saved value it was chosen over, and drop it when that value has changed. Only the browser that started the run saves when it ends. An early save is undone to the exact value from before, on every way that starts no run or does not finish it. A draft holds only parts the level may change, and the result counts what is stored.

*Check:* the UI tests `the_recommended_draft_keeps_saved_choices` and `the_recommended_draft_leaves_locked_parts` (setup.rs); the browser sweep part "Setup wizard" reloads a step and the Auto Setup part of deep.js runs 1-click setup to its result.
