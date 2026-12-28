# A typed value was cut, changed or overflowed

When: A command or form reads a word, an id, a duration or a date.
Do: Use the shared parsers (`duration::MAX_SECS`, `word_after`) and checked time maths. Keep free text as typed. An option with a server setting stays `None` until the setting is read.
Why: Each command had its own reading.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: moderation, other modules.

## Cases

### `/warn` gave 1 point, the chat command the server's base points.

The slash parser filled a missing `points` with 1, while `t!warn`, confirmations, reports and automod use `misc.warn_base_points` (default 5). *Avoid:* an optional value that has a server setting stays `None` until the call site reads the setting.

### A far date crashed the next-run math.

`NaiveDate` parses a year like `+262142`, and `local + Duration` panics on overflow, reachable by any Viewer through the preview route. *Avoid:* limit typed dates to a sane range when parsing, and use `checked_add_signed` in time math on user input.

### A huge duration wrapped negative.

`duration::parse` took any i64, so `/ban duration:106751991167300d` made `now + d` wrap and the ban ended at once. *Avoid:* the shared parser caps every duration at a year (`duration::MAX_SECS`, the filter action duration's cap; the 28-day timeout cap would refuse the renewed long timeouts), and `too_long` lets each caller say so (`duration::TOO_LONG`) instead of reading the word as a name. A lock keeps its own 30-day cap. Refusals also name the missing permit ("you lack the lockdown permit"), and the ticket blacklist refuses role and channel mentions (`user_ids`).

### A strict filter word with punctuation never matched.

`a$$` or `self-harm` was compared with tokens cut at every mark, so no token could be equal. *Avoid:* a typed word with punctuation is compared with the text cut at spaces only (`filters::word_hits`). Test: `a_strict_word_with_punctuation_matches_as_typed`.

### A timeout with the server default length had no duration in its case and mod log.

Only the DM got the default; case and log got the typed `?t`, which was None. *Avoid:* `apply_dm` sets `duration_s` to the real timeout length once, for the DM, case and log.

### Parsed words lost their typed form or their limit.

`note remove 12345m` was read as a duration and `012345` as 12345, so those note ids could not be removed. `sanitize` could cure a 32-character name to more than 32 (㎏ -> kg), which Discord refuses. `COMMAND -h` sent a help embed with no cooldown for members without a permit. *Avoid:* an id that is free text takes the raw word (`modcmds::word_after`); cut a cured name to 32 characters after curing; every reply path for members without a permit passes `cooled_down`.
