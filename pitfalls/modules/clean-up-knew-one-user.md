# A clean-up deleted something that another feature uses

When: A clean-up deletes webhooks, roles, rows or channels that Brim made.
Do: List each feature that can use it and keep it while one does.
Why: It was written with the first feature.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: other modules.

## Cases

### A cleanup of Brim's webhooks knew only one of their users.

`message_webhooks` held only Message Builder webhooks, so the 30-day sweep (`msghooks::sweep`) and the dashboard `forget_unused` deleted a webhook no saved message used, which would take a feed's webhook too.
*Avoid:* every query that deletes rows of `message_webhooks` (or the webhooks) also keeps a channel that a feed posts in (`not exists (select 1 from feeds ...)`). A new user of that table adds itself to both queries. A feed's event channel (`feeds.routes`, event type to channel id) is such a user too: the same queries also keep a channel named in `routes` (`jsonb_each_text(f.routes)`), and so does the bot's "webhook moved" and "webhook deleted" handling (`bot/src/msghooks.rs`). A first version of the feed event channels missed the last two.

### A restore deleted a whitelisted webhook.

The restore kept the backup's webhooks and the Message Builder's, not the ones on the webhook whitelist that staff made after the backup. *Avoid:* every webhook clean-up reads `whitelist.webhooks`. Test: `a_restore_keeps_a_whitelisted_webhook`.

### A winner role was taken away while a later win still held it.

A member who won the same winner role in two giveaways lost it when the first role time ended, and a second win while they still had the role queued no removal (the role counted as "had before"). *Avoid:* a due role removal skips while another removal for the same member and role waits in the future (`giveaways::role_off_waits`), and a win for a member who has the role adds its own removal when one waits. The member keeps the role until the latest role end time. The running job is due, so it never counts itself; a test that calls the job must make its row due first.

### Lock updates of a deleted channel came back with the next lock.

Only the unlock deleted `lock_updates`; a lock that ended because its channel was deleted left them, and the next lock posted them again. *Avoid:* every path that ends a lock runs the same end step (`lockdown::forget_updates`). Test: `a_deleted_channel_takes_the_lock_updates_with_the_last_lock`.
