# The side menu jumped when a section closed while the menu was scrolled to its end

`ease_box` reads the closed size of a part with the part taken out of the layout for a moment (`display:none`). The content of the menu is then shorter. Firefox moves a box that is scrolled near its end up at that read, and keeps the new place. So the menu stood at its end place before the ease began, and the ease only faded the section out. Chromium did not move the scroll at the read, but it did when the scroll place was read again after the closed size was set.

*Avoid:* read the scroll places with `scroll_places` before any size read, and set them again with `put_back` once the start of the ease is drawn, before its end values are set. The fold ease of `<details>` (`ease_folds`) does the same.

*Check:* the UI test `a_size_read_keeps_the_scroll_place` (motion.rs) fails on a size read in `common.rs` with no `scroll_places` before it and no `put_back` after it. The browser sweep part "Folds and loads" closes the last side menu section with the menu scrolled to its end and fails on a step of more than half the way in one frame (Chromium). The Firefox case was checked by hand with the same steps.
