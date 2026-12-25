# A restore overwrote what the lock had saved

The id map of a restore also names each role that it found in its place, as an entry from the id to the same id. `relink_roles` took these for roles that were made again and saved their locked permissions over the ones from before the lock. After a nuke revert during a lock, the unlock gave @everyone and the main roles nothing back.
*Avoid:* a user of an id map skips the entries where the old id and the new id are the same.
*Check:* `a_role_made_again_gets_its_channels_back` compares the permissions of @everyone after the unlock.
