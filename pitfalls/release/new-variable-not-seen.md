# A new variable was not seen by what already ran

When: You add or change an environment variable while something runs.
Do: Start again what reads it.
Why: Variables are read once, at the start.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: CI and release.

## Cases

### Cloud env vars are read at session start.

A variable added during a session needs a new session.
