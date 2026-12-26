# New stored member data missed one of its duties

When: A feature stores something about members.
Do: Wire all five in the same change: written only while in use, an end, export and delete, server purge, PRIVACY.md.
Why: The feature works without them.
Check: `persondata::every_person_column_is_listed` for export and delete; none for the other duties.
Seen: moderation.

## Cases

### A log that needs the old value needs stored member data, and stored member data has five ways out that are easy to miss.

Discord's member update carries only the new username, display name and avatar, so `profile_log` keeps the last seen ones in `profile_snapshot` (migration 4044). *Avoid:* wire a new table with member data, in the same PR, to all of: (1) written only while the feature that needs it is on (`profile_log::routed`); (2) deleted when the member leaves (`on_leave`); (3) a retention delete in `retention::sweep` (here a fixed 90 days with no setting, owner rule; a per-server limit would be a `RetentionCfg` field with a `delete_for` arm and a `limits::FIXED` range); (4) `persondata::PLACES`, so `/mydata` shows and deletes it and the dashboard counts it; (5) the dashboard role: a REVOKE in `db::set_dashboard_role`, the `dashboard_role_limit` trigger in the migration, and both lists in `dashboard_role_has_rows_only`. Also `PRIVACY.md`, the `/mydata delete` DM text and `T::cleanup`. `purge_guild` needs nothing: it finds every `guild_id` column. Never use `dashboard_role_limit` for DELETE: it returns NEW, which is NULL there, so the trigger would cancel every role's deletes. Show a member's name in a code block (`Log::diff`), never as plain embed text (a display name can hold a masked link). The read of the old row takes `FOR UPDATE` (events run in their own tasks; two updates at once would both log). The first sight of a member only stores, so the whole member list is read once a day (`member_reads`, not again after a restart) and within the hour after the logs are turned on (`profile_log::sweep`, last in the hourly loop, one request per 1,000 members in sequence): a quiet member's first change is then logged, a missed leave is deleted (only after a complete paging), and the 90 days count from `seen_at`. A sweep over every server takes `only` for its test, as `retention::sweep` does (else a test touches other tests' rows). Known limits: a change made while the bot was offline only updates the row, with no log; a server that turned the logs on less than an hour ago has no old values yet; the old avatar picture works only while Discord still serves that hash.
