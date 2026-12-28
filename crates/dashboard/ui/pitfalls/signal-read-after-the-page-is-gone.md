# A signal was read after its page was gone

When: You read or set a signal, or run a callback, after an `.await`, in a timer or in a loop.
Do: Right after the await: `if x.is_disposed() { return; }`, or `try_set(..).is_some()` means gone. Make a dialog's signal in the component, not in the click.
Why: The person can leave while the request runs, and a gone signal panics.
Check: `tools/ui-answers.mjs` fails on a read of a signal after an await with no question if the page is gone. The browser sweep `tests/e2e/dashboard.js` fails on a panic.
Seen: web app.

## Cases

### A callback ran after its page was gone

The History rollback ran the page's `done` callback after the request. `Callback::run` panics when the view that made the callback is gone, so leaving the page during a rollback stopped the app.
*Avoid:* after an await, call a callback with `try_run`. `tools/ui-answers.mjs` fails on a `.run(` there with no question if the page is gone.

### A ListPick used after its row was removed, and a stale build served by the dashboard

`ListPick`'s follow loop read a signal that was already disposed (panic after a row was removed or swapped); it must use `try_get_untracked`. Move/remove handlers on a list must check the index (a click can land on the row that replaced it). The dashboard binary caches `index.html`: restart it after each `trunk build`, or it serves old hashed file names.

### A shared URL helper read signals after a delete answered

`RuleList::url` used `get_untracked`, and the reload after a delete called it when the tab could be gone. The Lockdown check also read its `StoredValue` between two requests. *Avoid:* a helper that runs after an await uses `try_get_untracked` and `try_get_value`; a component reads what it needs before the first await.

### A signal made in a click handler belongs to the view that drew the button.

When that view draws again (names arrive, a list reloads) the signal is gone while a dialog still reads it: panic. *Avoid:* make the dialog's draft signal once in the component and set its value on open (`feeds.rs` `open_dialog`, `open_editing` of Sticky, Auto Responder and Triggers).

### Reading a signal after its page is gone

A page's signals and `StoredValue`s are disposed when you leave the page. Most reads of a disposed value panic ("Tried to access a reactive value that has already been disposed", `reactive_graph-0.2.16/src/traits.rs`). A wasm panic cannot be recovered, so the whole dashboard stops ("Dashboard failed to start: RuntimeError: unreachable executed"); reload to get it back. It happens when code runs after the page is gone:
- the rest of a `spawn_local` task after an `.await`;
- a `set_timeout`, `request_animation_frame` or `later(...)` callback;
- a `load` closure called again after an await (`Ok(_) => load`), because `load` reads `g.get_value` or `page.get_untracked`.

A slow or failing server (for example the restart during Update) makes it likely.

| Call on a disposed value | Result |
|---|---|
| `.get`, `.get_untracked`, `.with(..)`, `.with_untracked(..)`, `.read` | **panics** |
| `StoredValue::get_value`, `with_value(..)` | **panics** |
| `NodeRef::get_untracked` | **panics** |
| `.set(..)`, `.update(..)`, `update_value(..)` | does nothing, safe |
| `.try_get_untracked`, `.try_with(..)`, `.is_disposed` | returns `None` / `true`, safe |

*Avoid:*
1. After every `.await` in a `spawn_local`, check the page still exists before reading:
   ```rust
   let r = api("GET", &path, None).await;
   if data.is_disposed {
       return;
   }
   ```
2. A closure that can run again after an await (`load`, `load_mine`, ...) starts with `if g.is_disposed { return; }`.
3. In timers and frame callbacks read with `try_` (`msg.stay.try_get_untracked == Some(false)`, `pv.try_get_untracked.flatten`).
4. Use `run_act`, `run_change` and `run_save` (`common.rs`) for actions: they skip the callback if the page is gone. Do not write your own `spawn_local`.
5. Setting a value needs no check. Only reads panic.

Do not switch tasks to `spawn_local_scoped_with_cancellation`: it also cancels when only part of the page goes (a dialog that closes itself), so the save's follow-up never runs. Check: the sweep switches through every page with each API response held 800 ms, then with every request failing. Any panic fails.

### Signals after an await: `try_set` returns `Some` only when the signal is gone.

- **`try_set` returns `Some` only when the signal is gone.** "Page gone, stop" is `if busy.try_set(false).is_some() { return }`. Feeds had `is_none()`: each action stopped on success (dialog stayed open, no reload, no message). `try_update` is the other way round: `Some` means it ran.

### The Overview page read a signal after its page was gone

The "page switch" e2e failed once with `Tried to access a reactive value that has already been disposed`. The Overview (score) page's `load` matched `Err(e) if all.get_untracked.is_none` after the config request, which reads `all` without the check from pitfall 2. A request that fails after the user left the page panics. The panic exists in any build; request timing decides if a sweep hits it.

*Avoid:* `if x.is_disposed { return; }` right after the `.await`, before any `match` arm or guard that reads a signal. A `match` guard (`Err(e) if sig.get_untracked...`) is a read too.

### Where #143 was fixed (places to check for the same pitfall as "Reading a signal after its page is gone")

- `form.rs`: the `-` button on number fields (`>=` in the attribute); the settings card's config/schema load; the preview flash frame callback; list import.
- `update.rs`: the update status request.
- `pages.rs`: the setup score request.
- `common.rs`: the toast timer, and the shared `run` behind `run_act`/`run_change`/`run_save`.
- `appeals.rs`, `embeds.rs`, `lockdown.rs`, `records.rs`: the `load` closures that run again after an action.
- `main.rs`: config import after the file is read.
