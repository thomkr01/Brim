# Brim said that no place was free for its roles

On a server with sorted roles and Brim's role on top, 1-click setup ended as "not finished": the new roles needed more numbers than there were below Brim's role. Brim counted free numbers and gave up without a call. The test copies of Discord refused every list with Brim's own role in it, which nobody had seen Discord do. Discord takes one list that names every role with places 1 to n, also the bot's own role with a higher number, as long as nothing at or above that role changes its order. After each list it numbers all roles 1 to n by itself.

*Avoid:* `roles::order` gives every role a place of its own, never a tie, and names every role when the numbers below Brim's role are too few. "Discord refuses that" is a claim: try it on a test server before code and the test copies depend on it, and write in the copy what was seen and what is assumed.

*Check:* `roles_above_the_bot_keep_their_order` (crates/core/src/roles.rs), `a_sorted_server_is_set_up_with_one_order_call` (crates/dashboard/src/auto_setup/runs.rs), `a_restore_sorts_a_server_nobody_sorted` (crates/bot/src/backup.rs) and `test_a_list_with_every_role_passes_and_numbers_them_all` (tests/e2e/strict).
