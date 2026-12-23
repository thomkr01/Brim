# A failed read took the open page away

The page reads the access of the person again after each save of access and after a new rescue key. When that one read failed, "Could not load your access" came in the place of the open page. The rescue key was on that page, and it is shown only once.

*Avoid:* a read that fails says nothing new. What an earlier answer opened stays until a new answer comes (`joining` in main.rs). Only a page that has no answer yet shows the error.

*Check:* the UI test `a_failed_read_again_keeps_the_open_page` and the part "a rescue key and a lost connection" of `tests/e2e/setup.js`.
