# The view macro read an attribute in another way

When: You write an attribute with `>`, `||`, `&&` or an operator in `view!`.
Do: Put the value in braces, or name the closure first (`let off = move || …`).
Why: A `>` ends the tag, and the rest becomes text.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### `move || a || b` as a `view!` attribute did not compile as one closure

`disabled=move || busy.get || n >= max.get`: `view!` read the second `||` outside the closure (types mismatch); with parentheses it compiled but clippy refused the extra parentheses.
*Avoid:* an attribute value with `||` or `&&` in a closure is a named closure first (`let off = move || busy.get || n >= max.get;` then `disabled=off`).

### A `>` in an attribute ends the tag

`view!` reads an attribute value without braces only up to the next `>`. So `<button disabled=move || lo >= num on:click=move |_| step(-1.0)>"-"</button>` becomes `<button disabled=move || lo>` plus the text `= num on:click=move |_| step(-1.0)>-`. It compiles, but the page shows code as text and the button has no handler. A `<` is safe (`hi <= num` worked).
*Avoid:* wrap a value that holds `>` or `>=` in braces: `disabled=move || { lo >= num }`, or flip it: `num <= lo`. Expressions inside `(...)` are safe (`.is_some_and(|a| a.len >= 25)`). Check: the sweep fails if a page shows `move |` or `on:click=` as text (case-insensitive, CSS can capitalize).

### An unbraced attribute with an operator froze the page

In a Leptos `view!`, `disabled=ii == 0 aria-label=...` is mis-parsed and the page re-rendered without end. *Avoid:* brace every attribute expression that is not one plain name: `disabled={ii == 0}`. Find such a freeze with a CDP `Debugger.pause` on a dev `trunk build`.
