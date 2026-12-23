# Advanced in the setup offered values the person may not change

The cards of the setup were locked by access level, but the fields under Advanced were not. A Trusted Admin could change a value of the Owner there, and the server then refused the save. An editor could name log channels that only a run makes, and nothing happened with them.

*Avoid:* every control of a draft follows the same bar as its save (`open_to` for fields, `locked` for cards, setup.rs). A kept draft drops the choices that the person may not make any more (`with_choices`).

*Check:* the part "Advanced for a Trusted Admin" of `tests/e2e/setup.js`, and the UI test `a_kept_choice_counts_only_where_nothing_changed_since`.
