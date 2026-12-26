# A new item or page lacked its text, place or entry

When: You add a page, a log type, a tab, or the first item of a list.
Do: Give it its NAV group, sidebar key, search entry, category and default message. A default is text that members can read.
Why: The list that needed the entry stood in another file.
Check: the unit tests of `main.rs` for tabs in the search; none for the others.
Seen: web app.

## Cases

### "Add panel" on an empty ticket panel list made a bare panel message

With no panel saved, "Add panel" under "More buttons and forms" pushed one "New panel" button with empty message text, so #open-a-ticket showed only the title and that button. Only "Edit the ticket button" filled the default text.

*Avoid:* every control that makes the first item of something the bot posts brings the defaults that go with it, as the main start button does (`form.rs` panels: `start` and `add`).

### A log type or event needs its category on the Customize list

The Logging "Customize" lists (Brim log types and Discord events) are folded categories built from each option's `group` (`kind_group`, `event_group` in `schema.rs`). An option without a group lands in a nameless category.

*Avoid:* a new log type goes into `LOG_KINDS` and gets a category in `kind_group`; a new `LogEvent` gets one in `event_group` (the same function feeds the per-event cards).

### A page behind a tab was not in the search

The header search took its pages from the menu list only. Raid Log, Join Gate Log and other pages behind a tab are not in that list, so the search did not find them by name. A page that moves from the menu to a tab goes away from the search in the same way.
*Avoid:* put each row of route tabs in `TAB_ROWS` (`main.rs`). The search and the tab row both read it.
*Check:* the unit test `every_tab_page_is_found_from_the_menu_and_the_search`.

### An extra panel went live as a "New panel" button

(tickets). "Add panel" gave every panel after the first the placeholder label "New panel", no emoji; members saw it in #open-a-ticket. *Avoid:* a default that the bot posts is text members can read as is ("Open a ticket"), never a placeholder. New panels carry no category, so their tickets go to the ticket category. Migration 4057 gives a saved panel with the placeholder ("New panel", no emoji) the default button and drops its category; the bot posts the panel message again at start.

### Tab pages had no selected sidebar link

Raid Log, Join Gate Log, Raider Matches and similar tab pages have their own page key, and the sidebar compared keys with a list of special cases (appeals, reports, lockdown), so no sidebar link was selected on them.

*Avoid:* `nav_key` (main.rs) maps a tab page to its sidebar page, and the sidebar and the header breadcrumb both use it. A new tab page adds its key there.

### The sidebar lists modules, not pages

The sidebar has a few general links and one line per module; a module's parts are rows on its module page (`#/<server>/module/<slug>`), or tabs when the module is one page (`ONE_PAGE`). A page not in a NAV group has no row, and the e2e sweeps (`dashboard.js`, `deep.js`) find pages through the sidebar and module rows, so it would never be tested.

*Avoid:* a new page goes into a NAV group in `main.rs` (the header search, breadcrumb and module page read it) and gets a one-line `blurb` in `modules.rs`. A part with an on/off switch is added to `modules::flag`, so its row has the switch and its page the "is off" line. Old links `#/<server>/<page>` keep working; never remove a route.
