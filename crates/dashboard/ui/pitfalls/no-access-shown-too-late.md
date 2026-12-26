# A person could press a button that the server refuses

When: A page has a write button and is open to people who may only read.
Do: Grey the button with `common::Access` (`only`, `need` or `rank`).
Why: The page was tried as Owner only.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### Pages everyone may open still need greyed write buttons.

Lockdown was `Full` for viewers, and History's Roll back, Overview's Fix buttons and system switches looked usable although the server refused. *Avoid:* grey the write buttons for levels that cannot write.
