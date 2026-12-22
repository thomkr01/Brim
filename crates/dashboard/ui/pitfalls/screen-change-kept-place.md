# A wizard step opened in the middle of the page and changed with a blink

The wizard changes screens in place. The window kept its scroll place, so on a phone the next step opened below its heading, and nothing showed that the screen had changed.

*Avoid:* one place reacts to a screen change: scroll to the top, close what the browser holds open and move the screen in with `motion::enter`.

*Check:* the browser sweep part "Setup wizard" opens Advanced, scrolls down, presses Next and finds the page at its top with the fold closed.
