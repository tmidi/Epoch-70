#!/usr/bin/env bash
# Checks used by `just` recipes. Exits 0 when the check passes, otherwise prints
# one line to standard error and exits 1. Must work on Linux and macOS (bash 3.2).
#
#   dev/preflight.sh emulator       the emulator is running and answers
#   dev/preflight.sh postgres       Postgres accepts connections
#   dev/preflight.sh owner <path>   the current user owns <path>
#   dev/preflight.sh engine <version>
#                                   that version of Docker Engine keeps ports
#                                   published on 127.0.0.1 on this machine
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
    # Prints its own message, so not inside the redirection below.
    . "$dev_dir/compose-env.sh"
    compose exec -T postgres pg_isready -q -h 127.0.0.1 -U postgres -d patchfleet >/dev/null 2>&1 ||
        fail "postgres is not running: run \`just up\`"
}

check_owner() {
    local path=$1
    [ -e "$path" ] || fail "$path does not exist"
    # -O: owned by the effective user. Unlike `stat`, the same on Linux and macOS.
    [ -O "$path" ] ||
        fail "$path is not owned by $(id -un): fix it with \`sudo chown -R $(id -u):$(id -g) '$path'\`"
}

# Before 28.0.0, hosts on the same network segment can reach ports published on
# 127.0.0.1 (https://github.com/moby/moby/issues/45610). A version that cannot be
# read is refused, and so is a pre-release of 28.0.0: it may lack the fix.
check_engine() {
    local version=$1 why
    # At most four digits, so that the comparison cannot overflow.
    local form='^([1-9][0-9]{0,3})\.[0-9]+\.[0-9]+([^0-9].*)?$'
    why="before it, other devices on the network can reach ports published on 127.0.0.1"
    [[ $version =~ $form ]] ||
        fail "Docker Engine 28.0.0 or later is needed ($why), and its version cannot be read from '$version'"
    [ "${BASH_REMATCH[1]}" -ge 28 ] && [[ $version != 28.0.0-* ]] ||
        fail "Docker Engine 28.0.0 or later is needed ($why): this is $version"
}

case "${1:-}:$#" in
    emulator:1) check_emulator ;;
    postgres:1) check_postgres ;;
    owner:2) check_owner "$2" ;;
    engine:2) check_engine "$2" ;;
    *) fail "usage: dev/preflight.sh emulator | postgres | owner <path> | engine <version>" ;;
esac
