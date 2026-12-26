# A page loaded something from another host, or the build grew

When: You add a font, script, style or build option to the web app.
Do: Put the file in `assets/`. Keep `data-wasm-opt` and `opt-level` in the build files.
Why: It works without a word, and people pay for it.
Check: none for the whole kind, because each test covers one case. The cases name their tests.
Seen: web app.

## Cases

### The dashboard font came from Google

`index.html` loaded Poppins from fonts.googleapis.com, sending every visitor's IP to Google, while PRIVACY.md says nothing goes to third parties.
*Avoid:* the UI loads nothing from another host: fonts, scripts and styles are files under `assets/` that Trunk copies into `dist` (`assets/fonts`, with its licence). The only exception is Cloudflare Turnstile on the verification page, which PRIVACY.md names.

### The published dashboard wasm was 37.7 MB because trunk skipped wasm-opt.

`index.html` had no `<link data-trunk rel="rust" ...>`, so trunk builds a default app with wasm-opt off (`new_default` in trunk's `pipelines/rust`). *Avoid:* the `rust` link stays in `index.html` with `data-wasm-opt`, and `[profile.release]` in `ui/Cargo.toml` stays on `opt-level = "z"`, `lto = "fat"`, `codegen-units = 1`. The built wasm is 3.2 MB (1.2 MB gzip, 0.87 MB brotli); check `dist/*_bg.wasm` after a build: a build near 30 MB again lost the link.
