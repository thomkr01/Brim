# The row menus of categories and channels did not stand in one line

A category row uses the caption size, and the ⋮ button took its size from the row. Its box was narrower than on a channel row, so the ⋮ of a category stood a little to the side of the ⋮ under it.
*Avoid:* a control that repeats on every row has its own size (`.rowmenu summary` uses `--fs-ui`) and does not take it from the row.
*Check:* look at Channel Setup with categories and channels after a 1-click setup; the ⋮ buttons stand in one column.
