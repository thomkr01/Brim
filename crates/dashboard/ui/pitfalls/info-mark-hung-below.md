# The info mark on Channel Setup stood lower than the name

The shared rule gave the drawing of an info mark a fixed 20 px, and each smaller mark had to give its drawing the smaller size again. The Channel Setup rows made the mark's box 16 px but left the drawing at 20 px, so it hung out of its box downwards and stood lower than the name beside it.
*Avoid:* a mark's size is set on its box (`.tip .i`) only. The drawing always fills its box (`.tip svg` at 100 %), so no place sets the drawing's size.
*Check:* the `overflow` part of `tests/e2e/deep.js` reports an icon drawn outside its box, on every page.
