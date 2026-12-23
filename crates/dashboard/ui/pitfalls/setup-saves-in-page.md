# A setup was half saved when its page closed

The page saved three sections before the run, all others after it, and then sent three more requests. A page that was closed during the run saved nothing more. A second person saw a run that ended with settings missing. Verification was on before its channel was there.

*Avoid:* one press is one request that holds all of it. Work that must end is done on the server; the page only shows the state that the server gives.

*Check:* `tests/e2e/setup.js` fails when a page sends any save beside the start ("1-click"), and opens the page again after the end of a run that it did not see ("a wait and a second person").
