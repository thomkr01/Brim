# The tab line was measured or drawn wrong

When: You change the line under the tabs.
Do: Draw it with `translateX` and `width` in the row's own units. Measure it when the fonts are there.
Why: It was measured before the text had its size.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### The tab line was wider than the text and measured too early

The orange line under the open tab (`PageTabs`, `.tabs::after`) took the whole tab box, padding included, so it ran past the text. It was measured once, one frame after the page opened and again after 400 ms, so a late font or a size change left it too long until the next tab click. The stretched box was the second cause: a 1 px box is pixel-snapped before `scaleX` stretches it, so a screen with zoom 1.1 and 2x pixels drew it 1.5 px wide and the line came out 1.5 times too long (a screen with zoom 1.05, 1 px, 6 % too short). *Avoid:* draw the bar with `translateX` and `width` in the row's own units, never a scaled tiny box; measure the line from the tab's content box (box minus its padding), and measure again whenever the row or a tab changes size (`ResizeObserver`), not on a timer.
