# A webhook send lost buttons, or Brim deleted its own webhook

When: You send through a webhook, or delete webhooks.
Do: Set `with_components=true` on each path. Skip `msghooks::ours` in a bulk delete.
Why: A webhook is not the bot, and the list holds both kinds.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: Message Builder.

## Cases

### Brim's own cleanups deleted its own Message Builder webhooks.

The webhook spam cleanup deletes webhooks made in the last 10 minutes, and a backup restore with "delete webhooks" deletes every webhook not in the image; both hit the Message Builder's webhooks, and nobody could edit the copies they posted. *Avoid:* a bulk delete of a Discord resource skips the ones Brim depends on (`msghooks::ours`). A restore that cannot read that list deletes none.

### Webhook messages lost their buttons.

Discord ignores `components` on webhook execute and edit unless the request has `with_components=true`. *Avoid:* every webhook execute and edit path sends `with_components=true`.
