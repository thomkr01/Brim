# An icon with a link passed the emoji check and failed the dashboard test

The new brim icon drew its cap shape once and used it again with `<use href="#...">`. `tools/emojis.mjs check` passed it, but `crates/dashboard/tests/icons.rs` refuses every `href` in an icon file, because the dashboard puts the icon text into the page with `inner_html`. The two checks had different lists, so the fault showed only in CI.

*Avoid:* an icon holds each shape in full; repeat a path instead of a reference to it.

*Check:* `tools/emojis.mjs check` now fails an icon that holds `href`, the same word the dashboard test refuses.
