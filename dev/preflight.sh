#!/usr/bin/env bash
# Checks used by `just` recipes. Exits 0 when the check passes, otherwise prints
# one line to standard error and exits 1. Must work on Linux and macOS (bash 3.2).
#
#   dev/preflight.sh emulator       the emulator is running and answers
#   dev/preflight.sh postgres       Postgres accepts connections
#   dev/preflight.sh owner <path>   the current user owns <path>
set -euo pipefail

dev_dir=$(cd "$(dirname "$0")" && pwd)

fail() {
    echo "$1" >&2
    exit 1
}

check_emulator() {
    local dir=$HOME/.aws/emulator/9297 file body
    # The emulator deletes these files when it stops cleanly.
    for file in "$dir/ca.pem" "$dir/emulator_credentials"; do
        [ -f "$file" ] || fail "emulator is not running: run \`just up\` ($file is missing)"
    done
    body=$(curl -sf --max-time 5 --noproxy '*' --cacert "$dir/ca.pem" \
        https://127.0.0.1:9297/__admin/health 2>/dev/null) || body=
    [ "$body" = ok ] ||
        fail "emulator is not running: run \`just up\` (no answer on https://127.0.0.1:9297)"
}

check_postgres() {
    # Compose refuses to read its file without these, even for `exec`.
    HOST_UID=$(id -u) HOST_GID=$(id -g) docker compose -f "$dev_dir/compose.yaml" \
        exec -T postgres pg_isready -q -h 127.0.0.1 -U postgres -d patchfleet >/dev/null 2>&1 ||
        fail "postgres is not running: run \`just up\`"
}

check_owner() {
    local path=$1
    [ -e "$path" ] || fail "$path does not exist"
    # -O: owned by the effective user. Unlike `stat`, the same on Linux and macOS.
    [ -O "$path" ] ||
        fail "$path is not owned by $(id -un): fix it with \`sudo chown -R $(id -u):$(id -g) '$path'\`"
}

case "${1:-}:$#" in
    emulator:1) check_emulator ;;
    postgres:1) check_postgres ;;
    owner:2) check_owner "$2" ;;
    *) fail "usage: dev/preflight.sh emulator | postgres | owner <path>" ;;
esac
