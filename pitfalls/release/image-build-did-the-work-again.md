# An image build repeated work or never used its cache

When: You change the Dockerfile, a build cache, or a file that a build includes.
Do: Copy manifests and `vendor/` first. Builds that share a cache run on one CPU type and wait for the cache job. A file from outside the page folder is copied in the Dockerfile and listed in `IMAGE_PATHS`.
Why: The build was tested where the cache or the file was there by chance.
Check: `tools/ui-inputs.mjs` lists the web app's own inputs; the CI job `image-build` builds on a branch that changes a path in `IMAGE_PATHS`.
Seen: CI and release.

## Cases

### A Dockerfile change was first built on the join.

`image-build` ran on a tag, a join and `main`, so a work branch that changed the Dockerfile or a file it copies got no image build before its join. *Avoid:* `image-build` also runs on a branch push that changes a path in `IMAGE_PATHS` (the `changes` job of `ci.yml`). A new file that the Dockerfile copies goes into `IMAGE_PATHS` in the same change. *Check:* the branch run shows `image-build` when such a path changed.

### Each release compiled every Rust library again.

The builder stage started with `COPY . .`, so any code change threw away the layer with the compiled libraries, and each image build took 8 to 10 minutes. *Avoid:* the Dockerfile copies only the manifests, the lock file and `vendor/` first, builds the libraries against empty stand-in crates, and then deletes every `brim*` artifact before the real code is copied, so no stand-in output can reach an image. A new workspace crate needs its own `COPY crates/<name>/Cargo.toml` line and a stand-in in that step; without it the build stops with a manifest error.

### Kept image tags could not be pulled.

Each build pushed an index plus an untagged attestation manifest (3 package versions), and the cleanup keeps the newest 10 versions by date, so it deleted the image manifest under a tag it kept: `tommybot-bot:0d89861` returned 404 for its image while the tag still showed. *Avoid:* `images.yml` builds with `provenance: false` (one manifest, one version per build), the signed provenance goes to GitHub's attestation store (`attest-build-provenance`, not pushed to the package), and `imagetools create --prefer-index=false` so `:latest` is the same manifest as the sha tag. Before relying on an old tag, pull it or HEAD its manifest, not only the tag list.

### The dashboard image failed to build: a file outside the page's folder was missing

Commit 10d7831 made the page include `crates/core/src/push/merge.rs` through `#[path]` (`crates/dashboard/ui/src/main.rs`). The Dockerfile `ui` stage copies only `crates/dashboard/ui` and `assets`, so trunk stopped with "couldn't find file" and release v2.0.0 had no dashboard image. Every check passed, because `dashboard-ui`, e2e and the local runs build in the whole tree, and no check built the image. *Avoid:* a file that the page includes from outside `crates/dashboard/ui` (`#[path]`, `include_str!`, `include_bytes!`; test-only ones do not count) is also copied in the `ui` stage at its own path. The CI job `image-ui` builds that stage without a push, on a release tag, a `join/*` push and on request, so it fails before the release. The `builder` stage copies the whole tree and needs nothing.

### The early image build ran beside the real one and saved nothing.

CI on the tag ended in 7 minutes, the Image cache builds in 8 to 11.5, so Images started while the cache was still empty and compiled everything again. *Avoid:* each Images build job first waits (at most 20 minutes, and only waits) for the Image cache build job of the same release and target to end. The gate decides before that step; the wait never changes what is published.

### The image check on a join branch never used the build cache.

The `image-build` jobs ran on amd64 runners, but the only cache they read was written by the release builds on arm64 runners, so every layer missed. Each of the bot, dashboard and mcp jobs also built the whole builder stage on its own, and `image-ui` built the web app stage a second time. A join waited 17 to 20 minutes for these builds. *Avoid:* an image build that reads a cache runs on the same CPU type as the builds that write it, and the images that share a stage build in one job. Only main's scope is visible to every branch, so a push to `main` writes the cache (`image-build`, `e2e-cache` in `ci.yml`); a cache saved on a branch helps only that branch.
