# A channel was made and then corrected

Discord fills in what a create leaves out: a role without `permissions` gets those of @everyone, a channel without overwrites takes its category's. Many makers in the bot made the thing first and sent its details, its lock or the quarantine role's deny in the next call. When that call failed or came late, members saw a log channel, a quarantined member saw a ticket, and the Member role held what @everyone held.
*Avoid:* make a role or channel through `make::role` / `make::channel` (bot) or with a body of `brim_core::make` (dashboard): permissions and overwrites are arguments there. Only a field Discord refuses in a create (channel `flags`) may follow in a second call.
*Check:* `a_channel_is_made_whole_in_one_call`, the layout load test (no PATCH of the lists), and `tools/make-check.mjs`.
