# Build with `docker compose build`. Pick the image with --target: bot, dashboard, mcp or updater.
# Base images are pinned by digest, so a re-pushed tag cannot change a build; Dependabot proposes new digests.

FROM rust:1.101.0-bookworm@sha256:2c873f08f668851095c2df73442a1a3097ba696d5a3ad46b05b52b69cf6b2e19 AS builder
WORKDIR /src
# The libraries first, in their own layer: it is built again only when a manifest, the lock file or
# a vendored crate changes. Empty stand-ins take the place of Brim's own code for this step.
COPY Cargo.toml Cargo.lock ./
COPY vendor vendor
COPY crates/antinuke/Cargo.toml crates/antinuke/
COPY crates/automod/Cargo.toml crates/automod/
COPY crates/bot/Cargo.toml crates/bot/
COPY crates/core/Cargo.toml crates/core/
COPY crates/dashboard/Cargo.toml crates/dashboard/
COPY crates/logging/Cargo.toml crates/logging/
COPY crates/mcp/Cargo.toml crates/mcp/
RUN for c in antinuke automod core logging mcp; do mkdir -p crates/$c/src && : > crates/$c/src/lib.rs; done \
 && for c in bot dashboard mcp; do mkdir -p crates/$c/src && echo 'fn main() {}' > crates/$c/src/main.rs; done \
 && cargo build --release --locked -p brim -p brim-dashboard -p brim-mcp \
 && rm -rf crates/*/src target/release/.fingerprint/brim* target/release/build/brim* target/release/deps/*brim*
COPY . .
# Every Brim crate is built from the real code: the stand-ins left nothing of theirs behind.
RUN cargo build --release --locked -p brim -p brim-dashboard -p brim-mcp

FROM rust:1.101.0-bookworm@sha256:2c873f08f668851095c2df73442a1a3097ba696d5a3ad46b05b52b69cf6b2e19 AS ui
RUN rustup target add wasm32-unknown-unknown \
 && cargo install trunk --version 0.21.14 --locked
WORKDIR /src/crates/dashboard/ui
# Trunk's prebuilt wasm-bindgen needs glibc 2.38 on arm64 (bookworm has 2.36), so build the CLI that matches the locked crate.
# Only the lock file comes first, so this layer is built again only when the wasm-bindgen version changes.
COPY crates/dashboard/ui/Cargo.lock ./
RUN v=$(awk '$0 == "name = \"wasm-bindgen\"" { getline; gsub(/"/, "", $3); print $3 }' Cargo.lock) \
 && echo "$v" | grep -Eqx '[0-9]+\.[0-9]+\.[0-9]+' && cargo install wasm-bindgen-cli --locked --version "$v"
COPY assets /src/assets
# The page includes this one file of the core crate through #[path] (ui/src/main.rs), so it sits at its own path.
COPY crates/core/src/push/merge.rs /src/crates/core/src/push/merge.rs
COPY crates/dashboard/ui ./
# The UI's Cargo.lock is committed: `cargo fetch --locked` fails if it is out of date instead of
# picking new upstream versions.
RUN cargo fetch --locked \
 && trunk build --release

FROM debian:bookworm-20261218-slim@sha256:8fc23199a66929a35c183c2592c022cd5a99f07fd512fc0e1b9cee4b7329fe2c AS base
RUN apt-get update \
 && apt-get install -y --no-install-recommends ca-certificates \
 && rm -rf /var/lib/apt/lists/*
ENV RUST_LOG=info
WORKDIR /app
# The commit the image was built from; the dashboard compares it with the newest build.
ARG GIT_SHA=dev
LABEL org.opencontainers.image.revision=$GIT_SHA
ENV BRIM_SHA=$GIT_SHA
# The release (v1.2.3), set only by the Images workflow: the updater installs nothing without it.
ARG VERSION=
LABEL org.opencontainers.image.version=$VERSION
# Bot, dashboard and MCP server run as this plain user, not root. /logs is its own, so a new log volume
# takes that owner (docker-compose.yml `applogs`).
RUN groupadd --system --gid 10001 brim \
 && useradd --system --uid 10001 --gid brim --home-dir /app --shell /usr/sbin/nologin brim \
 && mkdir /logs && chown brim:brim /logs
USER 10001:10001

FROM base AS bot
# `brim migrate` exists in this image: the updater runs that step only for an image with this label.
LABEL org.brim.migrate="1"
COPY --from=builder /src/target/release/brim /usr/local/bin/brim
CMD ["brim"]

FROM base AS dashboard
COPY --from=builder /src/target/release/brim-dashboard /usr/local/bin/brim-dashboard
COPY --from=ui /src/crates/dashboard/ui/dist /app/ui/dist
# The updater installs only dashboards that queue approved builds (by digest), see scripts/updater.sh.
# Both labels: an updater from before the rename to Brim reads only the old one.
LABEL org.brim.update=digest org.tommybot.update=digest
ENV DASHBOARD_DIST=/app/ui/dist BIND=0.0.0.0:8080
EXPOSE 8080
CMD ["brim-dashboard"]

FROM base AS mcp
COPY --from=builder /src/target/release/brim-mcp /usr/local/bin/brim-mcp
EXPOSE 8090
CMD ["brim-mcp"]

# Its own stage so Dependabot (which reads FROM lines only) proposes new digests.
FROM docker:29.10.2-cli@sha256:cc8dfc3346c62e18fef4a763004e6a4a09edbe23c2796b5a531bc416fea27439 AS dockercli

# psql and the libraries it loads, copied out of the official Postgres image (the same pinned image the
# updater used to be built on), so the updater is plain Alpine plus these files and no package is installed.
FROM postgres:19-alpine3.25@sha256:6b82e2d3451fb17269ec8993e3aaad8e02f8d729c8c207a0a3cb83a3e938b6b8 AS pgclient

# The GitHub CLI, which checks the Sigstore signature of a build record (scripts/attest.sh). Pinned by
# the checksum in scripts/verifier.pin: the download fails the build when it differs.
FROM alpine:3.25@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e AS ghcli
COPY scripts/verifier.pin /verifier.pin
RUN . /verifier.pin \
 && case "$(uname -m)" in aarch64) a=arm64; s=$GH_SHA256_ARM64 ;; x86_64) a=amd64; s=$GH_SHA256_AMD64 ;; *) exit 1 ;; esac \
 && wget -q -O /gh.tgz "https://github.com/cli/cli/releases/download/v${GH_VERSION}/gh_${GH_VERSION}_linux_${a}.tar.gz" \
 && echo "$s  /gh.tgz" | sha256sum -c - \
 && tar -xzf /gh.tgz -C /tmp \
 && mv "/tmp/gh_${GH_VERSION}_linux_${a}/bin/gh" /gh

# age, which encrypts the database dump the updater makes before an update. Built from its source: the Go
# module checksum database pins exactly this version's code.
FROM golang:1.27.5-alpine@sha256:8a75a689dd0c842764e6df05ff6d8a06fd2c2824f3668352f747bef28e6b39fa AS agebuild
RUN CGO_ENABLED=0 GOFLAGS=-trimpath GOBIN=/out go install filippo.io/age/cmd/age@v1.3.2

# Carries out updates started from the dashboard; see scripts/updater.sh.
# psql from the Postgres image, the Docker CLI and compose plugin from Docker's. git and bash are the two
# packages, from Alpine's signed repository at build time: git moves the server folder to a release,
# bash runs the daily backup scripts (scripts/backup.sh).
# Same Alpine release as the Postgres image, so the copied libraries match the C library. The pgclient
# tag names that release, and tests/updater-images.sh compares the two.
FROM alpine:3.25@sha256:deacde40308b959536d03736c06b3d40e090189155a25fe244ec5c606cf9dc2e AS updater
RUN apk add --no-cache 'git~2.56' 'bash~5.3'
COPY --from=pgclient /usr/local/bin/psql /usr/local/bin/psql
COPY --from=pgclient /usr/local/lib/libpq.so.5* /usr/local/lib/
COPY --from=pgclient /usr/lib/libedit.so.0* /usr/lib/libncursesw.so.6* /usr/lib/libgssapi_krb5.so.2* \
  /usr/lib/libkrb5.so.3* /usr/lib/libk5crypto.so.3* /usr/lib/libcom_err.so.2* /usr/lib/libkrb5support.so.0* \
  /usr/lib/libkeyutils.so.1* /usr/lib/libldap.so.2* /usr/lib/liblber.so.2* /usr/lib/libsasl2.so.3* /usr/lib/
COPY --from=dockercli /usr/local/bin/docker /usr/local/bin/docker
COPY --from=dockercli /usr/local/libexec/docker/cli-plugins/docker-compose /usr/local/libexec/docker/cli-plugins/docker-compose
COPY --from=ghcli /gh /usr/local/bin/gh
COPY --from=agebuild /out/age /usr/local/bin/age
COPY scripts/attest.sh /usr/local/lib/attest.sh
COPY scripts/env-keys.sh /usr/local/lib/env-keys.sh
COPY scripts/updater.sh /usr/local/bin/updater
COPY scripts/updater-swap.sh /usr/local/bin/updater-swap
# Reported in its heartbeat: the dashboard warns when the updater is older than the newest build.
ARG GIT_SHA=dev
LABEL org.opencontainers.image.revision=$GIT_SHA
ENV BRIM_SHA=$GIT_SHA
ARG VERSION=
LABEL org.opencontainers.image.version=$VERSION
ENTRYPOINT ["updater"]
