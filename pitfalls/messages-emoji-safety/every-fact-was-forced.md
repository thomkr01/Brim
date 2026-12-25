# Most bot messages refused a save without their variables

The editor of the ticket greeting refused a text with no `{tk_greeting}`, so nobody could write a greeting in their own words. About 200 more messages did the same. `build` in `crates/logging/src/botmsg.rs` made a variable required because the default text shows it (every `{text}`, every fact of a log or an answer), not because the message is wrong without it.

*Avoid:* a variable is required only when the message is wrong or unsafe without it. `must_say` in `botmsg.rs` is the one place that says so. The security texts keep all their facts. All other facts are in `important`: the editor names what is left out, and the save goes through. A sender must not trust that an edited message holds a fact.

*Check:* the test `only_these_messages_force_a_variable` in `botmsg.rs` lists each message outside the security texts that forces a variable. A new one fails the test until it is on the list.
