# A second login broke the tabs that were open

A login makes a new session with a new CSRF token. A tab that was already open kept the old one, so each save there failed with a refusal that only a reload could cure, and the reload lost what was typed.

*Avoid:* the token has one owner, `common::send`. When a request is refused for its token, it reads `/api/me` once. For the same person it takes the new token and sends again; for another person the page loads anew. No other code reads or sets the token.

*Check:* `tests/e2e/setup.js`, part "below Trusted Admin": the person signs in again in a second tab, and the first one still saves.
