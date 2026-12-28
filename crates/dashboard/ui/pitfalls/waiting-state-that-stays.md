# A waiting sign stayed after the work was done

When: A row or page shows that something was asked or waits.
Do: Read it again while it waits, and set it only for things that are really handled.
Why: The sign was drawn once and nothing took it away.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### "Asked" stayed on a row

**"Asked" stayed on a row**; a webhook feed turned on kept `asked = 'check'` for ever. *Avoid:* the page reads the list again every 10 s while a feed waits; the server sets a check only on feeds it reads and hides `asked` on webhook rows.

### One failed read ended the reads of the Feeds page

The next read was planned only when the list changed, so one failed read left "Checking the feed" on the row. *Avoid:* a failed read of a poll plans the next one too. Test: none, it needs a browser.
