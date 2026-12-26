# A count or a time read wrong

When: You write a number with its word, or "ago" and "in".
Do: Use `common::count`, and pass `time - now`.
Why: One and the past were not tried.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### "last post in a minute ago".

`relative()` adds "in" or "ago" itself. *Avoid:* pass `time - now`; a past time is clamped below 0 so a slow clock never reads "in".

### A count read "1 dashboard sessions".

The Secure my account result put each number before a fixed plural word. *Avoid:* a number with its word goes through `common::count` (singular for 1); the Channel Setup push bar uses it too.
