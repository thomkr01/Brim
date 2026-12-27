# A field showed another value than the page holds

When: You bind a `select`, an input or a checkbox in a Leptos view.
Do: Use `prop:selected`, `prop:value` and `prop:checked`.
Why: The attribute sets only the first value, and an unbraced operator is read as part of the page.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A dropdown option's `selected=` stops working once the user has picked

(#158). The attribute only sets the default, so after Cancel the dropdown still showed the old pick. *Avoid:* use `prop:selected=` on every `<option>`, and `prop:value`/`prop:checked` on inputs (done in `form.rs`, `embeds.rs`, `lockdown.rs`; no plain `selected=`/`checked=`/`value=` bindings are left). The e2e sweep picks a channel on Logging, presses Cancel and checks the dropdown. It waits for the page to load first, because a pick made before the config arrives is overwritten by it.

### A file or type picker did not match its state

The case type select took its value from the address but had no `selected`, so it showed "Any type" on a filtered list. The server icon input kept its file, so the same file sent no second `change` event. *Avoid:* bind each option with `prop:selected`, and clear a file input after you take the file.

### Fields that were empty still sent the earlier answers

The website form kept its answers signal after Send. After Withdraw the fields were drawn new and empty, but Send posted the old values. *Avoid:* inputs without `prop:value` need their signal emptied when the form is drawn again. Test: none, it needs a browser.
