# An old migration was changed

When: You want to correct a migration that is on main.
Do: Write a new one. An old file never changes, not even a comment.
Why: The stored checksum stops the bot at start.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: database.

## Cases

### Old migrations are frozen.

**Old migrations are frozen.**
sqlx stores a checksum, so editing an applied migration breaks every existing database. *Avoid:* never edit an old migration, not even a comment. Write a new one.
