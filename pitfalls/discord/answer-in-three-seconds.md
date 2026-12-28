# A press or command was not answered in time

When: You handle a command, a button or a form.
Do: Answer or defer before any slow call. A DM goes through the shared helper with `DM_WAIT` and never holds the punishment.
Why: Discord waits three seconds.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Discord calls.

## Cases

### A button answered after its own posts.

The appeal reply form lifted the ban and sent the DM first; Claim, the type menu, Add Note and the giveaway claim posted a notice or a log first, and the type change also renamed the channel (Discord allows two renames in ten minutes). The press showed "This interaction failed" for a change that was made.
*Avoid:* defer, then edit the answer (`tickets::panel::thinking`), or answer first and post after. Tests: `the_reply_form_answers_before_the_slow_calls`, `claim_and_type_answer_before_the_slow_calls`.

### A DM can be slow or refused.

A DM before a punishment must not hold the punishment back; a DM to a bot is refused.
*Avoid:* send DMs through the shared helper with the `DM_WAIT` limit (3 s). The punishment runs anyway. A DM that times out is logged.

### A REST call before an interaction's answer can miss the 3 seconds.

Discord drops an interaction answer after 3 s. The verify Start button asked Discord for the spammer flag on every click through `Api::send`, which waits out a 429 up to 30 s and retries (only the 15 s client timeout limited it): "This interaction failed", and one request per click on one bucket. `verify::guild_name` had no limit either.
*Avoid:* do the work that needs no REST first; call only when the answer changes the result (`flagged_step`); cache the answer (`App::spam_flags`, 10 minutes, bounded); bound the call: one try with no 429 wait (`Api::send_tries(.., 1)`) inside `tokio::time::timeout(1.5 s)`. Decide what a timeout means (here: a captcha, fail closed). Anything slower defers the interaction first.
