# Close setup left changes behind with no question

The setup keeps its choices as a draft in the browser and applies them on the next visit. It did not use the leave guard. A person turned a protection off, closed the setup and saw no question, and the next visit showed the card as off. The protection was still on.

*Avoid:* a page that holds a choice before it is saved registers with `guard::guard`. A draft that stays in the browser says on the screen that it is not saved. A save on the way out sends only what the person changed, never the values the page filled in.

*Check:* `tests/e2e/setup.js`, parts "leaving with a change" and "leaving a new server with no change", and the UI test `a_leave_names_and_saves_only_what_the_person_changed`.
