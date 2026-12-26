# A reactive read or a shared context was used in the wrong place

When: You read a signal in a list closure, or call `provide_context` in a component.
Do: Read per element with a `Memo`. Never provide a type that the app already provides.
Why: The whole list is made again on each change, or the app loses its own value.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A component that provided a context the app already provides killed the dashboard (2026-12-03)

`Landing` gave an empty server list to the page header. It wrote that list into the shared parent scope, over the app's list. After the person opened the front page (logo) and went back, every server page header read the dead list and the app stopped; only plain links still changed the address. *Avoid:* never call `provide_context` for a type the app already provides from a child component. A scene that needs its own value passes it as a prop. The e2e sweep opens the front page, goes back and opens a server.

### List closures that call `.get`

**List closures that call `.get`** rebuild every child on each change and kill CSS transitions (#99). *Avoid:* read per element with a `Memo` and `class:`.
