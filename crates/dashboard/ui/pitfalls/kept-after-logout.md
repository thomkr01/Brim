# The browser kept data about a server after a logout

The dashboard kept the server opened last and the draft of an unfinished setup in the browser. The draft holds the answers and a role name. A logout ended the login only, so the next person at that browser could read both.

The page that opened again after the logout could also store the server ID a second time: its address still named the server, and the entry was written before the app knew that nobody was logged in.

*Avoid:* an entry in the browser that names a server, or holds what a person typed, gets its name in `PERSONAL` (`common.rs`). `signed_out` drops all of those at a logout. A choice of looks (motion, colours) stays. Write such an entry only when `me` holds a person.

*Check:* `tests/e2e/pageload.js` logs out and fails on an entry with a server ID that is still there.
