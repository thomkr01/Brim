# Brim hid a channel from itself

A lock with hidden channels denies @everyone the sight of a channel that has an allow for @everyone. A Brim without Administrator is stopped by that deny too, and Discord lets nobody change a channel that they cannot see: the unlock was refused and the channel stayed hidden.

*Avoid:* before a deny for @everyone, or for a role that Brim wears, give Brim's own role its allow there (`hide_allowed`), and at the unlock take the denies away first and that allow last (`lift`).

*Check:* the tests of whole locks also run with a Brim without Administrator, and the test Discord refuses a change of a channel that Brim does not see.
