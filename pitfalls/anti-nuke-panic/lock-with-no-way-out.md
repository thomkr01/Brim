# A lock on one channel had no way out on the page

The setup stops for a locked channel and names the Lockdown page, but the page listed only locks of the server, and the server refused an unlock of one channel. The lock of a deleted channel could not be lifted at all: the unlock first read the channel to see if it was a thread, and stopped at the 404.

*Avoid:* when a text sends people to a page, that page has the button. Each row of `lock_snapshots` shows on the Lockdown page, with its own state (`left`) and its own end (`until`). A record about a thing in Discord ends when that thing is deleted, after the time that a restore needs to make it again.

*Check:* `the_page_shows_and_lifts_the_lock_of_one_channel`, `a_deleted_channel_takes_its_lock_with_it`.
