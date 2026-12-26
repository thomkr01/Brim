# Two people, or two forms of one press, decided one thing

When: A press decides an appeal, a report, a form answer or a ban copy.
Do: Read the row `FOR UPDATE` in the transaction that writes. Count caps in the same transaction. One function decides, and it queues the message to the member.
Why: Read and write were two steps.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP, moderation, other modules.

## Cases

### A check before a slow call did not hold for the write after it.

2FA enrollment checked "not confirmed", sent the DM, then upserted the secret with no condition. A confirm during the DM had its secret replaced while staying confirmed, so a stolen session could end up holding the owner's 2FA. Confirm had the mirror race: it marked confirmed whatever secret was stored by then. *Avoid:* put the precondition in the write itself (`do update ... where not confirmed`, `update ... where secret = <the one checked>`) and treat 0 rows as refused. (The rescue-key regenerate replaces on purpose.)

### A decision on the dashboard told the member nothing and left the review post unchanged.

Only the Discord buttons sent the result, so the same `decide` had two different outcomes. *Avoid:* `forms::decide` is the only place that decides, and it queues the `form_decided` job in the same transaction; that job edits the review post and sends the DM, whoever pressed. Do not send a result from a button handler.

### Ban Sync's hourly cap was counted outside the row's transaction.

`share_job` and `import_job` each counted the users shared in the last hour, then wrote rows; a share and an owner-started import at once both saw room and passed the 30 per hour cap.
*Avoid:* `offer` counts and writes in one transaction under `pg_advisory_xact_lock(hashtextextended('ban_sync_cap:' || source, 0))`, and says whether it hit the cap. Send the rest stays outside the cap on purpose (owner's choice). See "A count checked a cap, then a second statement inserted" (#183).

### Two clicks could decide one appeal twice.

`appeals::decide` read the appeal row without a lock and opened its transaction later, so two staff both passed "still open". Its timeout end read the member with `let Ok(..)`, so a Discord error looked like "no timeout". *Avoid:* the transaction starts first and the row is read `FOR UPDATE`; read the member with `http_err::member`.
