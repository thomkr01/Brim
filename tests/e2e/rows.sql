-- Rows that only the page sweep (dashboard.js) makes through the pages: a feed of each kind with a row menu,
-- a case, a note, a message and a day of numbers. The widths check after a 1-click setup runs on a server
-- that has none of them, so it loads these first and sees every kind of row (pitfall icon-drawn-outside-its-box).
insert into feeds (guild_id, channel_id, kind, target, source_name, state, created_by)
values (100000000000000001, 300000000000000001, 'github', '', 'e2e/rows-github', 'on', 200000000000000001),
       (100000000000000001, 300000000000000001, 'gitlab', '', 'e2e/rows-gitlab', 'on', 200000000000000001);
insert into cases (guild_id, case_no, kind, user_id, mod_id, reason, points, active)
values (100000000000000001, 1, 'ban', 200000000000000042, 200000000000000007, 'e2e reason', 0, false)
on conflict do nothing;
insert into mod_actions (guild_id, mod_id, kind, source, target_id, case_no)
values (100000000000000001, 200000000000000001, 'case_edit', 'dashboard', 200000000000000042, 1);
insert into notes (guild_id, user_id, author_id, text, short_id)
values (100000000000000001, 200000000000000042, 200000000000000001, 'e2e note', 'e2erow');
insert into embeds (guild_id, name, channel_id, updated_by, message)
values (100000000000000001, 'e2e rows', 300000000000000001, 200000000000000001, '{"content": "Hello"}');
insert into stat_daily (guild_id, day, kind, feature, n)
values (100000000000000001, current_date, 'case_edit', 'dashboard', 2),
       (100000000000000001, current_date, 'form_response', 'web', 1)
on conflict do nothing;
