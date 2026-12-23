# A second #staff-chat after the Staff category was deleted

Setup looked for #staff-chat only inside the Staff category. Discord keeps the channels of a deleted category, outside any category.

*Avoid:* before you make a channel, look for the one that Brim made (`auto_setup::made`) on the whole server. Move it only when it has no category: one in another category was put there by a person.

*Check:* the test `the_staff_channels_come_back_into_a_new_category` (crates/dashboard/src/auto_setup/runs.rs).
