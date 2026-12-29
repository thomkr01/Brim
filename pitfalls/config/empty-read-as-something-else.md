# An empty, null or missing setting was read in two ways

When: You read or save a setting, or a row, that can be blank, null or missing.
Do: Blank means the default, in the bot, the dashboard, MCP and the preview. The schema default equals the Rust `Default`. A feature that can be off has its own switch, not an empty number.
Why: Each reader chose its own meaning for "nothing".
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server.

## Cases

### A dropped key was read as never held back.

The page saves a log event without a channel as a missing key, and the remake of a deleted log channel held back only `null` keys. One deleted event channel then moved every unset event to the new one. *Avoid:* treat a missing key and `null` alike, and write the test with the shape the page saves. Test: `setup_makes_deleted_log_channels_again`.

### A member who did not win was read as nobody left to draw.

`giveaway redraw` filtered the named members to the winners and read an empty list as "no other entrant can win".
*Avoid:* an empty result of a filter on typed names gets its own answer (`Redrawn::NotAWinner`); test `a_redraw_of_a_member_who_did_not_win_says_so`.

### A missing `enabled` key was read as on.

Overview's switches guessed their own defaults and showed Anti Nuke and Join Raid on for a server that never saved them, while the bot, the security score and the pages read them as off. The settings pages ringed cards red only when `enabled` was literally `false`, so a never-switched-on system showed no "Not in use" ring. *Avoid:* read a missing switch as the bot does (the schema default, off for every system). Never keep a second copy of a default in the UI.

### A NULL `issue` made a condition NULL.

`issue like '%was deleted'` is NULL for a sticky or schedule that staff switched off. A restore then moved no sticky of the channel, and the paused schedules stayed off. *Avoid:* `coalesce(.. like .., false)` for a yes or no from a column that can be NULL. *Check:* `switched_off_rows_do_not_stop_the_move_to_a_remade_channel` (msgrules.rs).

### A number field without a schema default must be optional in the config struct.

The form saves an emptied field as its default, or `null` without one. Join Raid's `id_margin_ms` is a plain `i64`, so emptying it made every save fail. `schema::tests::number_fields_without_default_accept_null` checks every field, and `one_field_alone_deserializes` checks every section loads with one field set. Stepping an optional field back to 0 empties it: Join Raid's ID flag at 0 would flag every joiner in a raid. *Avoid:* give a page whose main action is a write `need(level)` in `access::page`, or disable the button with `Access::rank`.

### A read of one row that was not there answered a database error.

The MCP `case` and `guild_config` tools read a row with `fetch_one`, so a case or version that does not exist gave the error "no rows returned" and the null check after it never ran. *Avoid:* a query with no aggregate can give no row: read it with `fetch_optional`. Test: `read_only_role_and_tools`.

### A section struct without `#[serde(default)]` breaks the first save.

`RaidCfg` had required fields, so turning Join Raid on for a server that never saved it was refused ("missing field `suspicious_only`"). *Avoid:* a config struct with a `Default` impl gets `#[serde(default)]` on the struct.

### A switch showed on while the server ran it off.

The schema (`crates/dashboard/src/schema.rs`) gave `giveaways.enabled` the default `true`, but `GiveawaysCfg::default` is off (owner decision), so a server with no saved giveaways settings showed the switch on while Start stayed off. *Avoid:* the `default` of a schema field must equal the Rust `Default`; a test checks the giveaways switch, and every new `dv(.., true)` on an `enabled` field needs the same check against its Rust default.

### An "on" default for a switch that acts on members would start removing roles unseen.

Config sections use `#[serde(default)]` with the struct's `Default`, so a new default reaches every saved config that lacks the key at the next bot start, and every server with no saved config (`GuildCfg::default`). For `misc.enforce_permits` that takes dangerous roles from staff without a permit, also on a just-added server. *Avoid:* the bot default stays off; "on by default" lives where a person confirms: the wizard card presets it on (`Card::preset`), Overview shows a row with a Fix while it is not saved on, and every save that turns it on asks first with the live list from `/enforce-permits` (`form::ask_enforce`). That list uses the bot's rule (`antinuke::enforce_permits`): not a bot, no level in `permits::holders`, a role below Brim that is not managed and holds `DANGEROUS_PERMS` with a Role lock's saved bits added. Use a migration for a default (as for `always_dm`, 2300; the verification fail action, 4000) only where the change cannot take something from members.

### An empty prefix made every message a command.

The dashboard API, import and MCP saved `""` or `" !"`; with `""`, `strip_prefix` matched every message. *Avoid:* `sections::prefix_ok` (1-32 characters, no whitespace) in `api::validate` and the panel; `MiscCfg` reads a blank stored prefix as `t!`.

### An empty settings field did not say what Brim does, and some showed less than the bot ran.

A duration with no value showed "0 seconds". Empty number and text boxes had no hint. The appeal form showed no question while the bot asked "Appeal Message". Root cause: the schema defaults were written by hand next to the bot's own `Default`, and nothing compared the two. *Avoid:* a field without a schema default must read in the bot exactly as nothing saved, else give it the bot's value with `dv` from the bot's type. A text or number field that may be empty gets its grey hint with `em` (what Brim does then: "Off", "Never", the default text from its one constant). The shared `Field` shows the hint inside the box and in the duration chip, and an emptied list with a default goes back to it. Check: `schema::tests::an_empty_field_is_what_the_bot_runs_with_nothing_saved` (reads each empty field through the bot's types, `api::as_bot_reads`) and `every_empty_field_has_a_hint`.

### An MCP save without a channel cleared the channel

`Save.channel` was a plain option, so an MCP `embed_save` that changed only the text saved the message with no channel. *Avoid:* a field that a client may leave out tells a missing key from a null (`some_value`). Test: `a_save_without_a_channel_keeps_the_stored_one`.

### The MCP DM showed `"pings": null` for a save that keeps @everyone.

`Save.pings` reads a JSON null as missing (keep the stored pings), but the preview filled in the stored value only for a missing key. *Avoid:* the preview treats a null like a missing key wherever the route does. Check how serde reads `null` for each `Option` field the DM shows.
