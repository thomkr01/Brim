# Undo of a deleted row stood in another column than the row menus

When a Channel Setup row was marked deleted, its Undo button took the place of the ⋮ menu with another width. The badge and Undo moved left, so the row end of a marked row did not line up with the other rows. Category rows had a smaller font, so their ⋮ also stood a little to the side.
*Avoid:* the end of a row is one slot with one width (`--icon-btn` at the UI font size). The ⋮ and the Undo of a deleted row are centred in that slot, on all widths.
*Check:* the `overflow` part of `tests/e2e/deep.js` reports channel rows whose ⋮ or Undo do not share one column, also once with a row marked deleted.
