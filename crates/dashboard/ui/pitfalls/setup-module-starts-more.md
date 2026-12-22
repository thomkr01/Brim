# A card in the setup could start parts that nobody saw

A click on a part of a module that is off turns the module on. Every other part of that module that was saved as on starts too. Most parts have a card that shows it at once. Forms, Giveaways and Reaction Roles have none, so they started unseen.

*Avoid:* a change that turns a module on names what starts with it. A new part of a module gets a card in the setup or a word in `also_starts` (setup.rs).

*Check:* the UI test `nothing_starts_unseen_with_a_module` (setup.rs).
