# A message preview showed the example of another message

The preview of "You were timed out" read "You were timed out by automodThe open temporary channels are at the cap". The list of variable examples had three rows for `{why}`, two for `{note}` and two for `{text}`. Only the first row of a name is read, so a new row for the voice messages hid the row of the automod message.

*Avoid:* a name in `VAR_INFO` has one row. When a variable means another thing in one message, its example goes in `KEY_VARS` with the key of that message.

*Check:* the test `each_variable_has_one_row` in `crates/logging/src/botmsg.rs`.
