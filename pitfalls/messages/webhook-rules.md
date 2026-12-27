# A webhook send lost buttons, or Brim deleted its own webhook

When: You send through a webhook, or delete webhooks.
Do: Set `with_components=true` on each path. Skip `msghooks::ours` in a bulk delete.
Why: A webhook is not the bot, and the list holds both kinds.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Message Builder.

## Cases

### Auto Mod deleted Brim's own message

A custom message with a webhook name comes back as a message of a webhook, which has no author that Brim knows. Auto Mod judged it as any other and deleted one with an invite.

*Avoid:* `msghook::sent_by_us` knows it by the saved message id. The id is saved after the post, so the check waits while a send of that webhook has none.

*Check:* `a_custom_message_with_a_webhook_name_is_not_judged`.

### Brim's own cleanups deleted its own Message Builder webhooks.

The webhook spam cleanup deletes webhooks made in the last 10 minutes, and a backup restore with "delete webhooks" deletes every webhook not in the image; both hit the Message Builder's webhooks, and nobody could edit the copies they posted. *Avoid:* a bulk delete of a Discord resource skips the ones Brim depends on (`msghooks::ours`). A restore that cannot read that list deletes none.

### Webhook messages lost their buttons.

Discord ignores `components` on webhook execute and edit unless the request has `with_components=true`. *Avoid:* every webhook execute and edit path sends `with_components=true`.
