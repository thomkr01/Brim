# The parts of a page came one by one while it opened

Each part of a page waited for its own answer. A list, a preview or a card showed as soon as its answer was there, so a page filled up at random times. A part with no loading sign of its own (the AI reads on History) even said "none" until its answer came.

*Avoid:* a page that opens waits as a whole, in the one part `pageload.rs`: it stays hidden behind its outlines until every request it sent through `common::api` has its answer and no loading sign is left. A page adds nothing for this. Three rules keep it true:
- A request of the page goes through `api` or `api_file`. `api_quiet` is only for what is not part of the page (the menu, the bell).
- A request that waits for the person to stop typing uses `pageload::after_change`. A timer of its own (400 ms) sent the first request after the page showed.
- Only `pageload::begin` hides a page, and only the router calls it. A poll, a filter or a save never does. The Refresh button uses `begin_again`, which keeps the page in view (`refresh-replay.md`). The wait ends after 5 s, so a slow part does not hold the page.
- All parts move in with one fade, through `motion::enter`. A wrapper with `display:contents` (`Grow`, `Fade`) has no box, so an opacity on it does nothing and its text stood at full strength while the rest faded in. `enter` moves the parts of such a wrapper. What stays in view while the page opens (the head, a banner, the tab row) moves in as one too.

*Check:* `tests/e2e/pageload.js` opens pages with answers of uneven length and fails on a part that shows early or fades in apart from the others, a request or a loading sign after the page showed, a page held by a slow or failed part, and outlines that come back on a poll. The UI test `a_page_waits_for_every_request` fails on a request sent another way.
