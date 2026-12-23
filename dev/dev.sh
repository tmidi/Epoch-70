#!/usr/bin/env bash
# The body of `just dev`: runs api, worker, signer and the web dev server as
# containers, with their output here, until SIGINT, SIGTERM or SIGHUP. Then
# removes those four and exits 0. If one of them exits, or someone else stops or
# removes it, removes all four and exits 1. So does a failed removal. Never
# touches postgres or the emulator.
# Must work on Linux and macOS (bash 3.2).
set -euo pipefail

cd "$(dirname "$0")/.."

recipe="just dev"

fail() {
    echo "$recipe: $1" >&2
    exit 1
}

# Until the containers are this script's, there is nothing to remove.
trap 'exit 0' INT TERM HUP

command -v docker >/dev/null 2>&1 || fail "docker is not installed or not on PATH"
[ -f dev/local.env ] || fail "dev/local.env is missing: run \`just up\`"
dev/preflight.sh emulator
dev/preflight.sh postgres
. dev/compose-env.sh
. dev/port.sh
. dev/app-containers.sh

# Fails if another `just dev` runs, or something else holds the web port.
check_free() {
    local running
    running=$(running_services $app_services) || fail "cannot list the containers"
    [ -z "$running" ] ||
        fail "app containers are already running (another \`just dev\`?): stop it first, or run \`$remove_hint\`"
    ! port_in_use 5173 ||
        fail "port 5173 on 127.0.0.1 is already in use by another program: stop it and run \`just dev\` again"
}

# The address this machine uses for its default route; nothing when it has none
# or neither tool is there. `ip` is Linux's; `route` and `ipconfig` are macOS's.
lan_address() {
    if command -v ip >/dev/null 2>&1; then
        # Sends nothing: it only asks which route would be taken.
        ip -4 route get 192.0.2.1 2>/dev/null |
            awk '{ for (i = 1; i < NF; i++) if ($i == "src") print $(i + 1) }'
    elif command -v ipconfig >/dev/null 2>&1; then
        ipconfig getifaddr "$(route -n get default 2>/dev/null | awk '$1 == "interface:" { print $2 }')"
    fi
}

print_urls() {
    local address addresses=$PUBLISH_ADDR
    if [ "$PUBLISH_ADDR" = 0.0.0.0 ]; then
        addresses="127.0.0.1 $(lan_address || true)"
    fi
    for address in $addresses; do
        echo "Dashboard: http://$address:5173"
        echo "API: http://$address:3000"
    done
}

check_app_password
check_published 3000 "$PUBLISH_ADDR:3000" PUBLISH_ADDR
check_free
# Only `api` has the build section of the image the three services share.
compose --profile "*" build api web
# Again: another `just dev` may have started during the build.
check_free
# The web container hides this directory under a tmpfs, and Docker cannot create
# it in the checkout, which is mounted read-only.
mkdir -p web/node_modules

run_in_foreground web print_urls $app_services
