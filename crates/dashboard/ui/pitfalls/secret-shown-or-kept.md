# A secret or personal data stayed where others can see it

When: You show a key or QR code, or store something in the browser.
Do: Blur it until asked. What is shown once stays until the person leaves it. Browser entries that name a server go in `PERSONAL`, so a logout deletes them.
Why: The normal page rules were used for it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### The browser kept data about a server after a logout

The dashboard kept the server opened last and the draft of an unfinished setup in the browser. The draft holds the answers and a role name. A logout ended the login only, so the next person at that browser could read both.

The page that opened again after the logout could also store the server ID a second time: its address still named the server, and the entry was written before the app knew that nobody was logged in.

*Avoid:* an entry in the browser that names a server, or holds what a person typed, gets its name in `PERSONAL` (`common.rs`). `signed_out` drops all of those at a logout. A choice of looks (motion, colours) stays. Write such an entry only when `me` holds a person.

*Check:* `tests/e2e/pageload.js` logs out and fails on an entry with a server ID that is still there.

### The rescue key QR code was never blurred

The page gave the QR `class:blur`, but the CSS was `pre.blur`, so only the key text blurred. The key and QR shared one Show button, and a new key kept the earlier Show state.
*Avoid:* a secret QR gets its own `.qr.blur` rule (strong enough that it cannot be scanned) and its own Show button. When a class is added to a new element, check the CSS selector is not bound to one tag. Reset every reveal when a new secret is made.

### The rescue key went away while it was shown

The setup page follows the run of the server on every screen. When someone else started a setup, the page left the rescue key's screen, and the key is shown only once. A reload went to the first screen.

*Avoid:* what is shown once stays until the person leaves it. The effect that follows the run does nothing on that screen, and the browser keeps the screen until the person goes on.

*Check:* `tests/e2e/setup.js`, part "1-click".
