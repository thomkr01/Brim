# A page showed a state before it knew it

When: A page draws before all its answers are there.
Do: Show `Working` while the value is `Null`, and an error when the first answer fails. Hold the page closed in `pageload.rs` until every request has answered. "Not found" and "none" need an answer first.
Why: Empty and unknown looked the same.
Check: the jump detector in `tests/e2e/dashboard.js` for pages that move. `tools/ui-answers.mjs` fails on a read whose error nobody shows.
Seen: web app.

## Cases

### A failed read of the names said "a deleted channel"

Automation, the Sent log, Permits and other pages dropped the error of a read. The page then showed an empty list or called each channel deleted.
*Avoid:* write the error to the page message. Keep names in an `Option`, so that "not known" is not "gone". A read clears only an old error (`clear_error`), never the "Saved" of the press before it.
*Check:* `tools/ui-answers.mjs`.

### A form drawn before `/discord` answered showed every set channel and role as "none"

(reads as "not set"). *Avoid:* load the name list before the fields; a set id missing from the list shows "not found (deleted, or not loaded)", never "none"; a failed name list shows an error.

### A page drew its "not available" state before the first answer (Update, Commands)

The Update page started with `data = Null` and drew at once "Running: unknown", "Could not reach GitHub right now." and "The updater is not running" until `/api/update` answered. Commands did the same ("The bot has not published its commands yet"). Every field of a `Null` value reads as missing, and a missing field was taken as "no".

*Avoid:* a page that loads one `Value` shows `<Working />` while it is `Null` and draws no empty, "unknown" or "not running" state until the first answer is in. A first answer that fails shows an error line, not the loading sign for ever.

### A page loaded right after another showed nothing (request limit)

The per-session limit allowed 20 requests at once, and the Tickets tab alone sends about 12 on load, so a quick switch to the next page got 429 on `/config` and `/schema` and showed an empty page.
*Avoid:* `auth::BURST` (40) must hold two page loads in a row. A page that adds many requests on load needs a check against it; the steady rate (20 a second) stays the guard.

### A switched-off state stood for a failed read

The panic, lockdown and rescue key cards began with an empty value, so a failed read said "Panic mode is off", "Already unlocked" and "No rescue key yet", and offered the button that goes with it. *Avoid:* the state is an `Option`, `None` until the first good read. While it is `None` the page shows the error, says nothing of the state and offers no action on it. Test: none, it needs a browser.

### Cards moved to other columns when a preview loaded

On Tickets settings the cards showed at once, then the Messages and Panels previews loaded about 0.4 s later. Those cards grew (Panels from 620 to 1044 px), and `Cards` placed the grid again, so five cards moved to other columns while the person looked at the page. *Avoid:* a grid that places its parts by their heights waits until its parts have their final heights. `Cards` keeps the grid hidden until no card shows `Working` (the shared loading sign), at most 2 s, and a wait longer than a moment shows the loading sign in its place. So a card that loads content shows `Working` while it waits, never a loading sign of its own. *Check:* the `cards load` part of `tests/e2e/dashboard.js` keeps the column of each card when the grid first shows on Tickets settings and fails if a card is in another column when the page is still.

### Mention text from the server

(`<#id>`, `<@&id>`) shows names from `/discord`, never raw ids (Lockdown check). Load the names before the list.

### Pages jumped when they opened

48 of 56 pages moved after they showed. The fonts came after the first draw, so every line of text changed its width. A page showed before its settings and list limits were loaded, then lines that depend on them came in. Parts that load on their own (a settings form, Layout Guard, the Edit in Discord card, the Discord AutoMod list, a setup button that shows only when the setup is not done, the score ring and its "Run the Setup wizard first" note) came after the page showed and moved everything below them down. A member name that came after its list moved the text after it and the columns of a table. A card that grew after the grid was shown made `Cards` place the grid again. *Avoid:* `index.html` preloads the fonts. The page gate (`page_access` in `main.rs`) shows the loading page until access, settings and list limits are loaded; a failed load ends the wait too. A part that loads on its own shows `Working` with the class `wait-below` while it waits, and everything after it waits hidden (`style.css`); a failed load ends that wait too, never only the success. A part whose size is known before it loads keeps that size (`ring-wait`). A list waits the same way for its member names (`.skel.who`), and a table waits whole. `Cards` places the grid again only when its width changes. *Check:* the `Page open` part of `tests/e2e/dashboard.js` opens every page, one after the other and six of them fresh, with the jump detector on. `tests/e2e/run.sh` builds the web app again when `style.css` or a design style sheet is newer than the build, so a local sweep never tests old styles.

### The landing page showed for a moment after every login

`App` drew the landing page as the fallback while `me` was empty, and `me` stays empty until `/api/me` answers. After the login callback sent the browser to `/`, the landing page showed first, then the server list.

*Avoid:* until `/api/me` has answered, `App` shows only the loading sign (`checked`). Set `me` before `checked`, or the landing page shows between the two sets. Any new "logged in or not" view waits for that answer too.

### The parts of a page came one by one while it opened

Each part of a page waited for its own answer. A list, a preview or a card showed as soon as its answer was there, so a page filled up at random times. A part with no loading sign of its own (the AI reads on History) even said "none" until its answer came.

*Avoid:* a page that opens waits as a whole, in the one part `pageload.rs`: it stays hidden behind its outlines until every request it sent through `common::api` has its answer and no loading sign is left. A page adds nothing for this. Three rules keep it true:
- A request of the page goes through `api` or `api_file`. `api_quiet` is only for what is not part of the page (the menu, the bell).
- A request that waits for the person to stop typing uses `pageload::after_change`. A timer of its own (400 ms) sent the first request after the page showed.
- Only `pageload::begin` hides a page, and only the router calls it. A poll, a filter or a save never does. The Refresh button uses `begin_again`, which keeps the page in view (`refresh-replay.md`). The wait ends after 5 s, so a slow part does not hold the page.
- All parts move in with one fade, through `motion::enter`. A wrapper with `display:contents` (`Grow`, `Fade`) has no box, so an opacity on it does nothing and its text stood at full strength while the rest faded in. `enter` moves the parts of such a wrapper. What stays in view while the page opens (the head, a banner, the tab row) moves in as one too.

*Check:* `tests/e2e/pageload.js` opens pages with answers of uneven length and fails on a part that shows early or fades in apart from the others, a request or a loading sign after the page showed, a page held by a slow or failed part, and outlines that come back on a poll. The UI test `a_page_waits_for_every_request` fails on a request sent another way.
