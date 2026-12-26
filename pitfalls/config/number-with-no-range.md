# A number had no range, or its range was in one place only

When: You add or change a number that the bot acts on.
Do: Put its range in `brim_core::limits` (`FIXED`, `for_path`, `float_for_path`). Save, import, rollback, MCP and the prefix panels all read it from there. Refuse a value out of range with a message. Clamp stored values on read.
Why: Each place that writes a number had its own check, or none.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server, tickets.

## Cases

### A zero quietly switched a protection off.

Strike cap, multiplier, strike durations, mention lock count and window, the mention hour cap (0 stays allowed: any mention trips), panic window and heat trigger, Join Raid count, span and ID matches, ban purge days and warn points had ranges only in the prefix panels, so the dashboard, import and MCP could save `panic.window_secs = 0` or `mention_window_ms = 0` and the feature never fired. *Avoid:* the ranges live in `core::limits` (`FIXED`, `for_path`), the prefix panels use the same constants, and rollback runs the same `validate`, `limits::check` and `web_mode_error` as a save. `panic.executors` 0 stays "off" on purpose (its dashboard field says "(0 = off)"). Zeros stored before the limits stay as they are (no clamp on read); Overview's security score lists them (`limits::stored_outside`, row "Settings outside their range") so the owner sees which protection is off.

### Heat max and decay had no range outside the dashboard.

Only the dashboard's `heat_ok` checked them, and it let decay 0 through. The `heat` prefix panel took any number (`4 1000` saved a decay of 10, so `(1 - 10)^t` made every heat NaN; `3 0` made every message trip), and the bot used the values as read. Decay 0 meant heat never cooled, so an auto slowmode channel was never calm. Panic mode's `heat_decay` had no range either. *Avoid:* `HEAT_MAX` and `HEAT_DECAY` live in `automod::heat` and go through `core::limits::float_for_path` (dashboard, import and MCP saves, the prefix panel's `Kind::Num` rows), and the bot clamps when it reads (`HeatCfg::clamped` in `AutomodCfg`'s deserializer, the panic decay in `add_heat`). A number the bot divides by, raises to a power or waits on gets a range in `limits` and a clamp on read.

### Limits drifted between places.

The prefix panels, the dashboard and the save path each had their own bounds, and an out-of-range value was changed silently. *Avoid:* all bounds live in `core::limits` and are used everywhere. Refuse a value out of range with a message.

### Numbers that switched their feature off at 0 had no range, and one range was never checked.

Verification time limit 0 kicked every joiner; strike expiry or reoffend window 0 reset every strike to 1; `auto_lockdown.strikes` 0 locked the server on anyone's first strike; `panic.duration_secs` above `i64::MAX` wrapped and ended panic at once; `warn_base_points` 0 made warns add nothing; a huge webhook multiplier tripped every webhook message. Import, MCP and the API took them, since `validate` only parses the type. `filters.nsfw_threshold` had a range only in `for_path`'s match arm, which the form shows but `check` never walks. *Avoid:* a number at a fixed path goes into `limits::FIXED` (save, import, MCP, prefix panel and `stored_outside` all use it), a float into `float_for_path` and `ranged_paths`; a value an old config can hold outside the range is also clamped on read (`VerifyCfg::time_limit_ms`, `HeatCfg::clamped`). `stored_outside` lists every section that has a range.

### Numbers with no range at all.

`panic.executors`, `joinraid.active_ms` and `automod.heat.similarity_floor` took any value, so 999999999 executors or a similarity above 1 switched the feature off silently. *Avoid:* every number the bot acts on has a range in `core::limits` (`FIXED` or `float_for_path`, and `ranged_paths` for a new float); executors may be 0 (off). The bot clamps the similarity on read (`HeatCfg::clamped`), like heat max and decay. The heat weights (`heat::WEIGHTS`) go from 0 to the max heat in the same section (`limits::float_range`, clamped on read too; a negative weight cooled a spammer). A new weight goes in `WEIGHTS` and `weights_mut` (a test checks they match). A filter's "Action duration" (`filters.<key>.duration_secs`) is 0 (default) to 365 days (`FILTER_DURATION`).

### The backups section had no range check.

`max_images` had no upper bound (automatic backups have no other cleanup), and an `interval_hours` above `i32::MAX` wrapped negative, so a backup ran every tick. *Avoid:* `limits::FIXED` has `backups.max_images` (1-50) and `backups.interval_hours` (1-168), and `due` converts with `try_from` instead of `as i32`. A number a section saves gets a `FIXED` range.

### Ticket snippets and the blacklist had no count cap.

Holders of the weak Manage Tickets permit could add entries without end, and each add writes a full config version. *Avoid:* one rule in core (`sections::tickets_cap_problem`, `MAX_SNIPPETS` 100, `MAX_BLOCKED` 1000), run by the bot's ticket commands on the locked config inside `settings::save` (two adds at once cannot both pass) and by the dashboard's `validate` (save, import, rollback). Refuse only a new entry: lists stored above the cap keep working and can be edited or shortened. The dashboard shows "N of cap" from the schema (`cap`), not a UI copy.
