# A waiting sign stayed after the work was done

When: A row or page shows that something was asked or waits.
Do: Read it again while it waits, and set it only for things that are really handled.
Why: The sign was drawn once and nothing took it away.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### "Asked" stayed on a row

**"Asked" stayed on a row**; a webhook feed turned on kept `asked = 'check'` for ever. *Avoid:* the page reads the list again every 10 s while a feed waits; the server sets a check only on feeds it reads and hides `asked` on webhook rows.
