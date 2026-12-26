# A new rule or range did not fit values that were already saved

When: You add a range, a check or a new meaning to a setting that servers already saved.
Do: Choose the range so that old values stay as they work now. Clamp on read and on rollback, and show it. Drop only the bad value, never the section.
Why: The new code was tried with new values only.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: dashboard server, tickets.

## Cases

### A lower limit makes old values look broken.

Auto slowmode's maximum dropped from 6 hours to 2 minutes. A server with an older 21600 got the Overview warning "Settings outside their range" (which says 0 switches the protection off), although the bot reads that card clamped and the value works at 120. *Avoid:* `limits::stored_outside` marks values the bot clamps on read (`CLAMPED_ON_READ`) with `(used as N)`. When a card gets a `clamped` on read, add its prefix there; when a range shrinks, check what Overview and the form say about older values.

### A new range clamped stored values the old code allowed, and the dashboard named the wrong used value.

The first webhook multiplier range was 1-10, so a stored 0.5 (allowed by `heat_ok`) read as 1.0. `verification.time_limit_ms` and `filters.nsfw_threshold` are clamped on read but were not in `limits::CLAMPED_ON_READ`, so `stored_outside` showed a stored 5000 without "(used as 10000)". *Avoid:* a range's lower end is not above the lowest value the old validation took; a path clamped on read goes into `CLAMPED_ON_READ`.

### A new text field's default reached servers that never chose it.

Giving `tickets.panel_text` the new default through serde would add that text on top of the own panels of every server whose config has no such key, including restored versions and imports. *Avoid:* a new field that changes what members see defaults to "nothing new" when missing; the new default is written together with the default it belongs to (`save_id` writes it with the default panel), and a migration moves only rows that are exactly the old default.

### A range check refused a whole rollback.

Rollback ran the save's `limits::check`, so one old value outside today's range (`joinraid.count` 800) blocked the rollback a cleanup after a hacked admin needs. *Avoid:* a rollback calls `limits::clamp` first (moves a number to the nearest end of its range, returns `section.path: old -> new`); the rollback logs and returns those (`clamped`, shown in the toast). Saves and imports still refuse, so a user typing a value learns the range. A non-number is still refused.

### A stored prefix with a space fell back to `t!`.

Reading any prefix that failed `prefix_ok` as `t!` broke a stored `"tb "`, which works (the bot strips it and splits the rest by whitespace); the API also refused it on every save of the section. *Avoid:* only a blank stored prefix reads as `t!`; `api::validate` checks the prefix only when it changed.

### An empty number box meant "off".

The Join Raid ID flag was off when its minimum was saved empty, but on at 4 when the page was never saved, so the page showed "Off" while Brim ran it. A word blacklist card saved without an action used the strike system, while the page and a never-saved card warned. Root cause: one value carried two meanings (off, and the default). *Avoid:* a feature that can be off gets its own switch; its number box is then empty = default. A reader of an old shape keeps what the server ran (`RaidCfg::id_min`, migration 4322 writes the switch off where the minimum was saved empty). Check: `an_empty_field_is_what_the_bot_runs_with_nothing_saved` has no exceptions.

### One bad value switched a whole module off, and some numbers had no range.

The bot read each config section in one piece: one value of the wrong type (`antinuke.enabled: "yes"`, a raw JSON edit, an old version) made the whole section run on its defaults, and most defaults are off, Anti-nuke too. Twelve number settings had no lowest or highest value, so `joinraid.id_margin_ms` at the largest integer overflowed `farm_ids` (`margin + size - 1`), and the dashboard duration box turns a typed "inf" into that number. The root cause: a check at one save path, with the reader trusting what is stored. *Avoid:* the bot's `section` read drops only the bad value (path from `serde_path_to_error`) and keeps the rest; `GuildCfg::parse` reads every number outside its range at the nearest end (`limits::clamp_stored`, never weaker than the strictest allowed value), and a flattened struct (verification) is searched key by key; the job `config_ranges` (`settings::fix_ranges`) writes the moved values to the database once, so no old value waits for the owner (this replaces `CLAMPED_ON_READ`, `stored_outside` and the Overview row "Settings outside their range", all removed); every range lives in `crates/core/src/limits.rs`, which the form, `fix_values`, imports, rollbacks, bot commands, `settings::save_with` and `store::commit` all read. A new number field needs a range there (test `every_number_field_has_a_range`). JSON and jsonb cannot hold NaN or infinity; a float parsed from text must be checked with `is_finite` (bot settings, Discord rate limit headers already do), and a compare with a float must fail closed on NaN.
