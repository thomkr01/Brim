# An action ran on something newer than what the person saw

When: A person approves, sends or fixes something that can change while they read it.
Do: Send back the version that was shown (`updated_at`, a digest) and refuse a mismatch.
Why: The action read the newest version.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server.

## Cases

### An action ran something other than what was reviewed.

Push ran the draft stored at that moment, which another editor (or a late save) could have changed after the preview. *Avoid:* every reply carries a version of what it shows (`updated_at`), the action sends it back, and a mismatch is refused with 409.
