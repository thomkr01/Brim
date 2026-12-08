#!/bin/sh
# Tests scripts/attest.sh (the check of a signed build record) with the real record of release v1.7.9 of
# the bot image: tests/verify/list.json is GitHub's list for it, manifest.json the image manifest whose
# sha256 is the digest the record names. Needs gh (preinstalled on GitHub's runners) and network for
# Sigstore's trusted root. Run from the repository root.
set -u
here=tests/verify
hex=$(sha256sum "$here/manifest.json" | cut -d' ' -f1)
name=ghcr.io/thomkr01/brim-bot
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
mkdir "$tmp/ok"
cp "$here/list.json" "$tmp/ok/sha256:$hex"
bad=0
# check <label> <expect: pass|fail> <name> <digest> <dir of the list> [env...]
check() {
  label=$1 want=$2 n=$3 d=$4 dir=$5
  shift 5
  w=$(mktemp -d "$tmp/w.XXXXXX")
  out=$(env "$@" ATTEST_URL="file://$dir" VERIFY_SUBJECT="$PWD/$here/manifest.json" sh -c '. scripts/attest.sh; signed "$1" "$2" "$3"' sh "$n" "$d" "$w" 2>&1)
  rc=$?
  got=pass; [ "$rc" -eq 0 ] || got=fail
  if [ "$got" = "$want" ]; then echo "ok: $label"; else echo "FAIL: $label (wanted $want): $out"; bad=1; fi
}

check "good record" pass "$name" "sha256:$hex" "$tmp/ok"
check "another image name" fail ghcr.io/thomkr01/brim-dashboard "sha256:$hex" "$tmp/ok"
check "another repository" fail "$name" "sha256:$hex" "$tmp/ok" BRIM_REPO=thomkr01/other
check "no gh" fail "$name" "sha256:$hex" "$tmp/ok" GH_BIN=/nonexistent
check "no record for the digest" fail "$name" "sha256:$(printf 'a%.0s' $(seq 64))" "$tmp/ok"
check "digest in a wrong form" fail "$name" "sha256:xyz" "$tmp/ok"
check "list not served" fail "$name" "sha256:$hex" "$tmp/none"

# The statement is untouched, so the name check passes: only the signature can refuse these.
mkdir "$tmp/sig"
sed 's/"sig":"\(.\)/"sig":"Z/;s/"signature":"\(.\)/"signature":"Z/' "$here/list.json" > "$tmp/sig/sha256:$hex"
cmp -s "$here/list.json" "$tmp/sig/sha256:$hex" && { echo "FAIL: test setup did not change the signature"; bad=1; }
check "changed signature" fail "$name" "sha256:$hex" "$tmp/sig"
# The record is good but the image is another: gh compares the digest of the file with the record.
cp "$here/manifest.json" "$tmp/m2.json"; echo " " >> "$tmp/m2.json"
w=$(mktemp -d "$tmp/w.XXXXXX")
if env ATTEST_URL="file://$tmp/ok" VERIFY_SUBJECT="$tmp/m2.json" sh -c '. scripts/attest.sh; signed "$1" "$2" "$3"' sh "$name" "sha256:$hex" "$w" > /dev/null 2>&1; then
  echo "FAIL: record accepted for other bytes"; bad=1
else echo "ok: record refused for other bytes"; fi
[ "$bad" -eq 0 ] && echo PASS
exit "$bad"
