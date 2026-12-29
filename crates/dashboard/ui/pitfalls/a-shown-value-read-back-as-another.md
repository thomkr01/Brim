# A shown value was read back as another one

When: A box shows a value in a form that the person can change and type back.
Do: Test that the reader gives the same value for each form the box shows.
Why: The box showed less than the reader needed to know the form.
Check: none for the whole kind, because each form has its own reader.
Seen: web app.

## Cases

### The Accepting switch of a form that opens later went back to off

A form with an opening time ahead is stored closed. The list showed the stored value and the editor showed what staff chose, so the press in the list saved the same setup, said "Saved." and went back to off.
*Avoid:* the list sends the value that the editor shows (`Form::setup`), and the card names the opening time. Test: `the_list_shows_a_form_that_opens_later_as_accepting_and_can_switch_it_off`.

### The HSL text of the colour box was read as RGB

The box showed "201, 94%, 51%" with no "hsl" before it, and the reader took three numbers with commas as RGB. *Avoid:* read a text with "%" as HSL, and test each form there and back. Test: `colorpick::tests::forms_round_trip`.
