#!/usr/bin/env bash
# The body of `just dev`: runs api, worker, signer and the web dev server as
# containers, with their output here, until SIGINT, SIGTERM or SIGHUP. Then
# removes those four and exits 0. If one of them stops by itself, removes all
# four and exits 1. Never touches postgres or the emulator.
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

services="api worker signer web"
remove_hint="docker rm -f epoch70-api-1 epoch70-worker-1 epoch70-signer-1 epoch70-web-1"

# The services of the four whose container is running.
running_services() {
    # Unquoted, here and below: one argument per service name.
    compose --profile "*" ps --services --status running $services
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
    for name in $services; do
        printf '%s\n' "$1" | grep -x "$name" >/dev/null || {
            echo "$name"
            return
        }
    done
}

# Fails, naming <service> and its exit status.
fail_stopped() {
    local status
    status=$(compose --profile "*" ps -a --format '{{.ExitCode}}' "$1") || status=
    fail "$1 exited${status:+ with status $status}: stopping the others"
}

# The machine's IPv4 addresses other than loopback; nothing when neither tool is
# there.
lan_addresses() {
    if command -v ip >/dev/null 2>&1; then
        ip -4 -o addr show scope global | awk '{ split($4, a, "/"); print a[1] }'
    elif command -v ifconfig >/dev/null 2>&1; then
        ifconfig | awk '$1 == "inet" && $2 !~ /^127\./ { sub(/^addr:/, "", $2); print $2 }'
    fi
}

print_urls() {
    local address addresses=$PUBLISH_ADDR
    if [ "$PUBLISH_ADDR" = 0.0.0.0 ]; then
        addresses="127.0.0.1 $(lan_addresses || true)"
    fi
    for address in $addresses; do
        echo "Dashboard: http://$address:5173"
        echo "API: http://$address:3000"
    done
}

# Creates and starts the four; fails when Compose does. A signal is acted on
# only afterwards, with exit status 0: an interrupted `up` can leave containers
# that appear after the clean-up.
start_containers() {
    local pid status stop_requested=
    trap 'stop_requested=yes' INT TERM HUP
    # In its own process group, so that Ctrl+C does not reach it.
    set -m
    # --no-deps: postgres and the emulator are never stopped, restarted or
    # recreated.
    compose --profile "*" up -d --no-build --no-deps $services </dev/null &
    pid=$!
    set +m
    # A trapped signal ends `wait` early.
    while true; do
        status=0
        wait "$pid" || status=$?
        kill -0 "$pid" 2>/dev/null || break
    done
    trap 'exit 0' INT TERM HUP
    [ -z "$stop_requested" ] || exit 0
    return "$status"
}

# Process id of `compose logs`; also the id of its process group.
logs_pid=

stop_all() {
    local tries=0
    set +e
    trap '' INT TERM HUP
    # In its own process group, so that a second Ctrl+C does not interrupt it.
    # No output: the terminal may be gone.
    set -m
    compose --profile "*" rm --stop --force $services </dev/null >/dev/null 2>&1 &
    wait "$!" || echo "just dev: could not remove the containers: run \`$remove_hint\`" >&2
    set +m
    if [ -n "$logs_pid" ]; then
        # It ends by itself once it has shown the last lines.
        while kill -0 "$logs_pid" 2>/dev/null && [ "$tries" -lt 10 ]; do
            sleep 0.2
            tries=$((tries + 1))
        done
        kill -- "-$logs_pid" 2>/dev/null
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
if ! start_containers; then
    compose --profile "*" logs $services >&2 || true
    stopped=$(first_stopped "$(running_services || true)")
    [ -z "$stopped" ] || fail_stopped "$stopped"
    fail "could not start the containers"
fi

# Job control gives it its own process group: Ctrl+C then leaves it running, to
# show what the services log while they stop.
set -m
compose --profile "*" logs --follow $services </dev/null &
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
