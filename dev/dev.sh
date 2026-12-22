#!/usr/bin/env bash
# The body of `just dev`: runs api, worker, signer and the web dev server as
# containers, with their output here, until SIGINT, SIGTERM or SIGHUP. Then
# removes those four and exits 0. If one of them exits, or someone else stops or
# removes it, removes all four and exits 1. So does a failed removal. Never
# touches postgres or the emulator.
# Must work on Linux and macOS (bash 3.2).
set -euo pipefail

cd "$(dirname "$0")/.."

fail() {
    echo "just dev: $1" >&2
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

# The services of the four whose container is running.
running_services() {
    # Unquoted, here and below: one argument per service name.
    compose --profile "*" ps --services --status running $app_services
}

# Fails if another `just dev` runs, or something else holds the web port.
check_free() {
    local running
    running=$(running_services) || fail "cannot list the containers"
    [ -z "$running" ] ||
        fail "app containers are already running (another \`just dev\`?): stop it first, or run \`$remove_hint\`"
    ! port_in_use 5173 ||
        fail "port 5173 on 127.0.0.1 is already in use by another program: stop it and run \`just dev\` again"
}

# The first of the four that is not in <list of running services>.
first_stopped() {
    local name
    for name in $app_services; do
        printf '%s\n' "$1" | grep -x "$name" >/dev/null || {
            echo "$name"
            return
        }
    done
}

# Fails, naming <service>. None of the four ends by itself with status 0 or 143:
# that, like a missing container, means someone else stopped it.
fail_stopped() {
    local status what
    status=$(compose --profile "*" ps -a --format '{{.ExitCode}}' "$1") || status=
    case $status in
        '') what="is gone" ;;
        0 | 143) what="was stopped" ;;
        *) fail "$1 exited with status $status: stopping the others" ;;
    esac
    fail "$1 $what, not by this \`just dev\` (\`just up\` replacing the emulator has this effect): stopping the others"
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

# Process id of `compose logs`; also the id of its process group.
logs_pid=

stop_all() {
    local tries=0 removed=yes
    set +e
    trap '' INT TERM HUP
    remove_app_containers || removed=
    if [ -n "$logs_pid" ]; then
        # It ends by itself once it has shown the last lines.
        while kill -0 "$logs_pid" 2>/dev/null && [ "$tries" -lt 10 ]; do
            sleep 0.2
            tries=$((tries + 1))
        done
        kill -- "-$logs_pid" 2>/dev/null
    fi
    if [ -z "$removed" ]; then
        echo "just dev: could not remove the containers: run \`$remove_hint\`" >&2
        exit 1
    fi
}

check_free
# Only `api` has the build section of the image the three services share.
compose --profile "*" build api web
# Again: another `just dev` may have started during the build.
check_free
# The web container hides this directory under a tmpfs, and Docker cannot create
# it in the checkout, which is mounted read-only.
mkdir -p web/node_modules

# From here on, the four containers are this script's to remove.
trap stop_all EXIT
if ! start_app_containers 0; then
    compose --profile "*" logs $app_services >&2 || true
    # Only a container that ran and exited is named: after a failure such as a
    # taken port, they are left created, not exited.
    exited=$(compose --profile "*" ps --services --status exited $app_services | head -n 1) || exited=
    [ -z "$exited" ] || fail_stopped "$exited"
    fail "could not start the containers"
fi

# Job control gives it its own process group: Ctrl+C then leaves it running, to
# show what the services log while they stop.
set -m
compose --profile "*" logs --follow $app_services </dev/null &
logs_pid=$!
set +m

# Set once the dashboard answers and the addresses are shown.
ready=
while true; do
    sleep 1
    # A failure prints Compose's own message; try again.
    running=$(running_services) || continue
    stopped=$(first_stopped "$running")
    [ -z "$stopped" ] || fail_stopped "$stopped"
    if [ -z "$ready" ] &&
        [ "$(compose --profile "*" ps --format '{{.Health}}' web || true)" = healthy ]; then
        print_urls
        ready=yes
    fi
done
