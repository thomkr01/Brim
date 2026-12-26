# A setup page used an old draft, list or answer

When: You change what the setup page keeps, sends or shows while a run goes.
Do: The state on the server decides the screen. An answer belongs to its person and run. Keep only what differs from the recommended values, with the saved value it replaced. Send all in one request.
Why: The browser's memory was older than the server.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### "Try again" skipped the questions after the setup of another person

The page took a result as proof that its questions were answered. The result can be of a setup that another person started. Then "Try again" started at once. Members lost roles and permissions, and the person saw no list of it.

*Avoid:* an answer belongs to the person who gave it and to the run it was given for. The start and the state both name the run (`began`), and the browser keeps the name of the run whose questions were answered there (`answered` in setup.rs). For every other run the questions come again.

*Check:* the part "a run of another person" of `tests/e2e/setup.js`.

### A kept setup draft or a run that ended saved settings nobody had chosen

The setup wizard keeps its choices in the browser and saves them when Auto Setup ends. Four faults of that way were found before release:
- The draft held every recommended value, so a later visit turned a protection on again that was turned off on its own page.
- Any browser that watched a run saved its own draft when the run ended.
- Verification is saved before the run. An undo that wrote `enabled: false` turned "never chosen" into "chosen off", and a refused earlier save left it on with no channel.
- A part the user's level may not change was still in the draft, and the result listed it as on.

*Avoid:* keep only what differs from the recommended draft, each with the saved value it was chosen over, and drop it when that value has changed. No page saves around a run: the start sends the whole draft and the server saves it once (setup-saves-in-page.md). A draft holds only parts the level may change, and the result counts what is stored.

*Check:* the UI tests `the_recommended_draft_keeps_saved_choices`, `a_kept_choice_counts_only_where_nothing_changed_since` and `the_recommended_draft_leaves_locked_parts` (setup.rs); the browser sweep part "Setup wizard" reloads a step and the Auto Setup part of deep.js runs 1-click setup to its result.

### A setup ended and the page went back to its start

A draft from an older version of the page must not show the end of the old run as a result. The rule looked only at the draft, so a run that the same page had just started also ended with no result, and the person saw the first screen again.

*Avoid:* an old draft says something about the past only. A run that the page saw go on is its own (`mine_to_show` in setup.rs).

*Check:* `tests/e2e/setup.js`, part "chosen in the steps".

### A setup was half saved when its page closed

The page saved three sections before the run, all others after it, and then sent three more requests. A page that was closed during the run saved nothing more. A second person saw a run that ended with settings missing. Verification was on before its channel was there.

*Avoid:* one press is one request that holds all of it. Work that must end is done on the server; the page only shows the state that the server gives.

*Check:* `tests/e2e/setup.js` fails when a page sends any save beside the start ("1-click"), and opens the page again after the end of a run that it did not see ("a wait and a second person").

### A value that the page forced stayed after its reason was gone

Website verification has no Action, so the setup page sets the Action to Nothing. It kept the Action from before only in memory. After a reload another way to verify kept the Action Nothing, so members who did not verify were not removed.

*Avoid:* a value that the page changes by itself is kept with the draft, together with the value it took away (`web_action` in setup.rs, `action` in the kept draft).

*Check:* the UI test `the_action_comes_back_after_website` and the part "Website" of `tests/e2e/setup.js`.

### The Overview warned about a value that was picked in the setup

"Advanced" in the setup wizard lets a person pick another value than the recommended one. The Overview compared the saved values with the recommended ones and knew nothing of the pick, so it warned right after the setup.

*Avoid:* a pick in the wizard is a choice. The start of the run sends the picked values (`chosen`, setup.rs), and the server stores the same Keep as the button on the Overview. A protection that is turned off is no pick: the Overview still warns.

*Check:* the UI test `a_picked_value_is_a_choice_and_a_switch_is_not` (setup.rs) and the test `a_value_picked_in_the_setup_is_kept_on_the_overview` (auto_setup/runs.rs).

### The setup asked with a list from before

The question before the start lists what members lose and which of Discord's own settings change. When the check failed, the page kept the list of the check before it. It read Discord's settings once, when the page opened, and the names of roles and channels too. So a person agreed to a list that was not true any more, and a role that the setup had just made showed as "not found".

*Avoid:* one answer gives all that a question says, and it is read for that question. No answer, no question. After work that makes roles or channels, read their names again.

*Check:* the parts "an old list" and "names of a run" of `tests/e2e/setup.js`.

### The setup page showed its first screen while a setup ran

A person who opened the setup page in a second browser during a run saw the first screen for a second. Then the page changed to the run.

The answer with the run came first and opened the run screen. The answer with the settings came after it. It found no run started in this browser, so it went back to the first screen until the next poll.

*Avoid:* the state on the server decides which screen shows. What this browser remembers only fills in the choices.

*Check:* "the run of the setup" in `tests/e2e/replay.js` opens the page during a run and fails when the screen changes.
