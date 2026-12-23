# Discord refuses to hide a channel of Onboarding

A Community server can show channels to every new member (Server Settings, Onboarding, Default Channels). Discord refuses each change that hides one from @everyone (code 350003), also through its category, and it refuses the whole call. Its docs do not say so (discord-api-docs, issue 7296). So such a channel got no quarantine deny either.

*Avoid:* never plan that deny: `Standard::onboarding` gives the channel its own View for @everyone, before its category is hidden. When the refusal comes all the same, `Maker` sends the rest without the part of @everyone. The setup names these channels before it starts.

*Check:* the tests `a_channel_of_onboarding_stays_open` (crates/dashboard/src/auto_setup/runs.rs), `an_onboarding_channel_stays_open_when_its_category_is_hidden` (crates/antinuke/src/security.rs) and `test_onboarding_channels_stay_open` (tests/e2e/strict/test_strict.py).
