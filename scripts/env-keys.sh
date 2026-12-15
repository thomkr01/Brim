# Sourced by scripts/updater.sh and scripts/verify-release.sh. POSIX sh.
#
# new_keys DIR: for each name in DIR/scripts/random-keys.txt that has no value in DIR/.env, writes
# NAME=<64 hex digits from /dev/urandom, the kernel's secure random source> into DIR/.env. A key that
# has a value is never changed. The file keeps its owner and mode. Prints the names it made, never a
# value. Returns 1 when it cannot make or write a key.
new_keys() {
  env=$1/.env list=$1/scripts/random-keys.txt
  [ -f "$list" ] && [ -f "$env" ] || return 0
  while read -r name; do
    case $name in '' | '#'*) continue ;; esac
    printf '%s\n' "$name" | grep -Eqx '[A-Z][A-Z0-9_]*' || continue
    grep -Eq "^$name=." "$env" && continue
    key=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
    [ ${#key} -eq 64 ] || return 1
    # An empty NAME= line goes; the new line goes at the end. The new file gets the owner and mode of
    # the old one and then takes its place in one step, so .env is never half written.
    if ! (umask 077 && { grep -Ev "^$name=\$" "$env"; printf '%s=%s\n' "$name" "$key"; } > "$env.new") \
      || ! chmod "$(stat -c '%a' "$env")" "$env.new" \
      || [ "$(wc -c < "$env.new")" -le "$(wc -c < "$env")" ]; then
      rm -f "$env.new"
      return 1
    fi
    # As root (the updater) the file goes back to the folder's owner; as that owner this changes nothing.
    chown "$(stat -c '%u:%g' "$env")" "$env.new" 2> /dev/null
    mv -f "$env.new" "$env" || { rm -f "$env.new"; return 1; }
    echo "$name"
  done < "$list"
}
