# Sourced by scripts/updater.sh and scripts/verify-release.sh: one check of the signed build record
# (attestation) that GitHub holds for an image. POSIX sh; needs wget or curl, base64, grep, sed and gh.
#
# signed NAME DIGEST DIR: succeeds only when
#  1. GitHub's list for DIGEST holds a record whose statement names image NAME, that digest, and the
#     Images workflow on main of this repository, and
#  2. the Sigstore signature of that record is valid: gh checks the certificate chain, the log entry and
#     the signature against Sigstore's trusted root, that the signer is that workflow on refs/heads/main
#     of this repository, and that the image has that digest.
# DIR is an empty working folder. On failure it prints the reason and returns 1. A download that fails,
# an answer that is not as expected and a gh that cannot run all count as failed, never as verified.
BRIM_REPO=${BRIM_REPO:-thomkr01/Brim}
ATTEST=${ATTEST_URL:-https://api.github.com/repos/$BRIM_REPO/attestations}
GH=${GH_BIN:-gh}

# fetch URL FILE
fetch() {
  if command -v curl > /dev/null 2>&1; then
    curl -fsS --max-time 30 -A brim-verify -o "$2" "$1"
  else
    wget -q -T 30 -U brim-verify -O "$2" "$1"
  fi
}

# bundles LIST: one record's bundle per line (JSON lines), the form gh reads. GitHub gives the list as one
# line: {"attestations":[{"repository_id":..,"bundle_url":"..","bundle":{..}},{..}]}. A shape this does not
# understand gives a line gh cannot read, so the check fails; it never passes.
bundles() {
  sed -e 's/^{"attestations":\[//' -e 's/]}[[:space:]]*$//' -e 's/},{"repository_id"/}\
{"repository_id"/g' "$1" | sed -n 's/^.*"bundle":\({.*}\)}$/\1/p'
}

# names LIST NAME HEX: the records of LIST whose statement names image NAME with digest HEX (64 hex
# digits) and the Images workflow on main of this repository, as JSON lines. The statement is the
# compact JSON that GitHub's attest action writes, so fixed text is matched.
names() {
  bundles "$1" | while IFS= read -r line || [ -n "$line" ]; do
    p=$(printf '%s' "$line" | grep -o '"payload":"[A-Za-z0-9+/=]*"' | head -n 1 | cut -d'"' -f4)
    [ -n "$p" ] || continue
    s=$(printf '%s' "$p" | base64 -d 2> /dev/null) || continue
    printf '%s' "$s" | grep -qF "\"subject\":[{\"name\":\"$2\",\"digest\":{\"sha256\":\"$3\"}}]" || continue
    printf '%s' "$s" | grep -qF "\"externalParameters\":{\"workflow\":{\"ref\":\"refs/heads/main\",\"repository\":\"https://github.com/$BRIM_REPO\",\"path\":\".github/workflows/images.yml\"}}" || continue
    printf '%s\n' "$line"
  done
}

signed() {
  printf '%s\n' "$2" | grep -Eqx 'sha256:[0-9a-f]{64}' || { echo "the digest is not a sha256 digest"; return 1; }
  fetch "$ATTEST/$2" "$3/list.json" 2> /dev/null || { echo "GitHub did not answer or holds no signed build record for it"; return 1; }
  names "$3/list.json" "$1" "${2#sha256:}" > "$3/records.jsonl"
  [ -s "$3/records.jsonl" ] || { echo "GitHub holds no signed build record from the Images workflow on main for it"; return 1; }
  # No token and no account: the record is given with --bundle, so gh asks GitHub for nothing.
  # --signer-workflow with --source-ref: the signing certificate names this workflow on this ref.
  HOME="$3" GH_PROMPT_DISABLED=1 GH_NO_UPDATE_NOTIFIER=1 GH_TOKEN= GITHUB_TOKEN= "$GH" attestation verify "${VERIFY_SUBJECT:-oci://$1@$2}" \
    --bundle "$3/records.jsonl" --repo "$BRIM_REPO" \
    --signer-workflow "$BRIM_REPO/.github/workflows/images.yml" --source-ref refs/heads/main \
    --predicate-type https://slsa.dev/provenance/v1 > /dev/null 2> "$3/gh.err" \
    || { echo "the signature of the build record is not valid: $(tail -c 200 "$3/gh.err" | tr '\n' ' ')"; return 1; }
}
