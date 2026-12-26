# An animation stopped or was made dependent on a setting

When: You add a motion rule or a media query for motion.
Do: Animations are always on. There is no motion switch.
Why: A browser setting hid state changes that the page needs.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### Reduced-motion rules.

Animations are always on. There is no motion switch and no `data-motion`; a new rule must not stop animations for any setting. Only the hover lift may be removed.
