# A panel did not follow the state behind it

When: A panel's buttons depend on a state that can change elsewhere.
Do: Build the buttons from the record in one function and refresh the panel after each change.
Why: The panel was drawn once.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: other modules.

## Cases

### A panel's buttons must follow the channel's state.

The temporary channel panel showed both Lock and Unlock (and Hide and Show) at all times. *Avoid:* `store::panel_rows(locked, hidden, claimable)` builds the buttons from the record, and `temp_voice_panel::refresh` is the one place that edits the posted panel (message id in `temp_voice_channels.panel_msg`). Every code path that changes `locked`, `hidden`, `claimable_since` or the owner calls `refresh` after the change; a new path does too. Test: `the_panel_shows_only_the_buttons_that_apply` and the press test in `temp_voice_panel`.

### A post drawn before the state that it shows

The review post of a form went out before the ticket for the response opened, and nothing drew it again. *Avoid:* each path that changes what a post shows draws it again. *Test:* `the_review_post_shows_the_ticket_that_each_response_opens`.

### A state was set on one of the ways into it

A temporary channel became claimable when the owner left others inside, but not when others came into the channel that the owner had left empty. *Avoid:* set the state in one function, and call it from each event that can make it true. *Test:* `who_joins_an_emptied_channel_of_another_member_can_claim_it`.
