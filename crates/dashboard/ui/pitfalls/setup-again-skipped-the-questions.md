# "Try again" skipped the questions after the setup of another person

The page took a result as proof that its questions were answered. The result can be of a setup that another person started. Then "Try again" started at once. Members lost roles and permissions, and the person saw no list of it.

*Avoid:* an answer belongs to the person who gave it and to the run it was given for. The start and the state both name the run (`began`), and the browser keeps the name of the run whose questions were answered there (`answered` in setup.rs). For every other run the questions come again.

*Check:* the part "a run of another person" of `tests/e2e/setup.js`.
