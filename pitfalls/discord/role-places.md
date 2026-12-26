# Role places were tied, sent as ranks or explained wrongly

When: Code sends role positions, or explains a refused role order.
Do: Take the list from `brim_core::roles::order`, with positions read after the last role was made. The text comes from `brim_core::roles::refused`.
Why: Discord's positions are not ranks and can be shared.
Check: `tools/make-check.mjs` in CI job `check` for the list; none for the text.
Seen: Discord calls.

## Cases

### Brim said that no place was free for its roles

On a server with sorted roles and Brim's role on top, 1-click setup ended as "not finished": the new roles needed more numbers than there were below Brim's role. Brim counted free numbers and gave up without a call. The test copies of Discord refused every list with Brim's own role in it, which nobody had seen Discord do. Discord takes one list that names every role with places 1 to n, also the bot's own role with a higher number, as long as nothing at or above that role changes its order. After each list it numbers all roles 1 to n by itself.

*Avoid:* `roles::order` gives every role a place of its own, never a tie, and names every role when the numbers below Brim's role are too few. "Discord refuses that" is a claim: try it on a test server before code and the test copies depend on it, and write in the copy what was seen and what is assumed.

*Check:* `roles_above_the_bot_keep_their_order` (crates/core/src/roles.rs), `a_sorted_server_is_set_up_with_one_order_call` (crates/dashboard/src/auto_setup/runs.rs), `a_restore_sorts_a_server_nobody_sorted` (crates/bot/src/backup.rs) and `test_a_list_with_every_role_passes_and_numbers_them_all` (tests/e2e/strict).

### One text for two causes of a refused role order

Discord answers "missing permissions" (403, 50013) to a role order when a role stands too high, and also when Brim has no Manage Roles. Setup, a Channel Setup push, a backup load and "Move role" always said to drag Brim's role to the top, which does not help in the second case.

*Avoid:* the text for a refused role order comes only from `brim_core::roles::refused`, which gets what Brim's roles and @everyone let it do (`crate::make::places` in the bot, `reach::bot_base` in the dashboard). When one answer from Discord has more than one cause, look at what Brim knows before the text names one.

*Check:* the tests `a_refused_order_names_what_is_missing`, `an_order_refused_without_manage_roles_names_it`, `a_role_order_gives_each_role_its_own_place`, `a_restore_sorts_a_server_nobody_sorted`.

### Role places were sent as ranks

A server whose roles were never sorted has every role on position 1, and Discord sorts them by age. `roles::ranks` gives each role its own number for that order, which is right for "is this role below Brim's", but the numbers are not Discord's. Setup, a Channel Setup push, a backup load, a nuke revert and "Move role" on the security score sent them as positions. On such a server they were at or above Brim's own place, so Discord refused the whole list. On other servers with gaps the call moved roles that nobody asked to move.
*Avoid:* a list of role positions comes only from `brim_core::roles::order`, with Discord's own positions read after the last role was made, and holds every role below Brim's. Roles are made highest first, so a new server needs no list at all.
*Check:* `every_role_gets_a_place_of_its_own`, `the_role_order_uses_discords_own_positions`, `a_role_order_gives_each_role_its_own_place`, `the_quarantine_role_moves_by_discords_positions`, and `tools/make-check.mjs`.
