# A new Rust arrived by itself and turned finished work red

The CI jobs installed `stable`, while the images used a fixed Rust. On the day of a new release, clippy failed on a line that no one had changed.

*Avoid:* `rust-toolchain.toml` names the one Rust version. Every CI job reads it, and the Dockerfile names the same one. Move both in one change, with the fixes the new version asks for.

*Check:* `node tools/rust-check.mjs` in CI job `check`.
