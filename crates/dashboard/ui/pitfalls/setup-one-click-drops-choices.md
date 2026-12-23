# A cancelled 1-click setup dropped the choices of the steps

1-click setup wrote the recommended values into the draft before it asked its questions. A person who pressed Cancel and went on with "Choose myself" found all earlier choices gone.

*Avoid:* a press changes the draft only when the action goes on. 1-click sends its own values (`wanted`, setup.rs) and leaves the draft alone.

*Check:* the part "chosen in the steps" of `tests/e2e/setup.js` cancels a 1-click setup and looks for the choice.
