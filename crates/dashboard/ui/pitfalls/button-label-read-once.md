# The rescue key button kept its first label

`busy_label` takes a fixed text. A label picked with `signal.get()` in its argument is read once, when the view is built, so the Rescue key button said "Make rescue key" when a key already existed.

*Avoid:* put the call in a closure when the label depends on a signal: `{move || busy_label(busy, if x.get() { "A" } else { "B" })}`.

*Check:* search for `busy_label(` with `.get()` in the label argument; each such call sits in a `move ||` closure.
