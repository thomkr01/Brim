# The setup wizard lost the read-only note

The setup wizard draws its own headings, so the page header part returned nothing for it. The note "You can view this page." is made in that same part, so a Viewer saw greyed cards with no reason.
*Avoid:* the read-only note comes from one function (`read_note` in `main.rs`) that every page uses, also a page that draws its own headings.
*Check:* the `pages` part of `tests/e2e/deep.js` for the Viewer levels.
