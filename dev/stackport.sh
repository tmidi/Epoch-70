#!/usr/bin/env bash
# The body of `just ui` and `just ui-check`: StackPort, a web console for the
# local emulator, installed into dev/.venv-stackport. Must work on Linux and
# macOS (bash 3.2).
#
#   dev/stackport.sh ui       serve on 127.0.0.1 until Ctrl+C
#   dev/stackport.sh check    fail unless StackPort lists the seeded queue and bucket
set -euo pipefail

cd "$(dirname "$0")/.."
. dev/port.sh

case "${1:-}:$#" in
    ui:1) recipe="just ui" ;;
    check:1) recipe="just ui-check" ;;
    *)
        echo "usage: dev/stackport.sh ui | check" >&2
        exit 1
        ;;
esac

fail() {
    echo "$recipe: $1" >&2
    exit 1
}

dev/preflight.sh emulator
. dev/emulator.env

if [ "$1" = ui ]; then
    # In a subshell: StackPort needs nothing else from dev/local.env.
    port=$(
        unset STACKPORT_PORT
        if [ -f dev/local.env ]; then . dev/local.env; fi
        echo "${STACKPORT_PORT:-8080}"
    )
    if port_in_use "$port"; then
        fail "port $port on 127.0.0.1 is already in use: stop what holds it, or set another STACKPORT_PORT in dev/local.env"
    fi
fi

venv=dev/.venv-stackport
# No working pip means no virtual environment, or a half-made one.
if ! "$venv/bin/python" -m pip --version >/dev/null 2>&1; then
    rm -rf "$venv"
    # Python's own explanation runs to several lines; the one below replaces it.
    if ! python3 -m venv "$venv" >/dev/null 2>&1; then
        rm -rf "$venv"
        fail "cannot create $venv: Python 3 with its venv module is required (Debian/Ubuntu: \`sudo apt install python3-venv\`)"
    fi
fi

# Written after a successful install.
installed=$venv/.requirements-installed
if [ ! -f "$installed" ] || [ dev/stackport/requirements.txt -nt "$installed" ]; then
    "$venv/bin/python" -m pip install -r dev/stackport/requirements.txt ||
        fail "could not install dev/stackport/requirements.txt"
    touch "$installed"
fi

if [ "$1" = ui ]; then
    # StackPort has no login: loopback only, whatever the shell says.
    export STACKPORT_HOST=127.0.0.1
    export STACKPORT_PORT=$port
    exec "$venv/bin/stackport"
fi

# Fails unless `stackport list <service>` shows <name>.
expect_listed() {
    local service=$1 name=$2 out
    out=$("$venv/bin/stackport" list "$service") || fail "\`stackport list $service\` failed"
    printf '%s\n' "$out"
    case "$out" in
        *"$name"*) ;;
        *) fail "\`stackport list $service\` does not show $name: run \`just seed\`" ;;
    esac
}

expect_listed sqs patchfleet-local-events
expect_listed s3 patchfleet-local-artifacts
