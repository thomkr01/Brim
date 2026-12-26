# A colour edge or gradient did not follow its box

When: You draw a strip, an edge, a bar or a gradient on a box.
Do: One colour mark per box, inside `overflow:hidden`. A bar's gradient is as wide as its track.
Why: The drawing was tied to the part that moves.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### The progress bar's colours moved with its fill.

The fill drew the gradient over its own width, so the whole gradient was squeezed into the filled part and green showed at every value. *Avoid:* a fill that uncovers a track lays its gradient over the track's width (the track is a size container, the gradient `100cqw` wide). *Check:* none by machine; the rule is in the design README, Progress bars.

### The toast looked like two pieces.

A coloured `border-left` on a rounded box curves at the corners, and the absolutely placed progress strip starts inside that border, so the two met as a hook. *Avoid:* one colour mark per box. Put strips and edges inside an `overflow:hidden` box with `left:0; right:0` and no border on that side. Also `cargo fmt` in `crates/dashboard/ui` reformats unrelated files; revert them before committing.
