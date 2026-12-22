#!/usr/bin/env bash
# The body of `just dev`: runs the three services and the web dev server until
# SIGINT or SIGTERM. If one of them exits by itself, the others are stopped and
# the exit status is 1. Must work on Linux and macOS (bash 3.2).
set -euo pipefail

cd "$(dirname "$0")/.."

fail() {
    echo "just dev: $1" >&2
    exit 1
}

for tool in cargo npm; do
    command -v "$tool" >/dev/null 2>&1 || fail "$tool is not installed or not on PATH"
done
[ -f dev/local.env ] || fail "dev/local.env is missing: run \`just up\`"
dev/preflight.sh emulator
dev/preflight.sh postgres
dev/web-deps.sh

set -a
. dev/local.env
set +a
. dev/emulator.env

cargo build --locked -p patchfleet-api -p patchfleet-worker -p patchfleet-signer
bin=${CARGO_TARGET_DIR:-target}/debug

# Process ids of what is running; each is also the id of a process group.
pids=()
names=()

# True while any process of any of the groups is left.
any_alive() {
    local pid
    for pid in ${pids[@]+"${pids[@]}"}; do
        kill -0 -- "-$pid" 2>/dev/null && return 0
    done
    return 1
}

signal_all() {
    local pid
    for pid in ${pids[@]+"${pids[@]}"}; do
        kill "-$1" -- "-$pid" 2>/dev/null || true
    done
}

stop_all() {
    local tries=0
    trap '' INT TERM HUP
    signal_all TERM
    while any_alive && [ "$tries" -lt 50 ]; do
        sleep 0.2
        tries=$((tries + 1))
    done
    signal_all KILL
}

trap stop_all EXIT
trap 'exit 0' INT TERM HUP

start() {
    names+=("$1")
    shift
    # Not the terminal's input: a background process group that reads it is
    # suspended.
    "$@" </dev/null &
    pids+=("$!")
}

# The web dev server needs none of the variables from dev/local.env, nor the AWS
# ones, so it does not get them.
start_web() {
    local v
    for v in $(compgen -e); do
        case $v in AWS_*) unset "$v" ;; esac
    done
    unset POSTGRES_PASSWORD DATABASE_URL STACKPORT_PORT
    exec npm --prefix web run dev
}

# Job control gives each program its own process group, so that stopping a group
# also stops what npm starts. Ctrl+C then reaches only this script.
set -m
start patchfleet-api "$bin/patchfleet-api"
start patchfleet-worker "$bin/patchfleet-worker"
start patchfleet-signer "$bin/patchfleet-signer"
start "the web dev server" start_web
set +m

# bash 3.2 has no `wait -n`.
while true; do
    for i in "${!pids[@]}"; do
        if ! kill -0 "${pids[$i]}" 2>/dev/null; then
            status=0
            wait "${pids[$i]}" || status=$?
            fail "${names[$i]} exited with status $status: stopping the others"
        fi
    done
    sleep 0.5
done
