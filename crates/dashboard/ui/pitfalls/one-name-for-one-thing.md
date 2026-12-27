# One thing had two names, or one name meant two things

When: You write a label, a page name, or that a page or switch is off.
Do: Use the word that the other pages use. One section has one page. Say a thing about a whole page once, at its top. The effect of a switch is written once in `modules.rs::off_effect`.
Why: The text was written for one page.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: moderation, web app.

## Cases

### A refused save of the Golden channel was named "Catch"

The setup looked the step name up in `ROWS` only, and the Golden channel is added by `protections()`. *Avoid:* every name lookup of a setup step goes through `step_name`. Test: `the_golden_channel_keeps_its_name_when_refused`.

### An off switch said one thing, the page another.

The module page said "Nothing below runs", the pages of an off module still showed their parts as on, the Overview switches turned a protection off with no question, and a reaction-role menu of an off module answered "This menu is out of date". Root cause: each place wrote its own off text, and some had none. *Avoid:* what a switch stops is written once, in `modules.rs::off_effect`. The confirm question of every switch (menu, module page, Overview), the module page line and the off banner (`OffBanner` in `page_top`) all read it. A new switch adds its line there, and a reply to a member names the real reason, never a general fault.

### Each card said that the page is off, in the words of the code

While Join Gate was off, each of its cards had a red ring and "Your whole joingate is disabled, the settings of this card have no effect". The text came from the card, so it stood there once per card, with the key of the section as its name. The top of the page said nothing.
*Avoid:* say a thing about a whole page once, at its top (`OffBanner` in `modules.rs`), with the name that the menu has. Say "nothing here runs" only where that is so: Voice Raid goes on while Join Raid is off.
*Check:* the unit test `the_off_line_says_what_stops`, and the part "Pages that are off" of `tests/e2e/dashboard.js`.

### One settings section shown as two sidebar pages.

Panic Mode was one `panic` section, shown under Auto Mod and under Anti Nuke with two titles and two Start buttons. A save on one page changed the other, and owners did not see that. *Avoid:* one section has one sidebar page. Use `pg(...)` and a `part` to split the cards of one section over pages only when each card belongs to that page alone (the `misc` cards on Bot settings and Moderation > Settings, listed once in `schema.rs::MOD_SETTINGS`). A field that two pages need lives on one page and the other page links to it.

### One word named three different things.

"Cases" was the moderation cases, the list of tickets and the anti-nuke incidents, so the menu, search and replies could not tell them apart. *Avoid:* one name per kind of thing in every text: "Cases" only for moderation cases with a case number, "All tickets" for the ticket list, "nuke incident" for what anti-nuke opens. A new page or text that names a thing uses the name its kind already has. Check: a search of the texts for the word before a new label goes in.

### The case types and states had different names in each place.

The dashboard filter listed 14 case types, the `cases` command took 7 with its own short codes, and the help named other codes. A case was "open" in the dashboard, "active again" in the bot and "switched off" in the help. Root cause: each list was typed by hand where it was used. *Avoid:* the case types are `brim_core::cases::KINDS`; the command, its slash choices and its error read it, and the dashboard copy (`ui/src/records.rs` `CASE_KINDS`) is checked against it by a dashboard test. A case is "Active" or "Closed" in every text.
