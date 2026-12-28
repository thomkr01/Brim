# A choice or a long form was lost on a reload or a page change

When: A person builds something up over steps, or makes a choice that is not saved on the server.
Do: Keep it in `localStorage` per server, and clear it at the last step.
Why: The state lived in the page only.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A user choice kept only in the DOM is lost on reload.

The light/dark toggle only set `data-theme`, so a reload went back to dark. *Avoid:* save a choice the user makes in the UI (here in `localStorage`, read again in `main`).

### Reset to default on Bot profile dropped a typed status

The reset writes the name, bio and pictures only, but its good answer filled every box from the stored values. *Avoid:* after a write, fill only the boxes it wrote (`show_stored`). Test: none, it needs a browser.

### The Wizard restarted at step 1 after a visit to another page.

The step and the Auto Setup picks lived only in signals of the open page. *Avoid:* state a person builds up over several steps is kept per server in `localStorage` (`wizard:<guild>`), cleared at the last step; never put a secret there. Unsaved edits inside a step's own cards are still lost.
