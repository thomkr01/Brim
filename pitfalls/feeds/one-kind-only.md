# A feed part was built for one of its kinds

When: You add a part to a webhook feed.
Do: Build it for `github` and `gitlab` in the same change, and test both.
Why: One kind was at hand.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: other modules.

## Cases

### A webhook feed part was made and tested for GitHub only.

The Change dialog of a saved GitHub webhook feed lost its Advanced part, and the fix and its test covered GitHub; the GitLab feed shares the same dialog, columns and `take` but had no test of its own, so a GitHub-only fix could not be told from a fix for both. *Avoid:* a new part of a webhook feed (dialog field, column, switch, route) is built once for `github` and `gitlab` and checked for both in the same change; a feed test runs for each kind (`tests/e2e/dashboard.js` opens the Add and the saved Change dialog of a GitHub and of a GitLab feed; `feedhooks.rs` has a queue test per provider). The dialog's `webhook_of` and the server's `hooked(&kind) && webhook` are the only places that decide what a webhook feed has: no part checks `kind == "github"` on its own.
