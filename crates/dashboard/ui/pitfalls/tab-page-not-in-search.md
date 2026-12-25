# A page behind a tab was not in the search

The header search took its pages from the menu list only. Raid Log, Join Gate Log and other pages behind a tab are not in that list, so the search did not find them by name. A page that moves from the menu to a tab goes away from the search in the same way.
*Avoid:* put each row of route tabs in `TAB_ROWS` (`main.rs`). The search and the tab row both read it.
*Check:* the unit test `every_tab_page_is_found_from_the_menu_and_the_search`.
