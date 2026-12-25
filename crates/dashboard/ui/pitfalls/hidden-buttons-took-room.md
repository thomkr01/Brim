# Hidden row buttons pushed the badges away from the row menu

On a wide screen a Channel Setup row kept room for its Rename and Delete buttons, which were invisible until the row was hovered. The badges stood far left of the ⋮ menu with an empty gap, and a long name sent its badge under it while the line still looked empty.
*Avoid:* a hidden part takes no room in a row. Actions that a row offers go into its ⋮ menu, so nothing in the row shows or hides on hover.
*Check:* the `overflow` part of `tests/e2e/deep.js` reports a hidden item that takes room in a flex row on any page, a badge that stands away from the ⋮, and a badge under the name while the line has room.
