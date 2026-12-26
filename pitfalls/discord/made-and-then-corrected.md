# A role or channel was made and then corrected

When: Code makes a role or a channel.
Do: Use `make::role`, `make::channel`, or a body of `brim_core::make`. A channel of Onboarding keeps its own View for @everyone.
Why: For a moment it stood open, and it cost a second call.
Check: `tools/make-check.mjs` in CI job `check`; none for Onboarding.
Seen: Discord calls.

## Cases

### A channel was made and then corrected

Discord fills in what a create leaves out: a role without `permissions` gets those of @everyone, a channel without overwrites takes its category's. Many makers in the bot made the thing first and sent its details, its lock or the quarantine role's deny in the next call. When that call failed or came late, members saw a log channel, a quarantined member saw a ticket, and the Member role held what @everyone held.
*Avoid:* make a role or channel through `make::role` / `make::channel` (bot) or with a body of `brim_core::make` (dashboard): permissions and overwrites are arguments there. Only a field Discord refuses in a create (channel `flags`) may follow in a second call.
*Check:* `a_channel_is_made_whole_in_one_call`, the layout load test (no PATCH of the lists), and `tools/make-check.mjs`.

### Discord refuses to hide a channel of Onboarding

A Community server can show channels to every new member (Server Settings, Onboarding, Default Channels). Discord refuses each change that hides one from @everyone (code 350003), also through its category, and it refuses the whole call. Its docs do not say so (discord-api-docs, issue 7296). So such a channel got no quarantine deny either.

*Avoid:* never plan that deny: `Standard::onboarding` gives the channel its own View for @everyone, before its category is hidden. When the refusal comes all the same, `Maker` sends the rest without the part of @everyone. The setup names these channels before it starts.

*Check:* the tests `a_channel_of_onboarding_stays_open` (crates/dashboard/src/auto_setup/runs.rs), `an_onboarding_channel_stays_open_when_its_category_is_hidden` (crates/antinuke/src/security.rs) and `test_onboarding_channels_stay_open` (tests/e2e/strict/test_strict.py).
