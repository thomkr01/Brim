# A window closed and dropped the changes with no question
The leave guard knew the pages with a save bar. A window or a card with its own Save and Cancel only switched itself off on Cancel, Escape, another row or another tab, so what was typed was gone.
*Avoid:* register the editor with `guard::guard(..)`, end with `.editor()`, and close it or open another item only through `Editor::close`. Compare the draft with what the editor held when it opened, so a value set back is no change. Text that only a Send button sends ends with `.unsent()`.
*Check:* `tools/ui-guard.mjs`, and `tests/e2e/unsaved.js`.
