# A part was hidden, shown or moved by another rule

When: You put a control over a filtered box, use `hidden`, or put a link in a row or dialog.
Do: Give the control its own layer. `[hidden]` always wins. Put label and grey line in one `div.tt`, and a text link in its sentence.
Why: Another rule was stronger, or made a layer.
Check: `tools/ui-centring.mjs` covers the dialog link and the QR layer; none for the rest.
Seen: web app.

## Cases

### A switch row with a grey details line showed the line first, then the label, and dropped the switch.

In `.row.tog` the CSS orders the label (1) and the switch (2), but a loose `span.muted` has the default order 0, so it came first and took its own width (command settings popup, Permissions page). *Avoid:* put the label and the grey line together in one `div.tt` inside the row; `.tog > .tt` keeps them left and the switch right. Never add a loose child to `.row.tog`.

### A text link in a dialog sat at its left edge.

The 2FA reset link was a `button.link` put straight into the dialog. `.link` is also the card link rule (`display:flex`), so the button became a block, and the dialog's `text-align:center` did not reach its text. It also had no link colour. *Avoid:* a text link goes inside its sentence, `<p>"Text "<button class="link info">"link"</button></p>`; the one rule `p > button.link.info` makes it inline, in the link colour, underlined. *Check:* `node tools/ui-centring.mjs` fails on a dialog text link outside its `<p>` or without `info`, and when the dialog or the text link rule loses its centring.

### Channel Setup showed the Channels grid under the Roles and Server tabs.

`.cs-grid` sets `display:grid`, which beats the browser's `[hidden]` rule, so `hidden=` did nothing (same for any element with its own display rule, such as the role picker). *Avoid:* `style.css` ends with `[hidden] { display:none !important; }`; a new class with a `display` value needs no extra rule for `hidden`. The browser test switches the tabs and checks that the grid is gone.

### The Show QR code button was hidden by the blurred code.

The button and the code share one grid cell (`QrReveal`, `.qrbox`) so the button sits in the middle by layout. The code's blur filter paints it on its own layer, over plain boxes, so the button was in place but not seen. A browser hit test still said the button was on top. *Avoid:* a control over a box with a filter (or opacity, transform) takes its own layer: `position:relative` and a `z-index`. *Check:* `node tools/ui-centring.mjs` fails when `.qrbox` is not a centred grid or `.qrbox > button` has no layer.
