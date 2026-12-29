# A fact stood in a line that can be empty beside its label

When: You add a fact to a message that has labels and fields.
Do: Give the fact a field of its own.
Why: An empty value leaves its label alone.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: other modules.

## Cases

### Giveaway card pictures: The giveaway cards show their facts as fields.

**The giveaway cards show their facts as fields.** The default running and ended messages keep Hosted by, Sponsored by and the requirements as lines under the title, and Ends, Entries and Winners as inline fields (the ended card adds a full-width Result field, `Ends` reads just "Ended", and `{ga_winner_count}` is the number asked for). `drop_blank_fields` drops a field with an empty value. *Avoid:* a new fact needs its own field, never a line that can be empty next to a label. A server that saved its own copy keeps it; only the default changed. The place under the title is kept free for a host's own text later.

### The appeal answer ended with a label and no reply

The reply of the staff is optional, and `fill_text` drops a line with an empty variable only when the label ends with `:**`. "Reply from the staff:" had no bold, so the DM kept it. *Avoid:* write a label of an optional variable as `**Label:**`. Test: the `dm.appeal_` case in the logging tests.

### The fallback default sent empty fields

A saved copy that filled to nothing fell back to the default without the clean-up of the other two paths, so a kick log had an empty Duration field and Discord refused it. *Avoid:* every path goes through `fill_message`. The test `the_fallback_for_an_empty_copy_has_no_blank_field`.
