# Sourced by scripts/updater.sh and scripts/verify-release.sh. POSIX sh.

# add_key DIR NAME VALUE: writes NAME=VALUE into DIR/.env when NAME has no value there. A key that has a
# value is never changed. An empty NAME= line goes; the new line goes at the end. The new file gets the
# owner and mode of the old one and then takes its place in one step, so .env is never half written.
# Prints NAME when it wrote it. Returns 1 when it cannot write.
add_key() {
  env=$1/.env
  grep -Eq "^$2=." "$env" && return 0
  if ! (umask 077 && { grep -Ev "^$2=\$" "$env"; printf '%s=%s\n' "$2" "$3"; } > "$env.new") \
    || ! chmod "$(stat -c '%a' "$env")" "$env.new" \
    || [ "$(wc -c < "$env.new")" -le "$(wc -c < "$env")" ]; then
    rm -f "$env.new"
    return 1
  fi
  # As root (the updater) the file goes back to the folder's owner; as that owner this changes nothing.
  chown "$(stat -c '%u:%g' "$env")" "$env.new" 2> /dev/null
  mv -f "$env.new" "$env" || { rm -f "$env.new"; return 1; }
  echo "$2"
}

# new_keys DIR: for each name in DIR/scripts/random-keys.txt that has no value in DIR/.env, writes
# NAME=<64 hex digits from /dev/urandom, the kernel's secure random source>. Prints the names it made,
# never a value. Returns 1 when it cannot make or write a key.
new_keys() {
  list=$1/scripts/random-keys.txt
  [ -f "$list" ] && [ -f "$1/.env" ] || return 0
  while read -r name; do
    case $name in '' | '#'*) continue ;; esac
    printf '%s\n' "$name" | grep -Eqx '[A-Z][A-Z0-9_]*' || continue
    key=$(od -An -N32 -tx1 /dev/urandom | tr -d ' \n')
    [ ${#key} -eq 64 ] || return 1
    add_key "$1" "$name" "$key" || return 1
  done < "$list"
}

# env_get DIR NAME: the value of NAME in DIR/.env (the last line), without quotes around it.
env_get() {
  grep -E "^$2=" "$1/.env" 2> /dev/null | tail -n 1 | cut -d= -f2- | sed -e 's/^"\(.*\)"$/\1/' -e "s/^'\(.*\)'$/\1/"
}

# host_paths DIR HOME: the folders of the daily backup as host paths, written into DIR/.env when
# missing: BACKUP_DIR (HOME/brim-backups) and RCLONE_CONFIG_DIR (HOME/.config/rclone), the defaults of
# scripts/backup.sh. The updater mounts them at the same paths (docker-compose.yml). HOME is the
# owner's home: $HOME on the server, the folder above the Brim folder in the updater. Prints the names
# it wrote.
host_paths() {
  [ -f "$1/.env" ] && [ -n "$2" ] || return 0
  add_key "$1" BACKUP_DIR "$2/brim-backups" && add_key "$1" RCLONE_CONFIG_DIR "$2/.config/rclone"
}

# own_images COMPOSE...: prints "service image" for every service of the compose file, in any profile,
# each with its own image only. `config --images SERVICE` is not used for this: it also prints the
# images of the services SERVICE depends on (the bot depends on postgres through migrate). Returns 1
# when the file cannot be read or a service has no image line.
own_images() {
  local cfg n out
  cfg=$("$@" --profile '*' config) || return 1
  n=$("$@" --profile '*' config --services | wc -l) || return 1
  out=$(printf '%s\n' "$cfg" | awk '
    /^[^ ]/ { s = ($0 == "services:") }
    s && /^  [^ ]/ { svc = substr($0, 3); sub(/:.*/, "", svc) }
    s && /^    image: / { print svc, substr($0, 12) }')
  [ -n "$out" ] && [ "$(printf '%s\n' "$out" | wc -l)" -eq "$n" ] || return 1
  printf '%s\n' "$out"
}

# images_ok "SERVICES" "CHECKED": reads the lines of own_images. Each of SERVICES must run an image of
# CHECKED (one per line, the checked Brim images); each of them but migrate must be there. Each service
# with another name, other than Brim's own, must name its image by digest. Prints why not and returns 1
# at the first that does not.
images_ok() {
  local svc ref seen=" " want
  while read -r svc ref; do
    seen="$seen$svc "
    case " $1 " in
      *" $svc "*)
        printf '%s\n' "$2" | grep -qxF "$ref" && continue
        echo "The compose file of the release runs the image $ref, which is neither checked nor pinned by its digest."
        return 1 ;;
    esac
    case $svc in bot | dashboard | mcp | updater | migrate) continue ;; esac
    printf '%s\n' "$ref" | grep -Eq '@sha256:[0-9a-f]{64}$' && continue
    echo "The compose file of the release names the image $ref, which is neither checked nor pinned by its digest."
    return 1
  done
  for want in $1; do
    [ "$want" = migrate ] && continue
    case $seen in *" $want "*) ;; *) echo "The compose file of the release has no image for the service $want."; return 1 ;; esac
  done
}
