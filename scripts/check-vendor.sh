#!/bin/sh
# Fails unless each crate in vendor/ is exactly the crates.io release in its .lock file plus its
# .patch file. On a twilight upgrade: update the version and checksum there, re-apply the change,
# and regenerate the patch (see the comments in Cargo.toml).
# `scripts/check-vendor.sh --write` writes each .patch from the crate as it is now.
set -eu
cd "$(dirname "$0")/.."
# A twilight bump that leaves vendor/ behind makes cargo drop the patch with only a warning.
! grep -q '^\[\[patch.unused\]\]' Cargo.lock || { echo "A crate in vendor/ is not used (patch.unused in Cargo.lock)."; exit 1; }
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
for dir in vendor/*/; do
  name=$(basename "$dir")
  lock=vendor/$name.lock
  [ -f "$lock" ] || { echo "$lock is missing."; exit 1; }
  grep -q "^$name = { path = \"vendor/$name\" }" Cargo.toml || { echo "Cargo.toml does not use vendor/$name."; exit 1; }
  ver=$(sed -n 's/^version = "\(.*\)"/\1/p' "$lock")
  sum=$(sed -n 's/^checksum = "\(.*\)"/\1/p' "$lock")
  [ -n "$ver" ] && [ -n "$sum" ] || { echo "No version or checksum in $lock."; exit 1; }
  grep -q "^version = \"$ver\"" "vendor/$name/Cargo.toml" || { echo "vendor/$name is not version $ver."; exit 1; }
  curl -sSfL -o "$tmp/c.crate" "https://static.crates.io/crates/$name/$name-$ver.crate"
  echo "$sum  $tmp/c.crate" | sha256sum -c --quiet
  tar xzf "$tmp/c.crate" -C "$tmp"
  up="$tmp/$name-$ver"
  # Files cargo adds to a published crate; the vendored copy leaves them out.
  rm -f "$up/.cargo_vcs_info.json" "$up/Cargo.lock" "$up/Cargo.toml.orig"
  if [ "${1:-}" = --write ]; then
    mkdir "$tmp/d" && mv "$up" "$tmp/d/a" && cp -r "vendor/$name" "$tmp/d/b"
    (cd "$tmp/d" && diff -ruN a b | sed -E 's/^((---|\+\+\+) [^\t]*)\t.*/\1/; /^diff -ruN /d') > "vendor/$name.patch"
    rm -rf "$tmp/d"
    continue
  fi
  patch -s -p1 -d "$up" < "vendor/$name.patch"
  diff -r "$up" "vendor/$name" || { echo "vendor/$name differs from $name $ver plus vendor/$name.patch."; exit 1; }
  echo "vendor/$name is $name $ver plus the recorded patch."
done
