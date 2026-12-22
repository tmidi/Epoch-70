#!/usr/bin/env bash
# The body of `just ui` and `just ui-check`: StackPort, a web console for the
# local emulator, as a container on the emulator's network. What it may see is
# fixed in dev/compose.yaml, service `stackport`. Never stops or recreates
# postgres or the emulator. Must work on Linux and macOS (bash 3.2).
#
#   dev/stackport.sh ui       serve on 127.0.0.1 until SIGINT, SIGTERM or SIGHUP,
#                             then remove the container and exit 0
#   dev/stackport.sh check    fail unless StackPort lists the seeded queue and bucket
set -euo pipefail

cd "$(dirname "$0")/.."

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

# Until the container is this script's, there is nothing to remove.
[ "$1" = check ] || trap 'exit 0' INT TERM HUP

command -v docker >/dev/null 2>&1 || fail "docker is not installed or not on PATH"
dev/preflight.sh emulator
. dev/compose-env.sh
. dev/app-containers.sh

# Fails if another `just ui` runs.
check_free() {
    local running
    running=$(running_services stackport) || fail "cannot list the containers"
    [ -z "$running" ] ||
        fail "the StackPort container is already running (another \`just ui\`?): stop it first, or run \`$(remove_hint_for stackport)\`"
}

print_url() {
    echo "StackPort: http://127.0.0.1:$STACKPORT_PORT"
}

if [ "$1" = ui ]; then
    # The port is the emulator container's, set when `just up` created it. A
    # failure here means it publishes none.
    published=$(compose port emulator 8080 2>/dev/null) || published=
    [ "$published" = "127.0.0.1:$STACKPORT_PORT" ] ||
        fail "the emulator container does not publish 127.0.0.1:$STACKPORT_PORT: run \`just up\` after changing STACKPORT_PORT"
    check_free
    compose --profile ui build stackport
    # Again: another `just ui` may have started during the build.
    check_free
    run_in_foreground stackport print_url stackport
fi

compose --profile ui build stackport

# True when the text holds <name> as a whole resource name, not as part of a
# longer one such as <name>-dlq. <name> may hold letters, digits and hyphens.
lists_name() {
    local text=$1 name=$2 other='[^A-Za-z0-9._-]'
    # Not `grep -q`: it can exit early and break the pipe under `pipefail`.
    printf '%s\n' "$text" | LC_ALL=C grep -E "(^|$other)$name($other|\$)" >/dev/null
}

# Fails unless `stackport list <service>` shows <name>.
expect_listed() {
    local service=$1 name=$2 out
    # -T: no terminal, so no colour codes.
    if ! out=$(compose --profile ui run --rm --no-deps -T stackport stackport list "$service" </dev/null); then
        printf '%s\n' "$out"
        fail "\`stackport list $service\` failed"
    fi
    printf '%s\n' "$out"
    lists_name "$out" "$name" ||
        fail "\`stackport list $service\` does not show $name: run \`just seed\`"
}

expect_listed sqs patchfleet-local-events
expect_listed s3 patchfleet-local-artifacts
