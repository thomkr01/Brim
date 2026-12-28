# A shown value was read back as another one

When: A box shows a value in a form that the person can change and type back.
Do: Test that the reader gives the same value for each form the box shows.
Why: The box showed less than the reader needed to know the form.
Check: none for the whole kind, because each form has its own reader.
Seen: web app.

## Cases

### The HSL text of the colour box was read as RGB

The box showed "201, 94%, 51%" with no "hsl" before it, and the reader took three numbers with commas as RGB. *Avoid:* read a text with "%" as HSL, and test each form there and back. Test: `colorpick::tests::forms_round_trip`.
