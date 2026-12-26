# A person was named in another way than everywhere else

When: A text, log or list names a member.
Do: Discord texts use `brim_core::people::person`. Dashboard lists use `records::who` and `learn_names`. Both show the name or mention with the ID, from the first paint.
Why: Each list wrote its own name part.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server, web app.

## Cases

### A list showed a member's ID and swapped it for the name a second later.

Staff activity, Tickets and every list with `records::who` drew their rows at once and printed the bare ID until the member lookup answered. Staff activity and Tickets also had their own copies of the label. Root cause: the shared label used the ID as its stand-in for "name not known yet". *Avoid:* `who` shows name (ID); the ID is there from the first paint and the item pulse (`.skel.who`) holds the name's place until `learn_names` answers; a member it does not find is stored as "" and shows the ID alone. A page never reads the names map for a label itself (`name_of` only for a text such as a CSV cell). Check: `grep -rn "names.with(|n| n.get" crates/dashboard/ui/src` finds no reader of a `learn_names` map.

### A log text wrote the name in front of the mention.

The Configuration Changed log read "tchicx (@TchicX) changed the feed", so the person showed twice. Root cause: `api::by_line` and about fifteen other texts built `"{name} (<@{id}>) ..."` by hand. *Avoid:* a text names a person only through `brim_core::people::person` (`<@id> (id)`: the mention, and the ID that still reads when the mention does not resolve); the dashboard uses `api::who`. A plain name is written only with `people::gone` (`name (id)`) for a person who is gone (the data request DM names a user who may not be in the owner's servers). The History query cuts the author at the start of a line, old and new form. The bot's logs, owner DMs, alerts and notices use it too. Check: `crates/dashboard/tests/log_names.rs` fails on `(<@{` in any source line, and counts the hand-written `<@{..}>` per file against a list (replies and button answers, member message templates, lists, and fields that already write the ID): a new hand-written mention fails until it uses `people::person` or is added to the list on purpose.

### History rows showed Discord markup (`(<@id>)`, `-> config vN`, backticks, `<#id>`).

`by_line` writes the change note for the Discord log, where the mention renders as a name and the version is useful. The History row stored the same raw text, but it already shows who and the version, so a member saw bare ids, the version twice and printed backticks. Root cause: one stored note, two readers, and the page printed it as is. *Avoid:* the page's reader cuts the markup only the log needs (`regexp_replace` in `api::history`); test `history_lines_have_no_mention_or_version_note`. A new reader of `dashboard_audit.text` must do the same.

### Lists showed member IDs where the name was known.

Notes, the appeal blacklist and the Backups list printed raw user IDs, while Cases showed names. Root cause: each list rendered its own field. *Avoid:* a member in any list is shown with `records::who` (name (ID)), and the list feeds its IDs to `records::learn_names` in one Effect over its rows.
