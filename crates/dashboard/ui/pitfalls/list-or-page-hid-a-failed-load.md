# A failed load looked like an empty list or a dead button

When: A page loads a list, or a button waits for an answer.
Do: Keep a `failed` signal and show "Could not load" with Retry. A button is free again after each failure. An error that a person must fix stays up. Keep the state of a run in its own signal, not in the toast.
Why: Only the good answer was drawn.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A failed read was lost behind a variable, a wrong text or another read

Edit in Discord and the role names of Channel Setup put the answer in a variable and read only the good one. The case page said that a case did not exist after any failed read. On History, a good AI reads answer cleared the error of the history read beside it.
*Avoid:* every read says its failure; only the server's `not found` means gone. A read beside others on one `Msg` does not clear errors. `tools/ui-answers.mjs` follows the answer through a variable.

### A later page of a list was empty after its last row went

The last row of page 3 was handled, the list read page 3 again and said that there was nothing. Three lists had their own step back and the others had none. *Avoid:* a list with a `pager` loads through `records::fetch_page`, or `records::read_page` when its answer holds more than the rows. Test: `an_empty_later_page_shows_the_page_before_it`.

### A refused save vanished with the toast

(8d72d50). *Avoid:* an error the user must fix stays up until it is fixed or clicked away.

### Auto Setup's steps read their state from the toast text

(#151). The toast closes itself after 3 s, so "Running" and "Done" vanished and the steps never stayed green. *Avoid:* keep a run's state in its own signal and show the result in the page. The toast only announces it.

### Discord AutoMod said "no rules" after a failed load

The empty text showed when the list was empty, also when it was never read. *Avoid:* show an empty text only after a good answer. Test: none, it needs a browser.

### Parts of pages kept the loading sign after a failed read

Default messages, Statistics, "Secure my account", the Staff role card, the message preview and Channel Setup showed an error toast and then loaded for ever. *Avoid:* every place that shows a loading sign has a branch for a failed read. Test: none, it needs a browser.

### The Forms page showed only the error of the channel names

A failed read of channels and roles took the place of the whole page, or the next good read cleared it. *Avoid:* an error of a part goes to the toast; `failed` is for the read the page cannot show without. Test: none, it needs a browser.

### The layout versions on History stayed a loading sign

A failed read left only a toast, and the page waited for the sign. *Avoid:* a failed first read ends the loading sign with a text. Test: none, it needs a browser.

### The lockdown check never read the role names again after a failed read

The names stayed `null` for a retry, then the member lookup wrote `d["members"]` into the `null`, which made it an object. Every later check said "an unknown role". *Avoid:* test for the field you need (`d["roles"]`), not for `null`, when other code writes into the same `Value`.

### The MCP tokens page said "No tokens yet." when the list did not load.

The owner could decide there was nothing to revoke while live tokens existed. *Avoid:* a list keeps a `failed` signal from its load. The empty fallback shows "Could not load ..." with Retry when it is set.

See the pitfalls of the web app for the two worst ones (#143): a `>` in a `view!` attribute ends the tag, and reading a signal after its page is gone crashes the whole dashboard. Also:

### The verify page's button stayed dead after a lost connection, and the raid page was wider than a phone.

The verify script caught a bad answer but not a failed `fetch`: with no connection the button stayed disabled with no text. A 32-character name with no space ran out of the raid report page at 375 px. Server-made pages were tested only on the good path at desktop width. *Avoid:* a script on such a page wraps `fetch` in `try`, shows a message and frees the button; the page body has `overflow-wrap:anywhere`. Only the verify page and the raid report page are server-made with a script or a list.
