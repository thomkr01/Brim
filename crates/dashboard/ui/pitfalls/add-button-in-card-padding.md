# The Add button on Channel Setup ran into the card's padding on a phone

The kind picker and the Add button are one group that could not shrink. The picker kept the width of its longest option, so on a phone the group ran past the inner edge of the card, and the space on the right was smaller than on the left. The widths check compared boxes only with the outer edge of the card, so it did not see this.
*Avoid:* a group of a field and a button may shrink to its row (`min-width:0; max-width:100%`), and the field takes what is left (`flex:1 1 auto; min-width:0`).
*Check:* the `overflow` part of `tests/e2e/deep.js` reports a box that runs into the padding of a `.card`.
