# Each card said that the page is off, in the words of the code

While Join Gate was off, each of its cards had a red ring and "Your whole joingate is disabled, the settings of this card have no effect". The text came from the card, so it stood there once per card, with the key of the section as its name. The top of the page said nothing.
*Avoid:* say a thing about a whole page once, at its top (`OffBanner` in `modules.rs`), with the name that the menu has. Say "nothing here runs" only where that is so: Voice Raid goes on while Join Raid is off.
*Check:* the unit test `the_off_line_says_what_stops`, and the part "Pages that are off" of `tests/e2e/dashboard.js`.
