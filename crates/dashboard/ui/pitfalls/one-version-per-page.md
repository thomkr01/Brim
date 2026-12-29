# Parts of one page held different versions of the settings

When: A page saves more than one part, or a menu or setup saves while a page is open.
Do: All parts share one loaded config and one version. Set both from one answer. A one-click action uses `post_fresh`. A save calls `Cfg::saved`.
Why: Each part kept the version it had read.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### A module switch beside Permits or History made the next write a conflict

Permits and History each kept the version of their first read, so a module switch in the side menu made the next permit Save or Roll back a conflict. *Avoid:* a page with its own version listens with `modules::on_new_config`. History reads again; Permits takes the new version only while the stored permits are unchanged. Test: `a_module_switch_is_followed_and_a_permit_change_is_not`.

### A rename, a delete, a permit save and a Staff role change left the menu on the old version

Each saves a config version, but the menu did not read the config again, so the next press of a module switch was refused. *Avoid:* a write that saves a version on the server calls `modules::Cfg::reload` after it. Test: none, it needs a browser.

### A setup button right after a switch could fail with "config changed, reload"

The one-click setups (Auto Setup, log setup, golden channel, tickets, ticket panel publish) read the config version and posted it. A switch clicked just before saves on its own; when that save landed between the read and the post, the server answered 409 and the person saw "config changed, reload". *Avoid:* a one-click action that changes nothing the person typed goes through `post_fresh` in `common.rs`: it reads the version just before the post and, on that 409, reads again and tries once more. A save of typed edits never does this: its 409 must still stop it, so another tab's save is not overwritten.

### A Staff role change made the next permit save refused

The Permits page read the config version once, and the Staff role card saved a new one. The next Save said "config changed" and the edits were lost with the reload. *Avoid:* give a part that saves the version of its page. Test: none, it needs a browser.

### One version per widget on a page that saves several sections

Each Overview switch loaded the config and kept its own version, so after one saved, the next sent an old version and was refused ("config changed, reload"). Five switches also meant five identical config requests.
*Avoid:* widgets on one page that save into the same config share one loaded config and one version signal, and update it after each save.

### Page state was lost on reload, and a switch saved in the menu left the page on an old version.

Tabs and filters were plain signals, and each page kept its own copy of the config, so a module switch gave the open form a stale version (a later save was a 409 with the edits stuck).
*Avoid:* a tab or filter that should survive a reload uses `common::url_tab` or `url_text`; a save calls `modules::Cfg::saved`, and a page that holds a copy of the config reads `Cfg` instead of keeping its own.

### The Overview score did not follow a system toggle

A system toggle saved the config but did not reload the checks, so "Join gate is off" stayed until a page reload.
*Avoid:* `SystemToggle` takes a `saved` callback; the Overview passes one that reads the score again, not the config (that read could land after a second switch's save and show it in its old state). Another page that changes a setting needs nothing: the Overview loads both each time it opens.

### The setup sent old settings with a new version

The start read the newest version number right before it sent the settings, but the settings were built on the ones from when the page opened. The server checks the version to find exactly this, so a save of someone else in between was undone without a word.

*Avoid:* settings and their version are one thing. `take` in setup.rs sets both from one answer, and the start sends that version. On a conflict the page reads again, puts the person's own choices on top (`on_top_of`) and sends again.

*Check:* the test `own_choices_go_on_top_of_a_newer_config` and `tests/e2e/setup.js`, part "a save in between".
