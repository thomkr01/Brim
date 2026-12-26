# A field showed an error before anything was wrong

When: You show a range or error note under a field.
Do: Show it only when the field holds a value that is wrong.
Why: Empty was checked like a number.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### An empty number field showed "Must be between ..." in red.

`range_error` read an empty field as 0. Empty means off or the default, so the note was wrong (seen on the permit Limits tab). *Avoid:* the range note shows only when the field holds a number.
