# A one-click action left the page on old settings

When: A button changes settings on the server outside the normal save.
Do: Send it through `common::post_fresh`, which reads the settings again.
Why: The menu and the notes keep their own copy.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A one-click setup left the menu and the off note on the old state.

The ticket setup saved the config on the server and reloaded only its own form; the menu switch and the "Tickets is off" note read the one config signal (`modules::Cfg`), which a save from the page updates but a server-side change did not. *Avoid:* every one-click setup goes through `common::post_fresh`, which reads the config again into that signal (`Cfg::reload`) after a change. A new server-side change of the config from the dashboard uses `post_fresh` or calls `Cfg::reload`.

### A page stayed on "off" after its module was turned on beside it

The banner and the menu switch update `modules::Cfg`. A page with its own read (Giveaways, the form editor, the channel names of a settings form, the Tickets setup button) did not read again, so it kept "off" and showed the new channels as not found.
*Avoid:* a page that reads a state the config decides passes its read to `modules::on_new_config`. The read keeps what a person typed.

### A second switch with its own save missed a rule of the shared one

The Overview system switches save their section themselves. For a part kept on in an off module they sent `enabled: true` again, and the server turns a module on only when a part goes from off to on. The page said "turned on" and the knob jumped back. The menu switch handled it. *Avoid:* a switch with its own save asks the same helper as the shared one (`modules::kept_on`, `modules::may_flip`). Test: `a_part_kept_on_in_an_off_module_names_its_module`.

### An open rule editor undid the switch of its row

The Discord AutoMod editor kept the rule as it opened it, so Save turned a deactivated rule on again. *Avoid:* an open editor takes over what a button beside it saved. Test: `lockdown::tests::an_open_editor_keeps_the_switch_and_the_name_of_its_row`.

### Delete all data left the deleted settings on the page

The delete starts the settings versions again, so the page and the menu, which take only a newer version, kept the old values.
*Avoid:* load the app again after an action that resets the versions.

### Fix on the Overview left the menu switch on the old state

The Overview read the config after a Fix into a signal of its own. *Avoid:* a page that reads the whole config gives it to `modules::Cfg::take`. Test: `only_a_newer_config_is_taken_in`.

### The single-channel lock picker kept the state from page load

The Lockdown page read the locks again after a press, but the channel list only once. A channel unlocked after the page opened was missing from the picker until a reload. *Avoid:* a list that depends on what a button changes is read in the same `load` as the state.
