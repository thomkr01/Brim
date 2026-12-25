# An allowed channel showed as a number in the list of categories
Discord keeps the allowed channels and the allowed categories of an AutoMod rule in one list. Both pickers showed the whole list, and each knew only the names of its own kind, so the rest stood there as bare ids.
*Avoid:* give two pickers on one stored list `"shared": true` in the `Field`: each shows only its own kind, and a change writes the whole list.
*Check:* `tests/e2e/putback.js` (`exempt`: names in each list, and one entry taken off drops no other).
