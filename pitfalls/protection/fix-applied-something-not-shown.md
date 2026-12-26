# A Fix or preview applied something that the page did not show

When: A Fix, Apply or Load button acts on a list that the page showed earlier.
Do: Send the ids or a digest of what was shown and refuse with 409 when it changed. Preview and action use one function. Do not write back a value that the check changed for its own reading.
Why: The action worked the list out again, or in another way.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Channel Setup and Auto Setup, panic mode and lockdown, restore and undo.

## Cases

### A Fix wrote back a masked allow.

The lock check reads a ticket or temporary voice member without the bits Brim's layout gives them, and the new member Fix wrote that masked allow to Discord, so the member lost access to their own channel. *Avoid:* a fix built from a value the check changed for its own reading puts the changed part back (`problems_of` keeps `kept`), and a test checks the written value, not only the line ids.

### Lockdown Apply Fix applied fixes the user never saw.

`fix` ran every automatic fix the check found at click time, so a role or channel change after the page loaded could add a role-permission change nobody reviewed. *Avoid:* the page sends the ids of the automatic fixes it showed (`shown`). `chosen` refuses with 409 when the check now finds a different set.

### The dashboard Load preview did not match the bot.

The dashboard built its own preview and left out the custom messages a load replaces and the former Staff overwrites a restore strips. *Avoid:* one `brim_core::backups::preview` for both. `Former` lives in core.

### The recommended setup Fix could apply lines the page never showed, or read an old Join Gate filter wrong.

Review found: the Fix worked out its list again at press time (another admin's save in between was undone); a sub-switch turned on a module the owner had turned off; a Join Gate filter saved as one text (the old shape, on with that action) read as off and lost its action; "Remove dangerous roles" came in without its list of who loses roles. *Avoid:* the row sends a digest of what it showed (`security_setup::digest`, `FixBody::shown`) and the Fix refuses when the list changed; only a section's own `enabled` brings its module on; `current` and `apply` read and keep the old filter text; Remove dangerous roles and Backups stay out of the list because they have their own rows. The wizard (`form.rs` `saved_another_way`) leaves a value alone when it is saved under an older shape or in a replaced field (`min_age_days`).
