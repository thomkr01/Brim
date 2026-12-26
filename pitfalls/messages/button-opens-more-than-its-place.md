# A saved button or link reached something of another server or person

When: You add a ready-made button, a form button, or read data from a button id.
Do: Store an `action`, not a `custom_id`. Check that the message is a posted panel of this server that lists it. Show the presser's own data only. Check the permit at each press.
Why: A button id is text that anybody can make.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: message limits and logs, other modules, permits, tickets.

## Cases

### A button on a saved message opens what a panel opens, so it needs the panel's proof.

The ticket button's check accepts only messages recorded in `ticket_panel_posts`, and the panel sync edits or deletes every message in that table, so a saved message listed there would be rewritten into a panel. An "I accept the rules" button that gave the verification roles itself would be a way past the captcha, a raid's raised mode and the suspicious-account check.
*Avoid:* a ready-made button is stored as an `action` (`rules`, `ticket:<type>`), never as a `custom_id`; the dashboard makes the id when it sends and drops such buttons from a DM copy. One check, `msgaction::sent_with`, accepts a saved message's copy only by its Sent log row in the same server whose button names that action (`ticket:<type>`, `form:<id>`, `giveaway_plan:<id>`); `tickets::panel::posted` and `forms::on_panel` call it. The rules button runs the Verify button's own decision (`verify::decide`) and gives roles only where that is a plain grant (`accept_step`); otherwise it sends the member to Verify. Posting a ticket panel takes a Trusted Admin, so saving, sending or editing a copy of a message with a ticket button does too (`embeds::opens_tickets`). An undo button on a mod log builds the typed command from the stored case (`undo::command`) and runs `modcmds::run` as the presser, so it has no checks of its own to forget; a presser with no permit is refused before any lookup or claim. Every action takes a Trusted Admin to save, send or edit a copy (`embeds::has_action`), not only a ticket button. An answer button (`answer`) keeps its text and embeds in the button (`answer`) or takes them from a saved message (`answer_from`, copied into the Sent log row by `embeds::copy_answers` when `ready` runs, so a press never reads a draft); its id is `mb:<message>:<copy>:<row>:b<button>` and `msgmenu` reads the body of that copy only. The per-server limit of private answers is the setting `misc.answers_per_minute` (30 to 600, default 600), shared by buttons and menus; 1 per 3 seconds per member and place stays fixed.

### A chain step cannot open a pop-up or run the rules button.

`chain_ok` allows answer, `info:` and giveaway steps only. A chain press is answered once (`run_chain` joins the lines), so a step that must answer the press on its own (form, ticket, rules) would send a second answer. The retry (`fixable`) is only for passing failures (Discord 429 or 5xx, a timeout, a busy database); a refusal stops the chain.

### A form button id could name another server's response or another message.

A custom id is text a member can copy. *Avoid:* a panel button works only when its message is a posted panel of this server that lists the form (`on_panel`); a staff button reads the response with `review_at` (response id, server and review post must agree); every read takes the server id of the interaction, never one from the id. Roles a form gives are checked when saved (dashboard: `giveaways::check_roles`, plus 2FA) and again at each give (`verify::safe_roles_of`); a quarantined, flagged or timed-out member gets none.

### A form's own panel post was refused as "out of date".

The button check (`on_panel`) knew only the rows of `form_panels`, and the panel of a planned form's channel is not one. *Avoid:* every post that carries a form button is known to `on_panel`; a new kind of post adds its message id there. The form's channel (`forms/channel.rs`, bot `form_channel.rs`) follows the form's state, not events: `phase` is planned, open or closed, and a form with an open time and no passed close time is still planned in the seconds before its open job runs, so a made channel is never removed in that gap. One job brings the channel and the post in line with the form, so a retry or two saves in a row give one channel. The Overview Fix reads the channel list again and does nothing on an empty list, so a failed read never makes a second channel.

### An old settings button still worked after the permit was gone.

Buttons on a bot settings panel ran with the level of the person who pressed them, but did not check the command permit again, and had no age limit. *Avoid:* a panel button checks the permit again at each press and is refused after `settings::BUTTON_SECS`. Confirm buttons of other commands also refuse an expired panel.

### Show info must show only the presser's own data.

`infobtn::run` builds "My info" from the interaction and the presser's own rows (`reply.info.mine`); it never calls `info::user_info`, which holds whitelists, heat and webhooks. Never add the security score, another member's data, whitelists or permits of others to an `info:` kind. The banner font has printable ASCII only (`assets/captcha-font.ttf`): draw only numbers and fixed English words on it, never a server name.

### Ticket type buttons

- A panel with the type switch on posts one button per ticket type: `tk2:open:<panel>:<typehash>` (menu option value `<panel>:<typehash>`, form id gets the hash as a sixth part). *Avoid:* take the type only from a hash that matches a type in the current list and only while the panel shows more than one button (`button_types`); anything else gets `form_changed`. Never read the type name from the id.
- `panel_message`, `types_problem` and `button_types` are the one source for the posted message, the save check and the dashboard preview. The preview is drawn from `POST .../tickets/preview` (the page keeps no copy). Test: `the_preview_is_what_publish_posts`.
- A type name is the button label: at most 80 characters with the switch on. The save refuses more than 25 buttons on the panel message.
- `{ticket_type}` is empty for a ticket with no type (a DM ticket has one once the member picks it before the channel); every `tags` caller passes the type or "".
- Migration 4059 renames only the exact untouched 4057 panel. A panel with any other setting keeps its name.
