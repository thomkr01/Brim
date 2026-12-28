# A page offered a change that the person may not save

When: A setup or page shows controls to people with different levels.
Do: Ask the server's rules first (`Access::weaker`, `open_to`, `lacks`), for each control of the draft. The read-only note is `read_note`.
Why: The page was tried as Owner.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### Advanced in the setup offered values the person may not change

The cards of the setup were locked by access level, but the fields under Advanced were not. A Trusted Admin could change a value of the Owner there, and the server then refused the save. An editor could name log channels that only a run makes, and nothing happened with them.

*Avoid:* every control of a draft follows the same bar as its save (`open_to` for fields, `locked` for cards, setup.rs). A kept draft drops the choices that the person may not make any more (`with_choices`).

*Check:* the part "Advanced for a Trusted Admin" of `tests/e2e/setup.js`, and the UI test `a_kept_choice_counts_only_where_nothing_changed_since`.

### Apply on a backup preview was on below Owner

"Create backup" and "Delete" were off below Owner, but the preview's "Apply", which the server refuses there, was not. *Avoid:* each button of one page asks the level its own route needs, also a button that shows only after another press. Test: none, it needs a browser.

### Editors and Viewers got the Staff role card

The card asks a route for Trusted Admins, so each visit showed an error and a loading sign that stayed. *Avoid:* draw a card only for the level that its first read needs. Test: none, it needs a browser.

### The setup offered what the person could not save

Below Trusted Admin a person may turn most protections on, but may not turn them off or change their values. The setup sent the recommended values along, so the server refused each whole part, and the browser test had made-up answers that hid it. Extra Owners were sent to a rescue key that only the owner account can make, and a Trusted Admin read "is protected" while the parts of the Owner were off.

*Avoid:* the page asks the same rules as the server before it offers something: `lacks`, `Access::weaker` and `Access::of`. `may_send` leaves out what the server refuses. What is on after a save is the server's answer (`wizard/on`), and a part that is on but not in that answer is named as something left (`not_working`). A browser test plays the run, never the answer to a save.

*Check:* the tests `only_switches_that_go_on_are_sent_for_a_part_that_can_only_go_on` and `a_part_waits_for_the_level_that_can_turn_it_on`, and `tests/e2e/setup.js`, parts "below Trusted Admin" and "an Extra Owner".

### The setup wizard lost the read-only note

The setup wizard draws its own headings, so the page header part returned nothing for it. The note "You can view this page." is made in that same part, so a Viewer saw greyed cards with no reason.
*Avoid:* the read-only note comes from one function (`read_note` in `main.rs`) that every page uses, also a page that draws its own headings.
*Check:* the `pages` part of `tests/e2e/deep.js` for the Viewer levels.
