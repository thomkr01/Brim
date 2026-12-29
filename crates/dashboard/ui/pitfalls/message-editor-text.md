# The message editor lost or changed text

When: You change the message editor, its JSON view, undo, marks or drawn parts.
Do: Store the text, never the drawing. Each drawn part gets a `serialize` rule, a round trip test and a rule for a click beside it. Compare with `same_html`. Write through `pointer_mut`. Undo goes through `Editor::step`.
Why: The browser's box holds pictures and spans, not the text.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A click on an emoji picture left the caret outside the editor

An emoji picture in the text box is a non-editable part. A click on it (the Giveaway message begins with one) put no caret in the box, so the box had the focus but typing went nowhere. *Avoid:* every non-editable part in a text box needs a click rule that puts the caret before or after it (`caret_by_picture`); test it by clicking the start of a line that begins with such a part, then typing.

### A format key met a box that was not drawn yet

The editor draws bold, italic and the rest in the next frame after an input (`request_animation_frame`), and that draw put back only the caret, not the whole selection. A format key (Ctrl+I, a toolbar button, the link key) that came between the text and the draw, or a draw that landed between a selection and the key, acted on a collapsed selection: `**bold**` with Italic gave `****bold**`. A person on a slow phone or a busy tab can do it; the e2e sweep did it twice on a slow runner. *Avoid:* a format action first draws the box up to date (`live_box`, which calls `draw_now`), and every draw keeps the whole selection with its direction; never wait in a test to hide it. The e2e sweep sends the key in the same moment as the text.

### An empty answer of a chain step had no red mark

The check before a send (`msgsend::missing_in`) refused a chain with an empty private answer step, and the editor marked only the answer of an answer button. *Avoid:* a new part of that check gets its mark on the same parts of the editor. Test: `an_empty_private_answer_is_marked_also_as_a_step`.

### Click-to-edit in the preview must not become a second editor

A click on a part of the editor's own preview opens the editor's text box or button popup for that part; it holds no data. `discord::bot` marks parts only when the message carries `_edit` and each embed `_i` (its place in the editor's message, since colour-only embeds are left out of the preview). Other previews carry neither and stay plain. *Avoid:* the part's address (`data-p`, `data-b`) is the editor's own JSON pointer or row:place, checked to plain path characters before it goes into a selector. Links in the text, spoilers and menus keep their Discord behaviour. From 940 px card width the phone preview shows beside the desktop one (notice only once); `e2e` selectors on the preview use `.first()` where the editor is closed.

### Five editor bugs found in review: redraw on every key, selection read as plain text

A review found five more bugs in the message editor. (1) The box compared its `inner_html` with the text it should draw; the browser reads `&quot;` and the emoji picture ids (a new number each time) back differently, so the two never matched and the box redrew on every key. A selection saved a moment before (a variable being inserted) then fell back to the start of the box. (2) A selection read with `Selection.toString()` has no chips, so a link pasted over `Hi {member.display_name}` lost the variable. (3) The box fixed an empty link slot when it lost focus, also when the link dialog took the focus, and the dialog's saved selection broke. (4) Italic on `**bold**` saw a `*` before the word and took the bold off. (5) `[](https://a.com)foo` became `https://a.comfoo`, another address. *Avoid:* compare with `same_html`, never plain `inner_html`; read a selection through `serialize` (`selected_text`); a focus change into a `[role=dialog]` changes nothing in the box; a single `*` is a mark only when it stands alone or in a run of three; a bare link is followed by a space when text follows. The e2e sweep checks (2), (3) and (4).

### Formatting rules copied from Discord must match the flanking rules

A single `_` or `*` inside a word (`snake_case_name`) is text, not italic, and `** x **` (space next to a mark) is not bold. A pair is taken only when the opening mark is followed, and the closing mark preceded, by a non-space, and underscores need a non-word character outside. A lone mark stays a visible normal character. *Avoid:* change the pair rules only together with the tests in `md.rs` (underscores, spaces next to marks).

### Marks hidden by CSS and the text box that reads itself back

The editor draws `**bold**` as bold with the marks kept in the text but collapsed to width 0, and reads the text back from `textContent`. Four bugs came from that. (1) Chrome puts a no-break space (U+00A0) after a collapsed mark or a chip; the text then contained `&nbsp;`, forced a redraw and made kept ranges stale. (2) `white-space:nowrap` on a mark swallowed the space after it, so `# ` became `#B`. (3) A trailing "\n" was trimmed on read, so Enter at the end of the text did nothing. (4) The caret could sit inside a hidden mark, and typed text vanished there. *Avoid:* `serialize` turns U+00A0 into a space and strips only one trailing "\n" (and the box adds a `<br>` at an end line); a hidden mark uses `white-space:pre`; the caret is always moved out of a mark (`off_mark`); no redraw while an IME composes. Test by typing, Enter at the end, and Backspace in a real browser.

### Revert and Undo set the message without the parts Brim adds

Revert replaced the whole editor value with `{"body": ..}`, losing the `added` rows (buttons Brim adds), so the preview showed less than the bot posts until reload. *Avoid:* change one field of the editor value (`cur.update(|c| c["body"] = ..)`), never rebuild the whole value in a later path.

### The browser's own undo does not know the message

Ctrl+Z in a text box only undoes typing; an added field, changed colour or removed embed changes the message, not the box. A box drawn again (another message loaded) also lost its undo steps. *Avoid:* undo and redo go through `Editor::step` in `embeds.rs`; keys and the browser's own undo (`beforeinput`) both end there. A place that loads another message into the editor calls `Editor::reset`, or Undo brings back the old message. Leave Alt out of shortcut checks: AltGr is Ctrl+Alt on many keyboards.

### The editor must store the text, not the drawing

Stored text stays Discord markdown (`[text](url)` for a link, a bare URL when the text is empty). The link slot is only a drawing of that text: an empty slot becomes the bare link when the box loses focus. *Avoid:* never store the drawing (spans, chips) in the message; add a new drawn part together with its `serialize` rule and a round-trip test.

### The time chip showed "0" after sending for some fixed dates

The unit was worked out from the chip number, which for a fixed date is a Unix time, not from the 7200 seconds that "After sending" starts with. *Avoid:* work the unit out from the number the box shows (`after_start`). Test: `after_sending_starts_with_the_unit_of_its_own_number`.

### Typed JSON put text where the editor expected an object

The JSON view lets a user write `{"embeds": [1]}` or `"fields": ["x"]`. The editor then indexed by key (`e["fields"]`, `em["fields"][i]["inline"]`), and serde_json panics when a string or number is indexed mutably by key, or an array past its end.
*Avoid:* every write into the message goes through `pointer_mut`/`get_mut`/`as_object_mut` and skips a value of the wrong shape (`put`, `edit_embed`). A popup for an embed or button row closes when that embed or row is removed. The server refuses fields that are not objects.
