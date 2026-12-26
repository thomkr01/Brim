# An action on a member's record skipped immunity

When: A command, route or button acts on a note, case, message or role of a member.
Do: Find that member first and refuse the person themself and immune members.
Why: The action looked like one on a record.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: permits.

## Cases

### Commands, joins and the dashboard skipped immunity for the member they acted on.

`note remove ID` (without `@user`), `note modify`, a note sweep by author and `purge N @member` had no target, so `permits::check` never ran: a moderator could rewrite notes about themselves or an Owner, wipe the Owner's notes, or purge an Owner's messages. The dashboard's case edit and note edit, delete and sweep had no check at all. Verification's `on_join` and `deadline` never asked `is_immune`, so "quarantine on join" stripped a rejoining EO or TA, and the time limit kicked them. *Avoid:* every action on a member's record or messages finds that member first (the note's or case's `user_id`) and refuses self and an immune member unless the actor is immune (`modcmds::run`, `records::subject_guard`). `purge N @member` goes through `ModCmd::target` and `permits::check` like ban, so it refuses self and every permit holder; only the role order check is skipped. An automatic action on a joiner asks `is_immune` first; a failed read keeps the action at join (contain first) and retries the job at the deadline. Web mode releases an EO who is still in a join quarantine instead of refusing them.
