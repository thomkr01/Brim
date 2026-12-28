# A refused punishment left a job, a reply or a side effect

When: A command queues a job, takes roles or answers before Discord accepted the action.
Do: Remove the job on a real refusal, keep it after an outage. A job that was claimed is queued again when it fails. Read the proof before the act.
Why: The follow-up did not wait for the result.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: moderation.

## Cases

### A failed temp ban kept its unban job, and a softban's failed unban left a lasting ban.

The temp ban queued its `unban` job before `create_ban` and left it when Discord refused the ban, so the job could later lift a ban made by hand. A softban ran `delete_ban(..)?`, so an outage on the unban returned an error with no case and kept the member banned. *Avoid:* a job queued before an action is finished when Discord refused the action (a 4xx, `http_err::refused`; after an outage the ban may stand, so its unban stays) (`unban_job` in `apply_dm`); a second step of an action that already happened is queued as a job on failure, never dropped with `?`.

### A proof read after the ban found nothing.

A punishment typed as a reply stored the replied message as verified proof but read it after the ban, and the ban deletes the member's last messages (7 days by default). *Avoid:* read what a punishment is about before it runs (`proof::replied` in `confirm::Pending::run`); store it after the case exists.

### A refused warn-point punishment hid the warn from the logs.

A filter warn returned with `?` when the punishment its points reached was refused, so the Auto Mod log of the warn and the deleted message was never sent, and the Join Gate skipped its log the same way. *Avoid:* keep the result of a follow-up punishment, log what already happened, then return it. Test: `a_warn_with_a_refused_punishment_is_still_logged`.

### An early timeout lift could lose the member's main roles.

`timeout_roles::on_member_update` deleted the `restore_main_roles` job (DELETE ... RETURNING) then called `restore`; a Discord error left no job and no roles. *Avoid:* when a claim deletes the job first, a failed run queues the payload again. (The scheduler path keeps the row until the run succeeds.)
