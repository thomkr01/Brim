# A press was lost at the 2FA question

When: A page sends a request that can ask for a 2FA code.
Do: Send it with `run_resumable` or `run_change_resumable`, and tell the prompt the server of the save.
Why: The answer to the code came after the control was gone.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: login and MCP, web app.

## Cases

### After the 2FA code, some actions asked to be pressed again

The prompt repeated an action by clicking the control the click landed on again. That fails when (1) the request is sent after an await: no click to repeat (the click record is cleared at the end of the click). Overview Fix all sends fixes one after another, so a step-up that ran out mid-run opened the prompt with nothing to resume, the toast said "press the button again", and a second press ran the whole list again from a list read before the run. Config import (after the file read) never resumed. (2) The control is gone or drawn again: the Apply import button, Channel Setup push dialog, Delete server data dialog and Load backup dialog close before their request; the panic mode button shows the other action.

*Avoid:* a request that starts after an await, or whose control closes, hides or changes, uses `run_resumable` (or `run_change_resumable`): it gets a closure that builds the same request again, and the prompt runs it once after a good code (dropped on Cancel and on a page change). A run of several requests keeps what is left and goes on from there. A plain click handler that keeps its control on the page can stay on `run_act`. The wizard card's setup request (`form.rs` `act`, also sent after a save) is resumable too. A refusal that comes back after the user opened another page opens no prompt. Where nothing can be resumed (the Channel Setup draft auto-save puts the server's draft back on a refusal), the prompt says "Press the button again to finish", never a bare "Verified.". The server checks the step-up and CSRF token on the resumed request as on any other; nothing is stored outside the page's memory.

### Roll back and the Staff role did not resume after the 2FA code

Roll back closed its box before the request, and the Staff role sent its change after a question or a count, so there was no button to click again. *Avoid:* the rule above; search each `run_act`, `run_change` and `run_save` for a box that closes first or an await before it.

### The 2FA code must count for the server the page saves to

The 2FA prompt verified for the server in the address. Commands has no server there, so the code counted for no server and the save was refused again, without end. Reading `last_guild` from the browser store is wrong too: another tab can change it.

*Avoid:* a page without a server in its address that makes a 2FA-guarded save tells the prompt its server from the same source its save uses (`Access.pages.guild` for Commands).

The prompt also opened behind the settings dialog (same z-index, prompt first in the page), so the save looked dead. *Avoid:* a save made from inside a dialog needs the prompt above it (`.modal.top`); check in the browser with a login that has no fresh 2FA.

### The landing page flashed after login, and some actions had to be pressed again after the 2FA code.

The web app drew the landing page while it still waited for `/api/me`. The 2FA prompt resumed an action by clicking its control again, which fails for a request sent after an await (Overview Fix all when the step-up ran out mid-run, config import) and for a control that closes or changes before the code (import Apply, Channel Setup push, Delete server data, Load backup, panic mode). *Avoid:* see the web app cases ("The landing page showed..." and "After the 2FA code..."): wait for `/api/me` before choosing a view, and use `run_resumable` for those requests.
