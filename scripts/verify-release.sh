#!/bin/sh
# Installs the newest published release on the server, and only after checking it:
#   cd ~/brim && scripts/verify-release.sh && docker compose up -d --pull never
# It needs only sh, git, curl, tar, sha256sum, base64 and docker. Nothing is moved until every check has passed:
#  1. The newest release (a tag vX.Y.Z) is read from GitHub.
#  2. For each of the four images, the registry gives the digest (sha256) of that release, and GitHub
#     must hold the signed build record (attestation) that the Images workflow on main of this
#     repository made for exactly that digest, with a valid Sigstore signature. scripts/attest.sh does
#     this check, and the updater runs the same file. The GitHub CLI it needs is downloaded for the
#     run and checked against the checksum in scripts/verifier.pin.
#  3. The images are pulled by that digest. The version label and the commit label of each image must
#     name the release and the commit of its tag.
#  4. Only then the files of the repository (docker-compose.yml, scripts) move to that tag, and
#     :latest points at the verified images, which `docker compose up -d` uses.
# Any failed download, any answer that is not as expected, and any check that fails stop it at once.
set -eu

# Nothing from the caller's environment may change what is trusted.
unset VERIFY_SUBJECT ATTEST_URL VERIFY_API_URL GH_BIN BRIM_REPO
. "$(dirname "$0")/attest.sh"
. "$(dirname "$0")/verifier.pin"
REPO=$BRIM_REPO
REPO_OWNER=${REPO%%/*}
PKG=ghcr.io/$REPO_OWNER
IMAGES="bot dashboard updater mcp"
API=${VERIFY_API_URL:-https://api.github.com}

fail() {
  echo "Stopped: $1" >&2
  echo "Nothing was changed on the server (images pulled so far stay unused)." >&2
  exit 1
}

# get URL [extra curl args]: the body on stdout; any error stops the script.
get() {
  curl -fsS --proto '=https' --proto-redir '=https' --tlsv1.2 --max-time 30 -A brim-verify-release "$@"
}

# The GitHub CLI of scripts/verifier.pin, downloaded into $1 and checked against its checksum. A gh that
# is already installed is not used: it is not pinned.
pinned_gh() {
  case $(uname -m) in
    aarch64 | arm64) a=arm64 sum=$GH_SHA256_ARM64 ;;
    x86_64 | amd64) a=amd64 sum=$GH_SHA256_AMD64 ;;
    *) fail "no pinned GitHub CLI for the processor $(uname -m)." ;;
  esac
  get -L "https://github.com/cli/cli/releases/download/v$GH_VERSION/gh_${GH_VERSION}_linux_$a.tar.gz" > "$1/gh.tgz" || fail "could not download the GitHub CLI."
  [ "$(sha256sum "$1/gh.tgz" | cut -d' ' -f1)" = "$sum" ] || fail "the GitHub CLI download does not match its checksum."
  tar -xzf "$1/gh.tgz" -C "$1" || fail "could not unpack the GitHub CLI."
  GH_BIN="$1/gh_${GH_VERSION}_linux_$a/bin/gh"
  [ -x "$GH_BIN" ] || fail "the GitHub CLI is not in its download."
}

main() {
  cd "$(dirname "$0")/.."
  case $(git remote get-url origin 2> /dev/null || true) in
    "https://github.com/$REPO" | "https://github.com/$REPO.git" | "git@github.com:$REPO.git") ;;
    *) fail "this folder is not a clone of github.com/$REPO. The check names that repository and its images only. A fork must change BRIM_REPO in scripts/attest.sh to its own repository." ;;
  esac
  if grep -Eq '^(BRIM|TOMMYBOT)_TAG=.' .env 2> /dev/null; then
    fail "BRIM_TAG is set in .env, so the server runs a pinned version. Remove that line first."
  fi
  tmp=$(mktemp -d) || fail "no temporary folder."
  trap 'rm -rf "$tmp"' EXIT
  pinned_gh "$tmp"

  get "$API/repos/$REPO/releases/latest" > "$tmp/release.json" || fail "GitHub did not answer for the newest release."
  tag=$(grep -o '"tag_name": *"[^"]*"' "$tmp/release.json" | head -n 1 | cut -d'"' -f4)
  printf '%s\n' "$tag" | grep -Eqx 'v[0-9]+\.[0-9]+\.[0-9]+' || fail "GitHub gave no release version (got: '$(printf '%s' "$tag" | head -c 40)')."
  echo "Newest release: $tag"

  git fetch -q --force --tags origin || fail "git could not fetch the tags."
  commit=$(git rev-parse -q --verify "refs/tags/$tag^{commit}") || fail "the tag $tag is not in the repository."
  printf '%s\n' "$commit" | grep -Eqx '[0-9a-f]{40}' || fail "the tag $tag gave no commit."

  # Never back to an older release than the files of this folder (a release made on an old tag).
  cur=$(git describe --tags --abbrev=0 --match 'v[0-9]*' HEAD 2> /dev/null || true)
  if [ -n "$cur" ] && [ "$(printf '%s\n%s\n' "$cur" "$tag" | sort -V | tail -n 1)" != "$tag" ]; then
    fail "the newest release on GitHub is $tag, older than $cur that this folder has. To go back, use Install on the Update page."
  fi

  : > "$tmp/digests"
  for img in $IMAGES; do
    token=$(get "https://ghcr.io/token?scope=repository:$REPO_OWNER/brim-$img:pull" | sed -n 's/.*"token":"\([A-Za-z0-9._~+/=-]*\)".*/\1/p') || token=
    [ -n "$token" ] || fail "the image registry gave no access for brim-$img."
    get -I -H "Authorization: Bearer $token" \
      -H "Accept: application/vnd.oci.image.manifest.v1+json, application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.v2+json" \
      "https://ghcr.io/v2/$REPO_OWNER/brim-$img/manifests/$tag" > "$tmp/head" || fail "the registry holds no $img image for $tag."
    digest=$(grep -i '^docker-content-digest:' "$tmp/head" | head -n 1 | tr -d '\r' | sed 's/^[^:]*: *//')
    printf '%s\n' "$digest" | grep -Eqx 'sha256:[0-9a-f]{64}' || fail "the registry gave no digest for $img $tag."
    mkdir "$tmp/$img"
    why=$(signed "$PKG/brim-$img" "$digest" "$tmp/$img") || fail "the $img image of $tag is not installed: $why."
    echo "$img $digest" >> "$tmp/digests"
    echo "Signed: $img $digest"
  done

  while read -r img digest; do
    docker pull -q "$PKG/brim-$img@$digest" > /dev/null || fail "could not download the $img image."
    ref="$PKG/brim-$img@$digest"
    ver=$(docker image inspect -f '{{index .Config.Labels "org.opencontainers.image.version"}}' "$ref") || fail "could not read the $img image."
    rev=$(docker image inspect -f '{{index .Config.Labels "org.opencontainers.image.revision"}}' "$ref") || fail "could not read the $img image."
    [ "$ver" = "$tag" ] || fail "the $img image says it is version '$ver', not $tag."
    [ "$rev" = "$commit" ] || fail "the $img image was built from commit '$rev', but the tag $tag names $commit."
  done < "$tmp/digests"

  while read -r img digest; do
    docker tag "$PKG/brim-$img@$digest" "$PKG/brim-$img:latest"
  done < "$tmp/digests"
  git checkout -q --detach "$commit" || fail "git could not move to $tag. A file you changed may be in the way: look at 'git status'."
  # The random keys the release needs and .env lacks (scripts/random-keys.txt), as the updater makes them.
  if [ -f scripts/env-keys.sh ]; then
    . scripts/env-keys.sh
    made=$(new_keys . && host_paths . "$HOME") || { echo "Stopped: a new key could not be written to .env. Run this script again." >&2; exit 1; }
    [ -z "$made" ] || echo "Made the new keys in .env: $(echo $made)"
    # The backup folders, made here as you, so Docker does not make them for root.
    for k in BACKUP_DIR RCLONE_CONFIG_DIR; do
      d=$(env_get . $k)
      [ -z "$d" ] || mkdir -p "$d" || { echo "Stopped: could not make the folder $d. Run this script again." >&2; exit 1; }
    done
  fi
  # The images of others (Postgres, the tunnel) are pinned by digest in the compose file of the release:
  # fetch a new one by that digest, since `up --pull never` would stop on it.
  imgs=$(docker compose config --images) || { echo "Stopped: docker compose cannot read the compose file of $tag with this .env (see the line above). Fix .env, then run this script again." >&2; exit 1; }
  for ref in $(printf '%s\n' "$imgs" | grep '@sha256:' | grep -v "^$PKG/brim-"); do
    docker pull -q "$ref" > /dev/null || { echo "Stopped: could not download $ref. Run this script again." >&2; exit 1; }
  done
  echo "Checked and ready: $tag ($commit). Now run: docker compose up -d --pull never"
}

# Sourced by tests/verify-release.sh, which sets VERIFY_RELEASE_SOURCE to run only the functions.
# main is a function so the shell has read the whole file before git replaces it.
[ -n "${VERIFY_RELEASE_SOURCE:-}" ] || { main "$@"; exit; }
