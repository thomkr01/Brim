# The front page moved, covered or drew something wrong

When: You change a scene, star, bar or line on the front page.
Do: The stage is as tall as its tallest scene. Stars stand outside the scenes. Put a glow on the parent of a cut shape. Look at it on a short screen and a phone.
Why: One scene was looked at, and the others share its place.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A front page star sat on top of text

`fit` clamped a star's left place to 0 on a desktop. In a block whose widest scene fills the box (verification, and the dashboard-cards block at 1280 px and wider) the star's place is left of the box, so the clamp pushed it onto the first piece's text. The old check only looked at the first scene's sizes. *Avoid:* a star keeps its place outside the group; only a phone clamps it into the box. Check with a script that lists, for every block, scene and width from 820 to 2560 px, the stars whose rectangle lies over any text of the scene or the block's copy (it must list none), not by eye on one still.

### A glow and a clip-path on one element

The star glow was a `filter` on the same element as the star `clip-path`; the clip runs after the filter and cut the glow. The star shape is now on `::before`, the glow on the element. The big buttons' hover line was a layer behind the button (`::before`, `inset` -3 px, radius plus 3 px) with the button covering its middle; a ring made with a mask beside the button left a gap and a hairline. *Avoid:* to light the edge of a shape, put the shape on a child and the filter on the parent.

### Front page: stars placed against one scene covered another

Stars placed against the open scene's group covered text in other scenes, because scenes of different size sat at different places in the shared box. *Avoid:* the stars are fixed in the block's box. All scenes of a block start at the same corner; star places come from the sizes of the first pieces of all scenes (`fit` in `landing.rs`). After a scene layout change, open every scene of every block at desktop and phone width and check no star covers text and no scene leaves the box.

### Front page: switching a line moved the page

Each scene set the stage height (`--sh`) when active, so the block height changed and the page below jumped. A hover lift on the pieces and a bold active line made it feel loose too. *Avoid:* the stage is as tall as the tallest scene of its block; a switch changes only which scene shows. Do not change the weight, size or height of anything a click on a line touches. Do not use `prefers-reduced-motion` to turn off front page motion: motion is always on (owner rule).

### The front page top bar never showed on a short screen

The bar is hidden until the visitor scrolls past the hero's copper line. On 1366x768 the page ends 418 px below the top, so the line stays 350 px down and "the line has left the top" never fired. *Avoid:* a scroll trigger that depends on a position first checks that the page can scroll that far. `landing.rs` shows the bar at the line, or at half of the scroll range when the line is out of reach. A hidden bar uses `visibility:hidden` (not focusable); never opacity alone.
